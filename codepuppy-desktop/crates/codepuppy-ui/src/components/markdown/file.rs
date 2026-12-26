//! What the released client draws of a file in another way than of an answer (`markdown-prose.tsx`).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use super::link_in;
use super::parse::{Block, Words, first_blocks};
use crate::theme::Tone;

/// What a quote begins with that is a note, and its tone.
const NOTES: [(&str, Tone); 5] = [
    ("[!NOTE]", Tone::Info),
    ("[!IMPORTANT]", Tone::Info),
    ("[!TIP]", Tone::Success),
    ("[!WARNING]", Tone::Warning),
    ("[!CAUTION]", Tone::Danger),
];

/// The most blocks of a file that are drawn.
const MOST_BLOCKS: usize = 2000;

/// A file in Markdown as it is drawn, for [`Markdown::of_file`](super::Markdown::of_file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownFile(Arc<Page>);

#[derive(Debug, PartialEq, Eq)]
struct Page {
    blocks: Vec<Block>,
    is_cut: bool,
    /// Tells it from another text.
    mark: u64,
}

impl MarkdownFile {
    /// Reads `text`, which takes the longer the more it is: this belongs on a thread that draws nothing.
    pub fn read(text: &str) -> MarkdownFile {
        let (blocks, is_cut) = first_blocks(text, MOST_BLOCKS);
        let mut mark = DefaultHasher::new();
        text.hash(&mut mark);
        MarkdownFile(Arc::new(Page { blocks: of_file(blocks), is_cut, mark: mark.finish() }))
    }

    /// The address of the link with this number, as it was written.
    pub fn link(&self, number: usize) -> Option<String> {
        link_in(&self.0.blocks, number)
    }

    pub(super) fn blocks(&self) -> &[Block] {
        &self.0.blocks
    }

    /// Whether the file has more blocks.
    pub(super) fn is_cut(&self) -> bool {
        self.0.is_cut
    }

    pub(super) fn mark(&self) -> u64 {
        self.0.mark
    }
}

/// `blocks` as those of a file: the paragraphs of an item ask for no room, and a quote that begins with a mark
/// is a note.
fn of_file(blocks: Vec<Block>) -> Vec<Block> {
    let blocks = blocks.into_iter().map(|block| match block {
        Block::Quote(blocks) => match note(&blocks) {
            Some((tone, rest)) => {
                let first = Some(rest).filter(|words| !words.is_empty()).map(Block::Paragraph);
                Block::Note(tone, of_file(first.into_iter().chain(blocks.into_iter().skip(1)).collect()))
            }
            None => Block::Quote(of_file(blocks)),
        },
        Block::List { start, items } => {
            let close = |block| if let Block::Paragraph(words) = block { Block::Line(words) } else { block };
            let items = items.into_iter().map(|item| of_file(item).into_iter().map(close).collect());
            Block::List { start, items: items.collect() }
        }
        block => block,
    });
    blocks.collect()
}

/// The tone of a note, and its first words without the mark.
fn note(blocks: &[Block]) -> Option<(Tone, Words)> {
    let Some(Block::Paragraph(words)) = blocks.first() else { return None };
    NOTES.iter().find_map(|(mark, tone)| {
        let is_marked = words.text.get(..mark.len())?.eq_ignore_ascii_case(mark);
        let rest = words.text.get(mark.len()..)?;
        is_marked.then(|| (*tone, words.after(words.text.len() - rest.trim_start().len())))
    })
}
