//! Where the tools of this computer stand that read the files of messages, as the engine says it for the folder of a
//! chat. It is asked once for each folder in which that matters, and once more when a connector may have changed.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration};

use crate::timeline::ReaderState;

/// Where each of them stands, by the connector it belongs to.
pub type ReaderStates = BTreeMap<&'static str, ReaderState>;

#[derive(Debug, Default)]
pub struct FileReaders {
    /// The engine that said the rest.
    engine: Option<EngineGeneration>,
    states: BTreeMap<CanonicalDirectory, ReaderStates>,
    /// The folders it was asked about since a connector changed.
    asked: BTreeSet<CanonicalDirectory>,
}

impl FileReaders {
    /// The engine of `generation` runs: what another one said counts no more. Returns whether it is another one.
    pub fn go_by(&mut self, generation: EngineGeneration) -> bool {
        let is_another = self.engine.replace(generation) != Some(generation);
        if is_another {
            self.states.clear();
            self.asked.clear();
        }
        is_another
    }

    /// The connectors may not be as they were. Until the engine says so they stand where they stood.
    pub fn changed(&mut self) {
        self.asked.clear();
    }

    /// The folder to ask about next, out of `folders`: those of the chats with a file that waits for its reader or was
    /// not read. It is taken to be asked about from now on.
    pub fn next<'a>(
        &mut self,
        folders: impl IntoIterator<Item = &'a CanonicalDirectory>,
    ) -> Option<CanonicalDirectory> {
        let next = folders.into_iter().find(|folder| !self.asked.contains(*folder))?;
        self.asked.insert(next.clone());
        Some(next.clone())
    }

    /// The engine could not be asked about `folder` after all.
    pub fn forget(&mut self, folder: &CanonicalDirectory) {
        self.asked.remove(folder);
    }

    /// The engine says where they stand in `folder`.
    pub fn told(&mut self, folder: CanonicalDirectory, states: ReaderStates) {
        self.states.insert(folder, states);
    }

    /// Where they stand in `folder`, by the engine of `running`. `None` while that has not said it, and while none runs.
    pub fn stand_in(&self, folder: &CanonicalDirectory, running: Option<EngineGeneration>) -> Option<&ReaderStates> {
        running.filter(|running| self.engine == Some(*running)).and_then(|_| self.states.get(folder))
    }
}
