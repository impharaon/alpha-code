//! The blocks of a Markdown text, and the looks and links of the words in them.

use std::ops::Range;

use rune_markdown::{Alignment, CodeBlockKind, Event, LinkType, OffsetIter, Options, Parser, Tag};

use crate::theme::Tone;

/// The dialect of the released client: GitHub's, with formulas. An address without brackets is found here,
/// for the parser knows none that follows a Chinese word.
const DIALECT: Options = Options::ENABLE_TABLES
    .union(Options::TABLES_INTERRUPT_PARAGRAPH)
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_MATH);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Block {
    /// Words with no room around them: an item of a list without blank lines.
    Line(Words),
    Paragraph(Words),
    /// A heading of a level from 1 to 6.
    Heading(u8, Words),
    Quote(Vec<Block>),
    /// A quote that says what kind of note it is, in a file.
    Note(Tone, Vec<Block>),
    List {
        /// The number of the first item, if they have numbers.
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Code {
        language: String,
        code: String,
    },
    Table {
        head: Vec<Words>,
        rows: Vec<Vec<Words>>,
        /// At which side the words of each column stand.
        sides: Vec<Alignment>,
    },
    Rule,
}

impl Block {
    /// The language and the text of a drawing, a chart or a table written as data. The released client has a
    /// button on those that opens them by themselves.
    pub fn figure(&self) -> Option<(&str, &str)> {
        let Block::Code { language, code } = self else { return None };
        let is_figure = ["mermaid", "chart", "datatable"].iter().any(|name| language.eq_ignore_ascii_case(name));
        is_figure.then_some((language, code))
    }
}

/// How a piece of the words looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Look {
    Strong,
    Slanted,
    Struck,
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Link {
    pub place: Range<usize>,
    /// Which link of the whole text it is.
    pub number: usize,
    pub address: String,
}

/// Words with their looks and links, by their places in the text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Words {
    pub text: String,
    pub looks: Vec<(Range<usize>, Look)>,
    pub links: Vec<Link>,
}

impl Words {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// These words without their first `length` bytes.
    pub fn after(&self, length: usize) -> Words {
        let moved = |place: &Range<usize>| place.start.saturating_sub(length)..place.end.saturating_sub(length);
        let looks = self.looks.iter().map(|(place, look)| (moved(place), *look));
        let links = self.links.iter().map(|link| Link { place: moved(&link.place), ..link.clone() });
        Words {
            text: self.text[length..].to_owned(),
            looks: looks.filter(|(place, _)| !place.is_empty()).collect(),
            links: links.filter(|link| !link.place.is_empty()).collect(),
        }
    }

    fn look(&mut self, start: usize, look: Look) {
        if start < self.text.len() {
            self.looks.push((start..self.text.len(), look));
        }
    }
}

/// The blocks of `text`, from the first to the last.
pub(super) fn blocks(text: &str) -> Vec<Block> {
    Reader::new(text).blocks()
}

/// The first `most` [`blocks`] of `text`, and whether there are more. The HTML is as it is written, for the
/// released client shows that of a file so. The links have the same numbers.
pub(super) fn first_blocks(text: &str, most: usize) -> (Vec<Block>, bool) {
    let mut reader = Reader { keeps_html: true, ..Reader::new(text) };
    let blocks = reader.blocks_up_to(most);
    (blocks, reader.events.next().is_some())
}

/// The words of `blocks` and of all blocks in them, in order.
pub(super) fn each_words(blocks: &[Block], tell: &mut dyn FnMut(&Words)) {
    for block in blocks {
        match block {
            Block::Line(words) | Block::Paragraph(words) | Block::Heading(_, words) => tell(words),
            Block::Quote(blocks) | Block::Note(_, blocks) => each_words(blocks, tell),
            Block::List { items, .. } => items.iter().for_each(|item| each_words(item, tell)),
            Block::Table { head, rows, .. } => head.iter().chain(rows.iter().flatten()).for_each(&mut *tell),
            Block::Code { .. } | Block::Rule => {}
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many blocks this thread made.
    pub(super) static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Reader<'a> {
    source: &'a str,
    events: OffsetIter<'a>,
    /// How many links there were.
    links: usize,
    /// The mark of a footnote, before the first words of what it says.
    footnote: Option<String>,
    is_in_link: bool,
    keeps_html: bool,
}

/// The words of one line or paragraph while they are read.
#[derive(Default)]
struct Line {
    words: Words,
    /// The looks a tag of HTML began, and where.
    begun: Vec<(Look, usize)>,
}

impl<'a> Reader<'a> {
    fn new(source: &'a str) -> Reader<'a> {
        let events = Parser::new_ext(source, DIALECT).into_offset_iter();
        Reader { source, events, links: 0, footnote: None, is_in_link: false, keeps_html: false }
    }

    /// The blocks up to the end of what holds them.
    fn blocks(&mut self) -> Vec<Block> {
        self.blocks_up_to(usize::MAX)
    }

    fn blocks_up_to(&mut self, most: usize) -> Vec<Block> {
        let mut blocks = Vec::new();
        let mut line = Line::default();
        while blocks.len() < most
            && let Some((event, place)) = self.events.next()
        {
            let block = match event {
                Event::Start(Tag::Paragraph) => Block::Paragraph(self.words()),
                Event::Start(Tag::Heading { level, .. }) => Block::Heading(level as u8, self.words()),
                Event::Start(Tag::BlockQuote(_)) => Block::Quote(self.blocks()),
                Event::Start(Tag::List(start)) => Block::List { start, items: self.items() },
                Event::Start(Tag::CodeBlock(kind)) => self.code(&kind),
                Event::Start(Tag::Table(sides)) => self.table(sides),
                Event::Start(Tag::HtmlBlock) => self.html_block(),
                Event::Start(Tag::FootnoteDefinition(label)) => {
                    self.footnote = Some(format!("[^{label}] "));
                    blocks.append(&mut self.blocks());
                    self.footnote = None;
                    continue;
                }
                Event::Rule => Block::Rule,
                Event::End(_) => break,
                words => {
                    self.read(words, place, &mut line);
                    continue;
                }
            };
            blocks.extend(self.take_line(&mut line));
            blocks.push(block);
            #[cfg(test)]
            MADE.set(MADE.get() + 1);
        }
        blocks.extend(self.take_line(&mut line));
        blocks.retain(|block| match block {
            Block::Line(words) | Block::Paragraph(words) | Block::Heading(_, words) => !words.is_empty(),
            _ => true,
        });
        blocks
    }

    fn take_line(&mut self, line: &mut Line) -> Option<Block> {
        let line = std::mem::take(line);
        (!line.words.is_empty()).then(|| Block::Line(self.finish(line)))
    }

    fn items(&mut self) -> Vec<Vec<Block>> {
        let mut items = Vec::new();
        while let Some((Event::Start(_), _)) = self.events.next() {
            items.push(self.blocks());
        }
        items
    }

    fn code(&mut self, kind: &CodeBlockKind<'_>) -> Block {
        let language = match kind {
            CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or_default().to_owned(),
            CodeBlockKind::Indented => String::new(),
        };
        let mut code = self.raw();
        code.truncate(code.strip_suffix('\n').unwrap_or(&code).len());
        Block::Code { language, code }
    }

    /// What is inside, letter for letter, with every line ending as `\n`.
    fn raw(&mut self) -> String {
        let mut raw = String::new();
        while let Some((Event::Text(text) | Event::Html(text), _)) = self.events.next() {
            raw.push_str(&text);
        }
        if raw.contains('\r') { raw.replace("\r\n", "\n").replace('\r', "\n") } else { raw }
    }

    fn table(&mut self, sides: Vec<Alignment>) -> Block {
        let mut rows = Vec::new();
        while let Some((Event::Start(_), _)) = self.events.next() {
            let mut cells = Vec::new();
            while let Some((Event::Start(_), _)) = self.events.next() {
                cells.push(self.words());
            }
            rows.push(cells);
        }
        let head = if rows.is_empty() { Vec::new() } else { rows.remove(0) };
        Block::Table { head, rows, sides }
    }

    /// The words of a block of HTML, each line of it on a line.
    fn html_block(&mut self) -> Block {
        let mut line = Line::default();
        let raw = self.raw();
        line.html(&raw, true);
        let mut words = self.finish(line);
        if self.keeps_html {
            return Block::Code { language: String::from("HTML"), code: raw.trim_end_matches('\n').to_owned() };
        }
        let length = words.text.trim_end().len();
        words.text.truncate(length);
        words.looks.iter_mut().for_each(|(place, _)| place.end = place.end.min(length));
        words.looks.retain(|(place, _)| !place.is_empty());
        Block::Line(words)
    }

    /// The words up to the end of what holds them.
    fn words(&mut self) -> Words {
        let mut line = Line::default();
        self.read_all(&mut line);
        self.finish(line)
    }

    fn read_all(&mut self, line: &mut Line) {
        while let Some((event, place)) = self.events.next() {
            if matches!(event, Event::End(_)) {
                break;
            }
            self.read(event, place, line);
        }
    }

    /// Adds what `event` stands for to `line`, and what is inside it.
    fn read(&mut self, event: Event<'a>, place: Range<usize>, line: &mut Line) {
        if let Some(mark) = self.footnote.take() {
            line.words.text.push_str(&mark);
        }
        let start = line.words.text.len();
        match event {
            // White space at the start of a line is not drawn.
            Event::Text(text) if line.words.text.ends_with('\n') => line.words.text.push_str(text.trim_start()),
            Event::Text(text) => line.words.text.push_str(&text),
            Event::Code(code) => {
                line.words.text.push_str(&code);
                line.words.look(start, Look::Code);
            }
            Event::InlineMath(formula) => {
                // A price is no formula: what the released client takes for one ends before no digit.
                let is_price = self.source[place.end..].starts_with(|next: char| next.is_ascii_digit());
                line.words.text.push('$');
                if is_price {
                    self.read_apart(&formula, line);
                } else {
                    line.words.text.push_str(&formula);
                }
                line.words.text.push('$');
            }
            Event::DisplayMath(formula) => line.words.text.extend(["$$", &*formula, "$$"]),
            Event::FootnoteReference(label) => line.words.text.extend(["[^", &*label, "]"]),
            Event::InlineHtml(tag) if self.keeps_html => line.words.text.push_str(&tag),
            Event::InlineHtml(tag) => line.html(&tag, false),
            Event::SoftBreak => line.words.text.push(' '),
            Event::HardBreak => line.words.text.push('\n'),
            Event::Start(tag) => self.read_tag(&tag, line),
            Event::Html(_) | Event::TaskListMarker(_) | Event::Rule | Event::End(_) => {}
        }
    }

    fn read_tag(&mut self, tag: &Tag<'a>, line: &mut Line) {
        let start = line.words.text.len();
        let (address, is_picture) = match tag {
            Tag::Link { link_type: LinkType::Email, dest_url, .. } => (format!("mailto:{dest_url}"), false),
            Tag::Link { dest_url, .. } => (dest_url.to_string(), false),
            Tag::Image { dest_url, .. } => (dest_url.to_string(), true),
            _ => {
                self.read_all(line);
                match tag {
                    Tag::Strong => line.words.look(start, Look::Strong),
                    Tag::Emphasis => line.words.look(start, Look::Slanted),
                    Tag::Strikethrough => line.words.look(start, Look::Struck),
                    _ => {}
                }
                return;
            }
        };
        // A picture in a link is part of its words.
        let is_outer = !std::mem::replace(&mut self.is_in_link, true);
        self.read_all(line);
        if is_picture && line.words.text.len() == start {
            line.words.text.push_str(&address);
        }
        if is_outer {
            self.is_in_link = false;
            let place = start..line.words.text.len();
            self.link(&mut line.words, place, address);
        }
    }

    /// Reads `source`, which the parser took for something else, as words.
    fn read_apart(&mut self, source: &str, line: &mut Line) {
        let mut inner = Reader {
            source,
            events: Parser::new_inline(source, DIALECT.difference(Options::ENABLE_MATH)).into_offset_iter(),
            links: self.links,
            footnote: None,
            is_in_link: self.is_in_link,
            keeps_html: self.keeps_html,
        };
        while let Some((event, place)) = inner.events.next() {
            inner.read(event, place, line);
        }
        self.links = inner.links;
    }

    fn link(&mut self, words: &mut Words, place: Range<usize>, address: String) {
        if !place.is_empty() {
            words.links.push(Link { place, number: self.links, address });
            self.links += 1;
        }
    }

    /// The words of `line`, with what a tag began and none ended, and with the addresses in them as links.
    fn finish(&mut self, mut line: Line) -> Words {
        for (look, start) in std::mem::take(&mut line.begun) {
            line.words.look(start, look);
        }
        let mut words = line.words;
        let mut from = 0;
        while let Some(place) = next_address(&words.text, from) {
            from = place.end;
            let is_free = |other: &Range<usize>| other.end <= place.start || place.end <= other.start;
            let is_code = words.looks.iter().any(|(other, look)| *look == Look::Code && !is_free(other));
            if !is_code && words.links.iter().all(|link| is_free(&link.place)) {
                let address = &words.text[place.clone()];
                let scheme = if address.starts_with("www.") { "http://" } else { "" };
                let address = format!("{scheme}{address}");
                self.link(&mut words, place, address);
            }
        }
        words.links.sort_by_key(|link| link.place.start);
        words
    }
}

impl Line {
    /// Takes `source` in: its words, and of its tags those that say how words look. In a `block` a line
    /// stays a line, and a tag parts the words around it as the cells of a table are.
    fn html(&mut self, source: &str, is_block: bool) {
        let mut rest = source;
        while let Some(begin) = rest.find('<') {
            self.html_words(&rest[..begin]);
            rest = &rest[begin..];
            let end = if rest.starts_with("<!--") {
                rest.find("-->").map(|end| end + 3)
            } else {
                rest.find('>').map(|end| end + 1)
            };
            let (tag, after) = rest.split_at(end.unwrap_or(rest.len()));
            self.html_tag(tag, is_block);
            rest = after;
        }
        self.html_words(rest);
    }

    fn html_words(&mut self, words: &str) {
        for letter in words.chars() {
            let text = &mut self.words.text;
            if letter == '\n' {
                text.truncate(text.trim_end_matches(' ').len());
            }
            let is_apart = text.is_empty() || text.ends_with(['\n', ' ']);
            if !letter.is_whitespace() {
                text.push(letter);
            } else if !is_apart {
                text.push(if letter == '\n' { '\n' } else { ' ' });
            }
        }
    }

    fn html_tag(&mut self, tag: &str, is_block: bool) {
        let name = tag.trim_start_matches(['<', '/']);
        let name = name.split(|letter: char| !letter.is_ascii_alphanumeric()).next().unwrap_or_default();
        let look = match &*name.to_ascii_lowercase() {
            "b" | "strong" => Look::Strong,
            "i" | "em" => Look::Slanted,
            "s" | "del" => Look::Struck,
            "code" | "kbd" => Look::Code,
            "br" => return self.words.text.push('\n'),
            _ if is_block => return self.html_words(" "),
            _ => return,
        };
        if !tag.starts_with("</") {
            self.begun.push((look, self.words.text.len()));
        } else if let Some(at) = self.begun.iter().rposition(|(begun, _)| *begun == look) {
            let (_, start) = self.begun.remove(at);
            self.words.look(start, look);
        }
    }
}

/// The next address of the web in `text` that begins at `from` or later. It ends before white space and
/// before the punctuation of the sentence it is in; its host is in Latin letters, so a Chinese word may
/// follow it at once.
fn next_address(text: &str, mut from: usize) -> Option<Range<usize>> {
    loop {
        let rest = &text[from..];
        let (start, scheme) = ["https://", "http://", "www."]
            .iter()
            .filter_map(|scheme| Some((rest.find(scheme)?, scheme.len())))
            .min()?;
        let is_word_before = rest[..start].chars().next_back().is_some_and(|letter| letter.is_ascii_alphanumeric());
        let host = &rest[start + scheme..];
        let host_length =
            host.find(|letter: char| !(letter.is_ascii_alphanumeric() || matches!(letter, '-' | '.' | '_')));
        let host_length = host_length.unwrap_or(host.len());
        let path = &host[host_length..];
        let path_length =
            if path.starts_with(['/', '?', '#', ':']) { path.find(ends_address).unwrap_or(path.len()) } else { 0 };
        let end = start + scheme + trimmed(&host[..host_length + path_length]);
        if !is_word_before && host.starts_with(|letter: char| letter.is_ascii_alphanumeric()) {
            return Some(from + start..from + end);
        }
        from += start + scheme;
    }
}

fn ends_address(letter: char) -> bool {
    letter.is_whitespace()
        || matches!(letter, '<' | '>' | '"' | '`' | '\u{2018}'..='\u{201f}' | '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff20}' | '\u{ff3b}'..='\u{ff40}' | '\u{ff5b}'..='\u{ff65}')
}

/// How long `address` is without the punctuation after it. A bracket belongs to it if it was opened in it.
fn trimmed(address: &str) -> usize {
    let mut kept = address;
    while let Some(last) = kept.chars().next_back() {
        let count = |bracket: char| kept.matches(bracket).count();
        let is_after = match last {
            '?' | '!' | '.' | ',' | ':' | ';' | '*' | '_' | '~' | '\'' => true,
            ')' => count(')') > count('('),
            ']' => count(']') > count('['),
            '}' => count('}') > count('{'),
            _ => false,
        };
        if !is_after {
            break;
        }
        kept = &kept[..kept.len() - last.len_utf8()];
    }
    kept.len()
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    /// The words of the only block of `text`.
    fn only(text: &str) -> Words {
        match &blocks(text)[..] {
            [Block::Line(words) | Block::Paragraph(words) | Block::Heading(_, words)] => words.clone(),
            blocks => panic!("{text}: {blocks:?}"),
        }
    }

    /// The pieces of `words` that look different, and how.
    fn looks(words: &Words) -> Vec<(&str, Look)> {
        words.looks.iter().map(|(place, look)| (&words.text[place.clone()], *look)).collect()
    }

    /// The links in `text`: their words, and where they lead.
    fn links(text: &str) -> Vec<(String, String)> {
        let mut links = Vec::new();
        each_words(&blocks(text), &mut |words| {
            links.extend(
                words.links.iter().map(|link| (words.text[link.place.clone()].to_owned(), link.address.clone())),
            );
        });
        links
    }

    fn plain(text: &str) -> Words {
        Words { text: text.to_owned(), ..Words::default() }
    }

    #[test]
    fn words_keep_their_looks_and_lose_the_marks_of_them() {
        let words = only("**粗**、*斜*、~~删~~ 与 `a_b`，***都有***");
        assert_eq!(words.text, "粗、斜、删 与 a_b，都有");
        let both = [("都有", Look::Strong), ("都有", Look::Slanted)];
        let one = [("粗", Look::Strong), ("斜", Look::Slanted), ("删", Look::Struck), ("a_b", Look::Code)];
        assert_eq!(looks(&words), [&one[..], &both[..]].concat());
        // One line goes on in the next; two spaces or a backslash end it.
        assert_eq!(only("一行\n又一行  \n第三行\\\n第四行").text, "一行 又一行\n第三行\n第四行");
    }

    #[test]
    fn blocks_are_nested_as_they_were_written() {
        let text = "3. 三\n4. 四\n   - 里面\n\n> 引用\n\n---\n\n```ts x\na\n\nb\n```\n\n    缩进\n";
        let inner = Block::List { start: None, items: vec![vec![Block::Line(plain("里面"))]] };
        let items = vec![vec![Block::Line(plain("三"))], vec![Block::Line(plain("四")), inner]];
        let code = |language: &str, code: &str| Block::Code { language: language.to_owned(), code: code.to_owned() };
        let wanted = [
            Block::List { start: Some(3), items },
            Block::Quote(vec![Block::Paragraph(plain("引用"))]),
            Block::Rule,
            code("ts", "a\n\nb"),
            code("", "缩进"),
        ];
        assert_eq!(blocks(text), wanted);
        // With an empty line between them the items are paragraphs.
        let loose = [vec![Block::Paragraph(plain("一"))], vec![Block::Paragraph(plain("二"))]];
        assert_eq!(blocks("- 一\n\n- 二"), [Block::List { start: None, items: loose.into() }]);
    }

    #[test]
    fn a_table_may_follow_a_line_of_text_and_every_row_has_all_cells() {
        let text = "合计如下：\n| 名称 | 数量 |\n| --- | ---: |\n| **梨** | 7 |\n| 苹果 |";
        let [Block::Paragraph(words), Block::Table { head, rows, .. }] = &blocks(text)[..] else {
            panic!("{:?}", blocks(text));
        };
        assert_eq!(words.text, "合计如下：");
        let texts = |cells: &[Words]| cells.iter().map(|cell| cell.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(head), ["名称", "数量"]);
        assert_eq!(rows.iter().map(|row| texts(row)).collect::<Vec<_>>(), [["梨", "7"], ["苹果", ""]]);
        assert_eq!(looks(&rows[0][0]), [("梨", Look::Strong)]);
    }

    #[test]
    fn links_are_numbered_through_the_text_and_lead_where_it_says() {
        let text = "[一](https://a.cn/1) 与 <b@c.cn>\n\n- [二](src/二.ts)\n\n[![图](a.png)](https://a.cn) ![](b.png)";
        let wanted = [
            ("一", "https://a.cn/1"),
            ("b@c.cn", "mailto:b@c.cn"),
            ("二", "src/二.ts"),
            ("图", "https://a.cn"),
            ("b.png", "b.png"),
        ];
        assert_eq!(links(text), wanted.map(|(words, address)| (words.to_owned(), address.to_owned())));
        let mut numbers = Vec::new();
        each_words(&blocks(text), &mut |words| numbers.extend(words.links.iter().map(|link| link.number)));
        assert_eq!(numbers, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn an_address_in_the_words_is_a_link_without_the_sentence_around_it() {
        let found = |text: &str| links(text).into_iter().map(|(_, address)| address).collect::<Vec<_>>();
        assert_eq!(found("见https://a.cn/b，再看 http://b.cn/x_y_z。"), ["https://a.cn/b", "http://b.cn/x_y_z"]);
        assert_eq!(found("打开https://a.cn查看，或 www.a.cn/一二。"), ["https://a.cn", "http://www.a.cn/一二"]);
        assert_eq!(
            found("(https://a.cn/b(c)) https://a.cn/?q=1. http://localhost:3000/"),
            ["https://a.cn/b(c)", "https://a.cn/?q=1", "http://localhost:3000/"]
        );
        // In code, in the words of another link and in a word there is none.
        assert_eq!(found("`https://a.cn` [https://b.cn](c.md) xhttps://a.cn https://"), ["c.md"]);
    }

    #[test]
    fn a_formula_stays_as_it_was_written_and_a_price_is_none() {
        assert_eq!(only("$a_1 * b * c_1$ 与 $\\{x\\}$").text, "$a_1 * b * c_1$ 与 $\\{x\\}$");
        assert_eq!(only("$$\\sum_{i} x_i$$").text, "$$\\sum_{i} x_i$$");
        let price = only("每月$20，含**500**次，超出按$0.04计费");
        assert_eq!(price.text, "每月$20，含500次，超出按$0.04计费");
        assert_eq!(looks(&price), [("500", Look::Strong)]);
    }

    #[test]
    fn of_html_the_words_stay_and_the_looks_that_are_known() {
        let words = only("<b>粗</b>一<br>二 <kbd>Cmd</kbd><sub>下</sub><!-- 不见 --> <i>斜");
        assert_eq!(words.text, "粗一\n二 Cmd下 斜");
        assert_eq!(looks(&words), [("粗", Look::Strong), ("Cmd", Look::Code), ("斜", Look::Slanted)]);
        let block =
            "<div align=\"center\">\n  <p>一  <strong>二 </strong></p>\n<!-- 不\n见 --><td>三</td><td>四</td>\n</div>";
        assert_eq!(only(block).text, "一 二\n三 四");
        assert_eq!(blocks("<!-- 不见 -->"), []);
    }

    #[test]
    fn a_footnote_is_said_where_it_was_written() {
        let texts = |text: &str| {
            let mut texts = Vec::new();
            each_words(&blocks(text), &mut |words| texts.push(words.text.clone()));
            texts
        };
        assert_eq!(texts("正文[^1]。\n\n[^1]: 脚注\n\n后面"), ["正文[^1]。", "[^1] 脚注", "后面"]);
    }
}
