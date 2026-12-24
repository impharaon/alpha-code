//! The links of a Markdown text. Until answers are set as Markdown they are shown as they came, with the
//! label in the place of each link.

use std::ops::Range;

use rune::El;
use rune::text::Span;
use rune_markdown::{Event, LinkType, Options, Parser, Tag, TagEnd};

use crate::theme::DesktopTheme;

/// A link in the text of a [`Node::LinkedText`](crate::Node::LinkedText).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextLink {
    /// The bytes of the text it is on.
    pub at: Range<usize>,
    /// What it names, as it was written. Nobody has looked at it yet.
    pub target: String,
}

/// `markdown` as it is shown and the links in it, in their order.
pub fn linked_text(markdown: &str) -> (String, Vec<TextLink>) {
    // Most of what a chat says has none, and this runs for every row that is drawn.
    if !markdown.contains(['[', '<', '@']) && !["://", "www."].iter().any(|sign| markdown.contains(sign)) {
        return (markdown.to_owned(), Vec::new());
    }
    let options = Options::ENABLE_GFM.union(Options::ENABLE_TABLES).union(Options::ENABLE_STRIKETHROUGH);
    let mut shown = String::with_capacity(markdown.len());
    let mut links = Vec::new();
    // How far `markdown` is in `shown`, and the link that is open with its label so far.
    let (mut done, mut open) = (0, None);
    for (event, at) in Parser::new_ext(markdown, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { link_type, dest_url, .. }) => {
                let target = match link_type {
                    LinkType::Email => format!("mailto:{dest_url}"),
                    _ => dest_url.into_owned(),
                };
                open = Some((target, String::new()));
            }
            Event::End(TagEnd::Link) => {
                let Some((target, label)) = open.take() else { continue };
                let label = if label.trim().is_empty() { target.clone() } else { label };
                shown.push_str(markdown.get(done..at.start).unwrap_or_default());
                let from = shown.len();
                shown.push_str(&label);
                links.push(TextLink { at: from..shown.len(), target });
                done = at.end;
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, label)) = &mut open {
                    label.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, label)) = &mut open {
                    label.push(' ');
                }
            }
            _ => {}
        }
    }
    shown.push_str(markdown.get(done..).unwrap_or_default());
    (shown, links)
}

/// Has `links` pressed in `text`, which is keyed `key`: `press` hears which one.
pub(crate) fn pressable<S: 'static>(
    text: El,
    key: &'static str,
    links: &[TextLink],
    theme: &DesktopTheme,
    press: impl Fn(&mut S, usize) + 'static,
) -> El {
    let ink = theme.palette.accent.color();
    let of = |link: &TextLink| Span::new(link.at.start, link.at.end).color(ink).underline(ink);
    let spans: Vec<Span> = links.iter().map(of).collect();
    let named = links.iter().enumerate().fold(text.spans(spans), |text, (index, link)| {
        text.link(rune::Link::new(link.at.clone(), link_key(key, index)).href(link.target.clone()))
    });
    named.on_link(move |state: &mut S, id, _| {
        if let Some(index) = id.rsplit_once('#').and_then(|(_, index)| index.parse().ok()) {
            press(state, index);
        }
    })
}

/// Key of the link at `index` of the text keyed `key`.
pub fn link_key(key: &str, index: usize) -> String {
    format!("{key}#{index}")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_shown_by_its_label_and_everything_else_as_it_came() {
        let markdown = "见 [报告 **1**](docs/a%20b.md \"t\")、`[x](y)` 和 https://example.com/a。\n\n\
            ```\n[in](code)\nhttps://example.com/code\n```\n<someone@example.com> [](src/main.rs) ![图](a.png)";
        let (shown, links) = linked_text(markdown);
        let named: Vec<(&str, &str)> =
            links.iter().map(|link| (&shown[link.at.clone()], link.target.as_str())).collect();
        assert_eq!(named[0], ("报告 1", "docs/a%20b.md"));
        assert!(named[1].1.starts_with("https://example.com/a"), "{named:?}");
        assert_eq!(named[2..], [("someone@example.com", "mailto:someone@example.com"), ("src/main.rs", "src/main.rs")]);
        assert!(shown.contains("`[x](y)`") && shown.contains("```\n[in](code)\nhttps://example.com/code\n```"));
        assert!(shown.ends_with("![图](a.png)"));
        assert_eq!(linked_text("a\n\n* b\n"), (String::from("a\n\n* b\n"), Vec::new()));
        assert_eq!(linked_text("[half](docs/"), (String::from("[half](docs/"), Vec::new()), "while it still comes");
    }
}
