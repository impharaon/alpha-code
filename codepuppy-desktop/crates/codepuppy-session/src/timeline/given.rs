//! The files calls gave beside their words. The timeline knows what each is called and who has it, never what is in it.

use codepuppy_contracts::entities::{MessageId, PartId, SessionId};
use codepuppy_contracts::session::{GivenFile, StepResult};

use super::{PartContent, SessionTimeline};
use crate::Snapshot;

/// What the file at `index` of those `call` gave goes by among the parts of its message. `None` for a call whose own name
/// leaves no room for that.
pub fn given_part(call: &PartId, index: usize) -> Option<PartId> {
    PartId::new(format!("{call}:file:{index}")).ok()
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
}
