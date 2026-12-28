//! The blocks of a Markdown text, and the looks, links and pictures of the words in them.

use std::ops::Range;

use rune_markdown::{Alignment, CodeBlockKind, Event, LinkType, OffsetIter, Options, Parser, Tag};

use super::reason::Reason;
use super::times::{Time, next_time};
use crate::i18n::Message;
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
        /// The fence that ends it is not there: more of it may come.
        is_open: bool,
    },
    /// Code whose language says it is a note: the note it is, or why it is none.
    Callout {
        source: String,
        is_open: bool,
        note: Result<Callout, Reason>,
    },
    /// A paragraph with formulas on lines of their own: the words between them, and the formulas.
    Parted(Vec<Block>),
    /// One of those: as it was written, and what is between the dollars.
    Formula {
        source: String,
        tex: String,
    },
    Table {
        head: Vec<Words>,
        rows: Vec<Vec<Words>>,
        /// At which side the words of each column stand.
        sides: Vec<Alignment>,
    },
    Rule,
}

/// A note as an answer writes it: its kind and its title stand behind the language of the block.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Callout {
    pub tone: Tone,
    pub title: Option<String>,
    pub blocks: Vec<Block>,
}

impl Block {
    /// The language and the text of a diagram, a chart, a table written as data or a formula. The released client
    /// has a button on the first three that opens them by themselves.
    pub fn figure(&self) -> Option<(&str, &str)> {
        let Block::Code { language, code, .. } = self else { return None };
        let names = ["mermaid", "chart", "datatable", "math"];
        let is_figure = names.iter().any(|name| language.eq_ignore_ascii_case(name));
        is_figure.then_some((language, code))
    }

    /// Code whose end is not there yet.
    pub fn is_open(&self) -> bool {
        matches!(self, Block::Code { is_open: true, .. } | Block::Callout { is_open: true, .. })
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

/// How wide or high a picture was written to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Length {
    Points(u16),
    /// So much of what it stands in.
    Percent(u16),
}

/// A picture between the words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Image {
    /// Where in the text it stands.
    pub at: usize,
    /// Which picture of the whole text it is.
    pub number: usize,
    pub address: String,
    /// What it shows, for who does not see it, and the looks these words have.
    pub words: String,
    pub looks: Vec<Look>,
    /// What is said of it under the pointer.
    pub title: String,
    pub width: Option<Length>,
    pub height: Option<Length>,
    /// The number of the link it is in.
    pub link: Option<usize>,
}

/// A formula between the words, in the language of TeX.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Formula {
    /// Its dollars and what is between them, on one line.
    pub place: Range<usize>,
    /// What is between them as it was written.
    pub tex: String,
    /// It is to stand on lines of its own.
    pub is_apart: bool,
}

/// Words with their looks, links, pictures, formulas and times, by their places in the text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Words {
    pub text: String,
    pub looks: Vec<(Range<usize>, Look)>,
    /// One around pictures alone is at an empty place.
    pub links: Vec<Link>,
    pub images: Vec<Image>,
    pub formulas: Vec<Formula>,
    pub times: Vec<Time>,
}

impl Words {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.images.is_empty()
    }

    /// These words without the first `length` bytes and what stands there.
    pub fn after(&self, length: usize) -> Words {
        self.piece(length..self.text.len())
    }

    /// The words at `place` and what stands between them.
    pub fn piece(&self, place: Range<usize>) -> Words {
        let Range { start, end } = place;
        let moved = |other: &Range<usize>| other.start.clamp(start, end) - start..other.end.clamp(start, end) - start;
        let looks = self.looks.iter().map(|(place, look)| (moved(place), *look));
        let links = self.links.iter().map(|link| Link { place: moved(&link.place), ..link.clone() });
        let images = self.images.iter().filter(|image| (start..=end).contains(&image.at));
        let images: Vec<_> = images.map(|image| Image { at: image.at - start, ..image.clone() }).collect();
        let is_in = |place: &Range<usize>| start <= place.start && place.end <= end;
        let formulas = self.formulas.iter().filter(|formula| is_in(&formula.place));
        let times = self.times.iter().filter(|time| is_in(&time.place));
        let has_image = |link: &Link| images.iter().any(|image| image.link == Some(link.number));
        Words {
            text: self.text[start..end].to_owned(),
            looks: looks.filter(|(place, _)| !place.is_empty()).collect(),
            links: links.filter(|link| !link.place.is_empty() || has_image(link)).collect(),
            formulas: formulas.map(|formula| Formula { place: moved(&formula.place), ..formula.clone() }).collect(),
            times: times.map(|time| Time { place: moved(&time.place), ..time.clone() }).collect(),
            images,
        }
    }

    /// The words as a block, which `whole` makes of them. Where a formula is to stand on lines of its own the
    /// words before and after it do too.
    fn block(self, whole: impl FnOnce(Words) -> Block) -> Block {
        let words = |start: usize, end: usize| {
            // Between lines there is no space.
            let is_image = |at: usize| self.images.iter().any(|image| image.at == at);
            let text = &self.text[start..end];
            let [first, last] = [text.trim_start(), text.trim_end()].map(str::len);
            let from = if is_image(start) { start } else { end - first };
            let to = if is_image(end) { end } else { (start + last).max(from) };
            Some(self.piece(from..to)).filter(|words| !words.is_empty()).map(Block::Line)
        };
        let mut blocks = Vec::new();
        let mut from = 0;
        for Formula { place, tex, .. } in self.formulas.iter().filter(|formula| formula.is_apart) {
            blocks.extend(words(from, place.start));
            blocks.push(Block::Formula { source: format!("$${tex}$$"), tex: tex.clone() });
            from = place.end;
        }
        if blocks.is_empty() {
            return whole(self);
        }
        blocks.extend(words(from, self.text.len()));
        Block::Parted(blocks)
    }

    /// Whether nothing at `place` is code, a formula or a link.
    fn is_plain(&self, place: &Range<usize>) -> bool {
        let is_free = |other: &Range<usize>| other.end <= place.start || place.end <= other.start;
        let code = self.looks.iter().filter(|(_, look)| *look == Look::Code).map(|(place, _)| place);
        let formulas = self.formulas.iter().map(|formula| &formula.place);
        code.chain(formulas).chain(self.links.iter().map(|link| &link.place)).all(is_free)
    }

    /// Where the last picture stands: the text up to there stays as it is.
    fn last_image(&self) -> Option<usize> {
        self.images.last().map(|image| image.at)
    }

    /// Where the next words and the next picture will stand.
    fn end(&self) -> (usize, usize) {
        (self.text.len(), self.images.len())
    }

    /// All after `start`, an [`end`](Self::end) of before, has this look.
    fn look(&mut self, start: (usize, usize), look: Look) {
        let (text, image) = start;
        if text < self.text.len() {
            self.looks.push((text..self.text.len(), look));
        }
        self.images[image..].iter_mut().for_each(|image| image.looks.push(look));
    }
}

/// The blocks of `text`, from the first to the last.
pub(super) fn blocks(text: &str) -> Vec<Block> {
    Reader::new(text).blocks_up_to(usize::MAX)
}

/// The first `most` [`blocks`] of a file with this `text`, and whether there are more. The HTML is as it is
/// written, for the released client shows that of a file so, and a picture is a link to it.
pub(super) fn first_blocks(text: &str, most: usize) -> (Vec<Block>, bool) {
    let mut reader = Reader { is_file: true, has_formulas: false, ..Reader::new(text) };
    let blocks = reader.blocks_up_to(most);
    (blocks, reader.events.next().is_some())
}

/// The words of `blocks` and of all blocks in them, in order.
pub(super) fn each_words<'a>(blocks: &'a [Block], tell: &mut dyn FnMut(&'a Words)) {
    for block in blocks {
        match block {
            Block::Line(words) | Block::Paragraph(words) | Block::Heading(_, words) => tell(words),
            Block::Quote(blocks) | Block::Note(_, blocks) | Block::Parted(blocks) => each_words(blocks, tell),
            Block::Callout { note: Ok(Callout { blocks, .. }), .. } => each_words(blocks, tell),
            Block::List { items, .. } => items.iter().for_each(|item| each_words(item, tell)),
            Block::Table { head, rows, .. } => head.iter().chain(rows.iter().flatten()).for_each(&mut *tell),
            Block::Code { .. } | Block::Callout { .. } | Block::Formula { .. } | Block::Rule => {}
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
    /// How many links, pictures and times there were.
    links: usize,
    images: usize,
    times: usize,
    /// The mark of a footnote, before the first words of what it says.
    footnote: Option<String>,
    is_file: bool,
    /// Whether a formula is drawn there: not in a file, and not in a note.
    has_formulas: bool,
    /// In how many other blocks the next one is.
    depth: usize,
}

/// The words of one line or paragraph while they are read.
#[derive(Default)]
struct Line {
    words: Words,
    /// The looks a tag of HTML began, and where.
    begun: Vec<(Look, (usize, usize))>,
}

impl<'a> Reader<'a> {
    fn new(source: &'a str) -> Reader<'a> {
        let events = Parser::new_ext(source, DIALECT).into_offset_iter();
        let (is_file, has_formulas) = (false, true);
        Reader { source, events, links: 0, images: 0, times: 0, footnote: None, is_file, has_formulas, depth: 0 }
    }

    /// The blocks up to the end of what holds them.
    fn blocks(&mut self) -> Vec<Block> {
        self.depth += 1;
        let blocks = self.blocks_up_to(usize::MAX);
        self.depth -= 1;
        blocks
    }

    fn blocks_up_to(&mut self, most: usize) -> Vec<Block> {
        let mut blocks = Vec::new();
        let mut line = Line::default();
        while blocks.len() < most
            && let Some((event, place)) = self.events.next()
        {
            let block = match event {
                Event::Start(Tag::Paragraph) => self.words().block(Block::Paragraph),
                Event::Start(Tag::Heading { level, .. }) => Block::Heading(level as u8, self.words()),
                Event::Start(Tag::BlockQuote(_)) => Block::Quote(self.blocks()),
                Event::Start(Tag::List(start)) => Block::List { start, items: self.items() },
                Event::Start(Tag::CodeBlock(kind)) => self.code(&kind, place),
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
        (!line.words.is_empty()).then(|| self.finish(line).block(Block::Line))
    }

    fn items(&mut self) -> Vec<Vec<Block>> {
        let mut items = Vec::new();
        while let Some((Event::Start(_), _)) = self.events.next() {
            items.push(self.blocks());
        }
        items
    }

    fn code(&mut self, kind: &CodeBlockKind<'_>, place: Range<usize>) -> Block {
        let is_open = matches!(kind, CodeBlockKind::Fenced(_)) && !ends_with_fence(&self.source[place]);
        let mut info = match kind {
            CodeBlockKind::Fenced(info) => info.split_whitespace(),
            CodeBlockKind::Indented => "".split_whitespace(),
        };
        let language = info.next().unwrap_or_default().to_owned();
        let mut code = self.raw();
        code.truncate(code.strip_suffix('\n').unwrap_or(&code).len());
        // Where the released client draws one: not in a file, and not in another block.
        if self.depth == 0 && !self.is_file && language.eq_ignore_ascii_case("callout") {
            let note = self.callout(info, &code);
            return Block::Callout { source: code, is_open, note };
        }
        Block::Code { language, code, is_open }
    }

    /// The note with the text `source`, after what `about` says of it.
    fn callout<'b>(&mut self, mut about: impl Iterator<Item = &'b str>, source: &str) -> Result<Callout, Reason> {
        let kind = about.next().unwrap_or("info").to_lowercase();
        let tone = match &*kind {
            "info" => Tone::Info,
            "success" => Tone::Success,
            "warning" => Tone::Warning,
            "error" => Tone::Danger,
            _ => return Err(Reason::at(Message::AnswerNoteKind, 0, &kind)),
        };
        if source.trim().is_empty() {
            return Err(Reason::new(Message::AnswerNoteEmpty));
        }
        let title = about.collect::<Vec<_>>().join(" ");
        // Its links, pictures and times count among those of the answer.
        let of_note = Reader { has_formulas: false, depth: 1, ..Reader::new(source) };
        let mut inner = Reader { links: self.links, images: self.images, times: self.times, ..of_note };
        let blocks = inner.blocks();
        (self.links, self.images, self.times) = (inner.links, inner.images, inner.times);
        Ok(Callout { tone, title: Some(title).filter(|title| !title.is_empty()), blocks })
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
        if self.is_file {
            let code = raw.trim_end_matches('\n').to_owned();
            return Block::Code { language: String::from("HTML"), code, is_open: false };
        }
        let length = words.text.trim_end().len().max(words.last_image().unwrap_or_default());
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
        let start = line.words.end();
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
                if is_price {
                    line.words.text.push('$');
                    self.read_apart(&formula, line);
                    line.words.text.push('$');
                } else {
                    self.formula(&formula, false, line);
                }
            }
            Event::DisplayMath(formula) => self.formula(&formula, true, line),
            Event::FootnoteReference(label) => line.words.text.extend(["[^", &*label, "]"]),
            Event::InlineHtml(tag) if self.is_file => line.words.text.push_str(&tag),
            Event::InlineHtml(tag) => line.html(&tag, false),
            Event::SoftBreak => line.words.text.push(' '),
            Event::HardBreak => line.words.text.push('\n'),
            Event::Start(tag) => self.read_tag(&tag, line),
            Event::Html(_) | Event::TaskListMarker(_) | Event::Rule | Event::End(_) => {}
        }
    }

    /// Adds the formula `tex` to `line`.
    fn formula(&self, tex: &str, is_apart: bool, line: &mut Line) {
        let (text, dollars) = (&mut line.words.text, if is_apart { "$$" } else { "$" });
        let start = text.len();
        if !self.has_formulas || tex.trim().is_empty() {
            return text.extend([dollars, tex, dollars]);
        }
        // A picture stands in one line.
        text.extend([dollars, &*tex.replace('\n', " "), dollars]);
        let place = start..text.len();
        line.words.formulas.push(Formula { place, tex: tex.to_owned(), is_apart });
    }

    fn read_tag(&mut self, tag: &Tag<'a>, line: &mut Line) {
        if let Tag::Image { dest_url, title, .. } = tag
            && !self.is_file
        {
            let mut inner = Line::default();
            self.read_all(&mut inner);
            let (address, title) = (dest_url.to_string(), title.to_string());
            line.image(Image { address, words: inner.words.text, title, ..Image::default() });
            return;
        }
        let (start, links) = (line.words.end(), self.links);
        self.read_all(line);
        match tag {
            Tag::Strong => line.words.look(start, Look::Strong),
            Tag::Emphasis => line.words.look(start, Look::Slanted),
            Tag::Strikethrough => line.words.look(start, Look::Struck),
            Tag::Image { dest_url, .. } => {
                if line.words.text.len() == start.0 {
                    line.words.text.push_str(dest_url);
                }
                let place = start.0..line.words.text.len();
                if !place.is_empty() {
                    self.link(&mut line.words, place, dest_url.to_string());
                }
            }
            Tag::Link { link_type, dest_url, .. } => {
                // A picture in a link is part of its words.
                line.words.links.retain(|link| link.number < links);
                self.links = links;
                let scheme = if *link_type == LinkType::Email { "mailto:" } else { "" };
                let images = &mut line.words.images[start.1..];
                images.iter_mut().for_each(|image| image.link = Some(self.links));
                let place = start.0..line.words.text.len();
                if !(place.is_empty() && images.is_empty()) {
                    self.link(&mut line.words, place, format!("{scheme}{dest_url}"));
                }
            }
            _ => {}
        }
    }

    /// Reads `source`, which the parser took for something else, as words.
    fn read_apart(&mut self, source: &str, line: &mut Line) {
        let mut inner = Reader {
            source,
            events: Parser::new_inline(source, DIALECT.difference(Options::ENABLE_MATH)).into_offset_iter(),
            links: self.links,
            images: self.images,
            times: self.times,
            footnote: None,
            is_file: self.is_file,
            has_formulas: self.has_formulas,
            depth: self.depth,
        };
        while let Some((event, place)) = inner.events.next() {
            inner.read(event, place, line);
        }
        self.links = inner.links;
    }

    fn link(&mut self, words: &mut Words, place: Range<usize>, address: String) {
        words.links.push(Link { place, number: self.links, address });
        self.links += 1;
    }

    /// The words of `line`, with what a tag began and none ended, with the addresses in them as links, and with their
    /// times.
    fn finish(&mut self, mut line: Line) -> Words {
        for (look, start) in std::mem::take(&mut line.begun) {
            line.words.look(start, look);
        }
        let mut words = line.words;
        let mut from = 0;
        while let Some(place) = next_address(&words.text, from) {
            from = place.end;
            if words.is_plain(&place) {
                let address = &words.text[place.clone()];
                let scheme = if address.starts_with("www.") { "http://" } else { "" };
                let address = format!("{scheme}{address}");
                self.link(&mut words, place, address);
            }
        }
        words.links.sort_by_key(|link| link.place.start);
        from = 0;
        while let Some((place, second)) = next_time(&words.text, from) {
            from = place.end;
            if words.is_plain(&place) {
                words.times.push(Time { place, number: self.times, second });
                self.times += 1;
            }
        }
        for image in &mut words.images {
            image.number = self.images;
            self.images += 1;
        }
        words
    }
}

impl Line {
    /// Puts `image` after the words that are there.
    fn image(&mut self, image: Image) {
        self.words.images.push(Image { at: self.words.text.len(), ..image });
    }

    /// Takes `source` in: its words, its pictures, and of its tags those that say how words look. In a `block`
    /// a line stays a line, a paragraph ends one, and another tag parts the words around it as the cells of a
    /// table are.
    fn html(&mut self, source: &str, is_block: bool) {
        let mut rest = source;
        while let Some(begin) = rest.find('<') {
            self.html_words(&rest[..begin]);
            rest = &rest[begin..];
            let end = if rest.starts_with("<!--") { rest.find("-->").map(|end| end + 3) } else { tag_length(rest) };
            let (tag, after) = rest.split_at(end.unwrap_or(rest.len()));
            self.html_tag(tag, is_block);
            rest = after;
        }
        self.html_words(rest);
    }

    fn html_words(&mut self, words: &str) {
        let image = self.words.last_image();
        for letter in words.chars() {
            let text = &mut self.words.text;
            if letter == '\n' {
                text.truncate(text.trim_end_matches(' ').len().max(image.unwrap_or_default()));
            }
            // A picture is no word: between two of them a line ends in a space.
            let is_at_image = image == Some(text.len());
            let is_apart = !is_at_image && (text.is_empty() || text.ends_with(['\n', ' ']));
            if !letter.is_whitespace() {
                text.push(letter);
            } else if !is_apart {
                text.push(if letter == '\n' && !is_at_image { '\n' } else { ' ' });
            }
        }
    }

    /// Ends the line, unless it is empty.
    fn html_line(&mut self) {
        let image = self.words.last_image();
        let text = &mut self.words.text;
        text.truncate(text.trim_end_matches(' ').len().max(image.unwrap_or_default()));
        if image == Some(text.len()) || !(text.is_empty() || text.ends_with('\n')) {
            text.push('\n');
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
            "img" => return self.image(image_of(tag)),
            "p" | "div" | "center" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li" | "table" | "tr"
                if is_block =>
            {
                return self.html_line();
            }
            _ if is_block => return self.html_words(" "),
            _ => return,
        };
        if !tag.starts_with("</") {
            self.begun.push((look, self.words.end()));
        } else if let Some(at) = self.begun.iter().rposition(|(begun, _)| *begun == look) {
            let (_, start) = self.begun.remove(at);
            self.words.look(start, look);
        }
    }
}

/// How long the tag at the start of `source` is. A `>` in quotes does not end it.
fn tag_length(source: &str) -> Option<usize> {
    let mut quote = None;
    let end = source.find(|letter| {
        match quote {
            Some(open) if open == letter => quote = None,
            None if matches!(letter, '"' | '\'') => quote = Some(letter),
            _ => return letter == '>' && quote.is_none(),
        }
        false
    });
    end.or_else(|| source.find('>')).map(|end| end + 1)
}

/// The picture a tag of HTML stands for.
fn image_of(tag: &str) -> Image {
    let text = |name| attribute(tag, name).unwrap_or_default();
    let length = |name| {
        let value = attribute(tag, name)?;
        let value = value.trim_start();
        let digits = value.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(value.len());
        let number = value[..digits].parse().ok()?;
        let unit = value[digits..].trim_start_matches(|letter: char| letter == '.' || letter.is_ascii_digit());
        Some(if unit.starts_with('%') { Length::Percent(number) } else { Length::Points(number) })
    };
    let [address, words, title] = ["src", "alt", "title"].map(text);
    Image { address, words, title, width: length("width"), height: length("height"), ..Image::default() }
}

/// What a tag of HTML says for `wanted`.
fn attribute(tag: &str, wanted: &str) -> Option<String> {
    let mut rest = tag.trim_start_matches('<').trim_start_matches(|letter: char| letter.is_ascii_alphanumeric());
    loop {
        rest = rest.trim_start_matches(|letter: char| letter.is_whitespace() || letter == '/');
        let ends = |letter: char| letter.is_whitespace() || matches!(letter, '=' | '/' | '>');
        let (name, after) = rest.split_at(rest.find(ends).unwrap_or(rest.len()));
        if name.is_empty() {
            return None;
        }
        rest = after.trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=').map(str::trim_start) {
            let quoted = ['"', '\''].into_iter().find_map(|quote| after.strip_prefix(quote)?.split_once(quote));
            let ends = |letter: char| letter.is_whitespace() || letter == '>';
            (value, rest) = quoted.unwrap_or_else(|| after.split_at(after.find(ends).unwrap_or(after.len())));
        }
        if name.eq_ignore_ascii_case(wanted) {
            let letters = [("&quot;", "\""), ("&#39;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")];
            return Some(letters.iter().fold(value.to_owned(), |value, (word, letter)| value.replace(word, letter)));
        }
    }
}

/// Whether the last line of `source`, which begins with a fence, is one that ends it.
fn ends_with_fence(source: &str) -> bool {
    let source = source.trim_end();
    let sign = if source.starts_with('~') { '~' } else { '`' };
    let length = source.len() - source.trim_start_matches(sign).len();
    let last = source.rsplit_once('\n').map(|(_, last)| last.trim_start());
    last.is_some_and(|last| last.len() >= length && last.trim_start_matches(sign).is_empty())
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
        let code = |language: &str, code: &str| {
            let (language, code) = (language.to_owned(), code.to_owned());
            Block::Code { language, code, is_open: false }
        };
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
    fn code_is_open_until_a_fence_as_long_ends_it() {
        let is_open = |text: &str| match &blocks(text)[..] {
            [.., Block::Code { is_open, .. }] => *is_open,
            blocks => panic!("{text}: {blocks:?}"),
        };
        for text in ["```", "```x", "```x\na", "```x\na\n``", "````\na\n```", "~~~x\na\n```", "一\n\n```x\na ```"] {
            assert!(is_open(text), "{text}");
        }
        for text in
            ["```x\na\n```", "```\n```", "````\na\n`````  \n", "~~~x\na\n  ~~~\n\n", "    a", "  ```\n  a\n  ```"]
        {
            assert!(!is_open(text), "{text}");
        }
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
        let text =
            "[一](https://a.cn/1) 与 <b@c.cn>\n\n- [二](src/二.ts)\n\n[![图](a.png)](https://a.cn) [](b.cn) [三](c.cn)";
        let wanted = [
            ("一", "https://a.cn/1"),
            ("b@c.cn", "mailto:b@c.cn"),
            ("二", "src/二.ts"),
            // Of one around a picture there are no words, and of one around nothing there is nothing to press.
            ("", "https://a.cn"),
            ("三", "c.cn"),
        ];
        assert_eq!(links(text), wanted.map(|(words, address)| (words.to_owned(), address.to_owned())));
        let mut numbers = Vec::new();
        each_words(&blocks(text), &mut |words| numbers.extend(words.links.iter().map(|link| link.number)));
        assert_eq!(numbers, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_picture_stands_between_the_words_and_knows_its_link() {
        let words = only("前 ![一 **张** 图](https://a.cn/1.png \"说明\") 后 [字 ![](b.png)字](c.cn)![三](<d e.png>)");
        assert_eq!(words.text, "前  后 字 字");
        let image = |at, number, address: &str| Image { at, number, address: address.to_owned(), ..Image::default() };
        let one =
            Image { words: "一 张 图".to_owned(), title: "说明".to_owned(), ..image(4, 0, "https://a.cn/1.png") };
        let two = Image { link: Some(0), ..image(13, 1, "b.png") };
        let three = Image { words: "三".to_owned(), ..image(16, 2, "d e.png") };
        assert_eq!(words.images, [one, two, three]);
        // Its words look as those around them.
        let words = only("**粗 ![一](a.png)**![二](a.png) ~~*![三](a.png)*~~ <b><img src=a.png></b><img src=a.png>");
        let looks: Vec<_> = words.images.iter().map(|image| &image.looks[..]).collect();
        assert_eq!(looks, [&[Look::Strong][..], &[], &[Look::Slanted, Look::Struck], &[Look::Strong], &[]]);
        // What goes on in a formula that is none counts on.
        let price = only("$5 ![一](a.png) 与 $6 ![二](b.png)");
        assert_eq!(price.text, "$5  与 $6 ");
        assert_eq!(price.images.iter().map(|image| (image.at, image.number)).collect::<Vec<_>>(), [(3, 0), (11, 1)]);
    }

    #[test]
    fn a_tag_of_a_picture_says_its_address_and_its_size() {
        let images = |text: &str| {
            let mut images = Vec::new();
            each_words(&blocks(text), &mut |words| {
                images.extend(
                    words.images.iter().map(|image| (image.at, image.address.clone(), image.width, image.height)),
                );
            });
            images
        };
        let [points, percent] = [Length::Points, Length::Percent];
        let words =
            "字 <img src=\"https://a.cn/?a=1&amp;b=2\" alt='a > b' width=120> 与 <IMG height=\"40px\" src=b.png/>";
        assert_eq!(only(words).text, "字  与 ");
        assert_eq!(only(words).images[0].words, "a > b");
        let found = [
            (4, "https://a.cn/?a=1&b=2".to_owned(), Some(points(120)), None),
            (9, "b.png/".to_owned(), None, Some(points(40))),
        ];
        assert_eq!(images(words), found);
        // In a block pictures written on lines of their own stand in one line, as far as their paragraph goes.
        let block = "<p align=\"center\">\n  <a href=\"x\"><img src=\"a.png\" width=\"50.5%\"></a>\n  <img src='b.png'>\n</p>\n<p>字</p>";
        assert_eq!(only(block).text, " \n字");
        let found = [(0, "a.png".to_owned(), Some(percent(50)), None), (1, "b.png".to_owned(), None, None)];
        assert_eq!(images(block), found);
        assert_eq!(images("<img alt=\"无\" width=auto>"), [(0, String::new(), None, None)]);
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
    fn a_time_is_none_in_code_in_a_formula_and_in_a_link() {
        let text = "开场 [00:05],**[12:30]**\n\n`[00:06]` $x[00:07]$ [[00:08]](a.cn) https://a.cn/[00:09]\n\n| 梨 | [1:02:03] |\n|-|-|\n\n\
                    ```callout\n[02:00]\n```\n\n```\n[00:10]\n```\n\n[90:00]";
        let mut times = Vec::new();
        each_words(&blocks(text), &mut |words| {
            times.extend(words.times.iter().map(|time| (words.text[time.place.clone()].to_owned(), time.number)));
        });
        let wanted = ["[00:05]", "[12:30]", "[1:02:03]", "[02:00]", "[90:00]"];
        assert_eq!(times, wanted.map(str::to_owned).into_iter().zip(0..).collect::<Vec<_>>());
        assert_eq!(links("$\\href{https://a.cn}{x}$"), [], "nor is an address in a formula one to press");
    }

    #[test]
    fn a_formula_stays_as_it_was_written_and_a_price_is_none() {
        assert_eq!(only("$a_1 * b * c_1$ 与 $\\{x\\}$").text, "$a_1 * b * c_1$ 与 $\\{x\\}$");
        // One on lines of its own is a block of its own.
        let apart = |source: &str, tex: &str| Block::Formula { source: source.to_owned(), tex: tex.to_owned() };
        let sum = apart("$$\\sum_{i} x_i$$", "\\sum_{i} x_i");
        assert_eq!(blocks("$$\\sum_{i} x_i$$"), [Block::Parted(vec![sum])]);
        let [before, after] = ["前", "后"].map(|words| Block::Line(plain(words)));
        let lines = apart("$$\na_1\n= b_1\n$$", "\na_1\n= b_1\n");
        assert_eq!(blocks("前 $$\na_1\n= b_1\n$$ 后"), [Block::Parted(vec![before, lines, after])]);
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
