//! The files a turn left, under its answer: what each is called and how large it is. A press shows it beside the chat.

use codepuppy_ui::components::{ProducedFile, Stack, Text, TextSize};
use codepuppy_ui::{I18nCatalog, Message, Node};

use crate::steps::link_to;
use crate::turns::{digest, mark};
use crate::{FILES, FileMuch, TimelineRowView, TurnFileView, TurnView};

/// The most of them that are shown (`TURN_DIFF_FILES_MAX` of the released client).
const MOST: usize = 24;
/// As wide as an answer.
const WIDEST: u16 = 760;

/// `bytes` as the released client writes them (`features/activity/format.ts`).
#[expect(clippy::cast_precision_loss, reason = "the size of a file, to be read")]
fn size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    match bytes as f64 {
        many if many >= KB * KB * KB => format!("{:.1} GB", many / (KB * KB * KB)),
        many if many >= KB * KB => format!("{:.0} MB", many / (KB * KB)),
        many if many >= KB => format!("{:.0} KB", many / KB),
        _ => format!("{bytes} B"),
    }
}

/// The files of the turn keyed `turn`, whose first row is `first`.
pub(crate) fn node(turn: &str, first: &TimelineRowView, facts: &TurnView, catalog: &I18nCatalog) -> Option<Node> {
    let key = format!("{turn}:files");
    let file = |(at, file): (usize, &TurnFileView)| {
        let pill = ProducedFile::new(format!("{key}:{at}"), file.name.clone());
        let pill = match file.much {
            Some(FileMuch::Bytes(bytes)) => pill.size(size(bytes)),
            Some(FileMuch::Lines { added, removed }) => pill.lines((added, removed)),
            None => pill,
        };
        if !file.opens {
            return pill.label(file.path.clone()).into();
        }
        let pill = pill.label(catalog.filled(Message::ConversationTurnFilesOpen, &file.path));
        pill.press((FILES, mark(&first.part) | digest(&file.path) as usize)).into()
    };
    let files: Vec<Node> = facts.files.iter().enumerate().take(MOST).map(file).collect();
    let more = facts.files.len().saturating_sub(MOST);
    let more = (more > 0).then(|| {
        let words = catalog.filled(Message::ConversationTurnFilesMore, &more.to_string());
        Text::new(format!("{key}:more"), words).size(TextSize::Caption).muted().into()
    });
    let title = Text::new(format!("{key}:title"), Message::ConversationTurnFiles).size(TextSize::Caption).muted();
    let row: Node = Stack::row(format!("{key}:row")).children(files).into();
    let all = [title.into(), row].into_iter().chain(more).collect();
    (!facts.files.is_empty()).then(|| Stack::column(key).gap(6).max_width(WIDEST).children(all).into())
}

/// The link to the file of `turn` that is marked with `number`.
pub(crate) fn pressed(turn: &TurnView, number: usize) -> Option<String> {
    let file = turn.files.iter().find(|file| file.opens && digest(&file.path) as usize == number)?;
    Some(link_to(&file.path))
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn a_size_is_written_as_the_released_client_writes_it() {
        let written = [0, 1_023, 1_024, 49_300, 1_048_576, 7_900_000, 3_221_225_472].map(size);
        assert_eq!(written, ["0 B", "1023 B", "1 KB", "48 KB", "1 MB", "8 MB", "3.0 GB"]);
    }
}
