//! Whether the assistant has read a file the user attached.
//!
//! What is in a text goes along in its message. A document and a clip stay on this computer, and a tool reads them
//! when the model asks for it. The timeline has those calls, and what one of them ended with says that a file was read
//! ([`FileReading`]), never what the model says of it.

use codepuppy_contracts::entities::MessageId;

use super::{AttachmentPart, ExecutionStatus, PartContent, SessionTimeline};

/// A file of a message that a call was to read, and what became of that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileReading {
    /// The address the file has in its message.
    pub url: String,
    pub outcome: ReadingOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadingOutcome {
    AtWork,
    Read,
    /// There is no word in it, as in a scan.
    Blank,
    Failed(ReadingFault),
}

/// Why a file could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadingFault {
    /// Its reader was not there.
    NotRunning,
    TimedOut,
    Unreadable,
    /// Nobody said why.
    Unsaid,
}

/// Where the tool of this computer stands that reads a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderState {
    Runs,
    Starts,
    /// It is switched off, did not start, or nobody has it.
    Gone,
}

/// What became of a file that went out with a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    /// What is in it was in the message.
    Sent,
    /// It is there for its reader, which nobody has asked for it yet or which is at it.
    Kept,
    /// It is, but the reader only starts.
    Waits,
    Read,
    Blank,
    Failed(ReadingFault),
    /// The turn is over without it.
    NotRead,
}

impl SessionTimeline {
    /// What became of `file`, which the message `id` carries. `reader` says where the tool stands that reads it, and is
    /// `None` while nobody knows. `None` when there is nothing to say: of a picture, and of a clip nobody read, as what
    /// is said in one may have gone along in words.
    pub fn file_state(&self, id: &MessageId, file: &AttachmentPart, reader: Option<ReaderState>) -> Option<FileState> {
        if file.reader.is_none() {
            return matches!(file.mime.as_str(), "text/plain" | "application/x-directory").then_some(FileState::Sent);
        }
        let told = self.last_reading(id, &file.url);
        if file.class().media().is_some() {
            return told.filter(|state| *state != FileState::Kept);
        }
        Some(told.unwrap_or_else(|| match reader {
            Some(ReaderState::Gone) => FileState::Failed(ReadingFault::NotRunning),
            _ if !self.may_still_read(id) => FileState::NotRead,
            Some(ReaderState::Starts) => FileState::Waits,
            _ => FileState::Kept,
        }))
    }

    /// What the calls since the message `id` made of its file at `url`. Once read it is read, whatever a later call met.
    fn last_reading(&self, id: &MessageId, url: &str) -> Option<FileState> {
        let since = self.messages.since(self.messages.place(id)?);
        let calls = since.iter().flat_map(|message| &message.parts).filter_map(|part| match &part.content {
            PartContent::ToolCall(call) => Some(&call.display),
            _ => None,
        });
        let states = calls.flat_map(|call| {
            let of_file =
                call.facts.readings.iter().flat_map(|readings| readings.iter()).filter(|reading| reading.url == url);
            of_file.filter_map(|reading| match reading.outcome {
                // The call ended without a word on it.
                ReadingOutcome::AtWork if call.status.is_terminal() => None,
                ReadingOutcome::AtWork => Some(FileState::Kept),
                ReadingOutcome::Read => Some(FileState::Read),
                ReadingOutcome::Blank => Some(FileState::Blank),
                ReadingOutcome::Failed(fault) => Some(FileState::Failed(fault)),
            })
        });
        const fn weight(state: &FileState) -> u8 {
            match state {
                FileState::Read => 3,
                FileState::Blank => 2,
                FileState::Failed(_) => 1,
                _ => 0,
            }
        }
        // Of equals the last.
        states.max_by_key(weight)
    }

    /// Whether the turn the message `id` belongs to goes on or is still to begin.
    fn may_still_read(&self, id: &MessageId) -> bool {
        let is_last = || self.last_said() == Some(id);
        let is_of = |turn| self.message(id).is_some_and(|message| message.turn_id.as_ref() == turn);
        match &self.status {
            ExecutionStatus::Running { turn_id: Some(turn) } => is_of(Some(turn)) || is_last(),
            // Nobody knows what happens without the stream.
            ExecutionStatus::Running { turn_id: None }
            | ExecutionStatus::Stopping
            | ExecutionStatus::Disconnected { .. } => is_last(),
            ExecutionStatus::Idle | ExecutionStatus::CutOff => self.phase().is_some() && is_last(),
        }
    }
}
