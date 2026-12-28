//! A block of an answer by itself: what it is shown as.

use std::borrow::Cow;

use crate::content::{ContentFacts, ContentKind, kind_of_extension};
use crate::image::ImageSummary;

/// The blocks the released client draws by itself with the means it has for them in an answer
/// (`shared/rich-block-manifest.ts`).
const DRAWN: [&str; 5] = ["mermaid", "chart", "datatable", "callout", "math"];

/// The language of a block, from the words after its fence.
pub fn answer_language(info: &str) -> String {
    info.split_whitespace().next().unwrap_or_default().to_ascii_lowercase()
}

/// What tells the kind of a block with the words `info` after its fence, and the text that is shown of it. What
/// is drawn in an answer is drawn by itself too, a page of HTML as a page, a table and JSON as in a file of
/// theirs, and anything else is code.
pub fn answer_block<'a>(info: &str, source: &'a str) -> (ContentFacts, Cow<'a, str>) {
    let language = answer_language(info);
    let name = format!("answer.{language}");
    let facts = |media_type: Option<&str>| ContentFacts {
        name: name.clone(),
        claimed_media_type: media_type.map(str::to_owned),
        detected_media_type: None,
    };
    if DRAWN.contains(&language.as_str()) {
        return (facts(Some("text/markdown")), fenced(info, source).into());
    }
    let is_told_by_name =
        matches!(kind_of_extension(&name), Some(ContentKind::MarkdownDoc | ContentKind::SandboxedHtml))
            || language == "svg";
    // A text is all there is of it, whatever its fence says.
    (facts((!is_told_by_name).then_some("text/plain")), source.into())
}

/// What the name of a file ends with that holds the picture `file`; `None` when that is none.
pub fn picture_ending(file: &[u8]) -> Option<&'static str> {
    Some(match ImageSummary::of(file).media_type? {
        "image/jpeg" => "jpg",
        "image/svg+xml" => "svg",
        other => other.strip_prefix("image/")?,
    })
}

/// `source` in a fence it does not end.
fn fenced(info: &str, source: &str) -> String {
    let runs = source.split(|letter| letter != '`').map(str::len);
    let fence = "`".repeat(runs.max().unwrap_or_default().saturating_add(1).max(3));
    format!("{fence}{}\n{source}\n{fence}\n", info.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{TextForm, classify};

    #[test]
    fn a_block_is_shown_as_what_its_fence_says() {
        let kind = |info: &str| classify(&answer_block(info, "a").0);
        assert_eq!(kind("html"), Some(ContentKind::SandboxedHtml));
        assert_eq!(kind("HTML title=x"), Some(ContentKind::SandboxedHtml));
        assert_eq!(kind("md"), Some(ContentKind::MarkdownDoc));
        assert_eq!(kind("svg"), Some(ContentKind::ImageMedia));
        // Words are no picture and no document, whatever the fence says.
        for info in ["", "rust", "python", "c++", "png", "pdf", "mp4", "exe", "../a"] {
            assert_eq!(kind(info), Some(ContentKind::PlainCodeOrDiff), "{info}");
        }
        let form = |info: &str| TextForm::of(&answer_block(info, "a").0);
        assert_eq!([form("csv"), form("json"), form("rust")], [TextForm::Table(None), TextForm::Json, TextForm::Lines]);
    }

    #[test]
    fn what_is_drawn_in_an_answer_keeps_its_fence() {
        let (facts, text) = answer_block("callout warning", "Mind the ```gap```");
        assert_eq!(classify(&facts), Some(ContentKind::MarkdownDoc));
        assert_eq!(text, "````callout warning\nMind the ```gap```\n````\n");
        assert_eq!(answer_block("datatable", "{}").1, "```datatable\n{}\n```\n");
        assert_eq!(answer_block("rust", "fn main() {}").1, "fn main() {}");
    }
}
