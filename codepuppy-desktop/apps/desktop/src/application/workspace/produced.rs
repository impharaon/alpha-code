//! The documents a chat and its subagents wrote in the open folder, as the record of their tool calls has
//! them. A document that passed the check of its tool is marked for as long as it is still that file.

use codepuppy_preview::is_document;
use codepuppy_workspace::{ChatFound, ChatReads, FinishedFile, TurnFile};
use feature_workspace::{ProducedFileView, ProducedState};

use super::chat_reads::ChatReader;
use super::*;
use crate::application::engine_events::Wanted;

/// The documents of the chats that windows show.
pub(super) type ProducedFiles = ChatReads<Vec<FinishedFile>>;

const PRODUCED: ChatReader<Vec<FinishedFile>> =
    ChatReader { kept: |own| &mut own.produced, subject: "conversation.files", wanted: Wanted::Files };

impl HostCore {
    /// What `window` lists of the documents of its chat. A chat without a turn wrote none.
    pub(super) fn produced_state(&self, state: &WindowState) -> ProducedState {
        let Some(session) = state.chat.as_ref().and_then(|chat| chat.session.as_ref()) else {
            return ProducedState::Files(Vec::new());
        };
        let files = match self.workspace.produced.of(session) {
            None | Some(ChatFound::Reading) => return ProducedState::Reading,
            Some(ChatFound::Failed) => return ProducedState::Failed,
            Some(ChatFound::Is(files)) => files,
        };
        let view = |file: &FinishedFile| ProducedFileView { path: file.path.clone(), is_checked: file.is_checked };
        ProducedState::Files(files.iter().map(view).collect())
    }

    /// The files of the turn of `session` that `opened` began, whose calls say that they `made` some in `folder`.
    pub(in crate::application) fn files_of_turn(
        &self,
        session: &SessionId,
        opened: &MessageId,
        made: (Option<&CanonicalDirectory>, &[String]),
    ) -> Vec<TurnFile> {
        self.workspace.turn_files.listed(session, opened, made, is_document)
    }

    /// What the engine said of the last turns of `chats` is known of these turns from now on.
    pub(super) fn hear_of_turns(&mut self, chats: &BTreeSet<SessionId>) {
        self.workspace.turn_files.keep(chats);
        for session in chats {
            let WorkspaceScope { reviews, turn_files, .. } = &mut self.workspace;
            if reviews.known(session).is_some_and(|review| turn_files.hear(session, review)) {
                self.windows.redraw_chat(session);
            }
        }
    }

    pub(super) fn read_produced(&mut self, window: WindowId, session: SessionId, directory: CanonicalDirectory) {
        let disk = self.workspace.disk.clone();
        self.read_chat(&PRODUCED, window, session, true, move |engine, session, generation| {
            Some(match engine.tool_writes(session, generation)? {
                Ok(writes) => ChatFound::Is(disk.finished(&directory, writes, is_document)),
                Err(_) => ChatFound::Failed,
            })
        });
    }

    /// The engine that was started to say what `session` wrote runs, or does not.
    pub(in crate::application) fn files_engine_started(&mut self, session: SessionId, runs: bool) {
        self.workspace.produced.engine_started(&session, runs);
    }

    /// Checks the documents of `workspace` again of which `changed` names one: it may not be the file its
    /// tool checked any more.
    pub(super) fn check_produced(&mut self, workspace: &WorkspaceId, changed: impl Fn(&str) -> bool) {
        let shares = self.windows.values().filter_map(|state| state.chat.as_ref());
        let sessions: BTreeSet<SessionId> =
            shares.filter(|chat| chat.workspace == *workspace).filter_map(|chat| chat.session.clone()).collect();
        for session in sessions {
            self.workspace.produced.look_again(&session, |files| files.iter().any(|file| changed(&file.path)));
        }
    }

    pub(super) fn read_produced_again(&mut self, window: WindowId) -> Result<(), HostError> {
        if let Some(session) = self.chat_of(window)?.session {
            self.workspace.produced.start_over(&session);
        }
        Ok(())
    }
}
