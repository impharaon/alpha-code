//! What the released client draws of a file in another way than of an answer (`markdown-prose.tsx`).

use super::parse::{Block, Words};
use crate::theme::Tone;

/// What a quote begins with that is a note, and its tone.
const NOTES: [(&str, Tone); 5] = [
    ("[!NOTE]", Tone::Info),
    ("[!IMPORTANT]", Tone::Info),
    ("[!TIP]", Tone::Success),
    ("[!WARNING]", Tone::Warning),
    ("[!CAUTION]", Tone::Danger),
];

/// `blocks` as those of a file: the paragraphs of an item ask for no room, and a quote that begins with a mark
/// is a note.
pub(super) fn of_file(blocks: Vec<Block>) -> Vec<Block> {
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
