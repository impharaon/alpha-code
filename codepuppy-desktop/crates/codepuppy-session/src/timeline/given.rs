//! The files that went with messages and that calls gave beside their words. The timeline knows what each is called and
//! who has it, never what is in it.

use codepuppy_contracts::entities::{MessageId, PartId, SessionId};
use codepuppy_contracts::session::{GivenFile, StepResult};

use super::{AttachmentPart, PartContent, SessionTimeline};
use crate::Snapshot;

/// What the file at `index` of those `call` gave goes by among the parts of its message. `None` for a call whose own name
/// leaves no room for that.
pub fn given_part(call: &PartId, index: usize) -> Option<PartId> {
    PartId::new(format!("{call}:file:{index}")).ok()
}

/// Who has what is in a file of a chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileSource<'a> {
    /// This address, which carries it or says where it is on this computer.
    Address(&'a str),
    /// The engine.
    Engine(StoredFile),
}

/// Which file of a message the engine is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoredFile {
    /// This one, as it went out with the message.
    Sent(PartId),
    /// The one that stands at `index` in what `call` answered.
    Given { call: PartId, index: usize },
}

impl Snapshot {
    /// [`SessionTimeline::given`] in whichever chat has the message, and that chat.
    pub fn given(&self, id: &MessageId, part: &PartId) -> Option<(&SessionId, &PartId, &GivenFile)> {
        self.timelines.iter().find_map(|(session, timeline)| {
            let (call, file) = timeline.given(id, part)?;
            Some((session, call, file))
        })
    }
}

impl SessionTimeline {
    /// The file that goes by `part` in the message `id`, and the call that gave it.
    pub fn given(&self, id: &MessageId, part: &PartId) -> Option<(&PartId, &GivenFile)> {
        self.message(id)?.parts.iter().find_map(|known| {
            let PartContent::ToolCall(call) = &known.content else { return None };
            let Some(StepResult::Given(files)) = call.display.facts.result.as_deref() else { return None };
            let is_it = |file: &&GivenFile| given_part(&known.id, file.index).as_ref() == Some(part);
            files.iter().find(is_it).map(|file| (&known.id, file))
        })
    }

    /// Who has the file that goes by `part` in the message `id`. A file that was sent may be another one by now where it
    /// lay then, so that is asked of the engine; as is one nobody here knows.
    pub fn source_of(&self, id: &MessageId, part: &PartId) -> FileSource<'_> {
        if let Some(carried) = self.attached(id, part).and_then(AttachmentPart::as_sent) {
            return FileSource::Address(carried);
        }
        let given =
            self.given(id, part).map(|(call, file)| StoredFile::Given { call: call.clone(), index: file.index });
        FileSource::Engine(given.unwrap_or_else(|| StoredFile::Sent(part.clone())))
    }
}
