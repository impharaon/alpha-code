//! The user's tool settings, written for the extension of an engine: it reads them in the engine's data
//! folder and cannot write there from inside its fence.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Instant;

use codepuppy_contracts::entities::{EngineGeneration, EnginePurpose};
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
use codepuppy_permissions::tool_policy::tool_policy_document;
use codepuppy_platform::process::EndState;
use codepuppy_storage::{WriteHardening, read_raw, write_durable};

use crate::client::wire::lock;
use crate::sidecar_wire::{ToolPolicyWriteReply, ToolPolicyWriteRequest};

/// Who may write the tool settings of one data root now, and who does.
///
/// Every engine there has the same documents. What the user decided in one counts only while that one is on: the next may
/// have been told something else by now. So each write takes its turn at the document, and only then looks for that.
#[derive(Default)]
pub struct ToolSettings {
    writes: Mutex<Writes>,
    moved: Condvar,
}

#[derive(Default)]
struct Writes {
    on: HashMap<EnginePurpose, EngineGeneration>,
    /// The documents that are written now, by the name of the file, each for the engine it was decided in.
    under_way: HashMap<String, EngineGeneration>,
}

impl Writes {
    fn is_on(&self, engine: EngineGeneration) -> bool {
        self.on.values().any(|on| *on == engine)
    }
}

/// The turn of one write at its document.
struct Turn<'a> {
    of: &'a ToolSettings,
    document: String,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        lock(&self.of.writes).under_way.remove(&self.document);
        self.of.moved.notify_all();
    }
}

impl ToolSettings {
    /// `engine` is the one for `purpose` from now on. Nothing is written any more that was decided in the one before it.
    pub fn begins(&self, purpose: EnginePurpose, engine: EngineGeneration) {
        lock(&self.writes).on.insert(purpose, engine);
        self.moved.notify_all();
    }

    /// Has `write` do what `request` asks, which was decided in `engine`, as soon as nobody else writes that document. It
    /// is not done, and the engine is told so, where that engine is not on any more by then.
    pub fn write(
        &self,
        engine: EngineGeneration,
        request: &ToolPolicyWriteRequest,
        write: impl FnOnce() -> ToolPolicyWriteReply,
    ) -> ToolPolicyWriteReply {
        let document = match request {
            ToolPolicyWriteRequest::Save { partition, .. } | ToolPolicyWriteRequest::Reset { partition } => {
                partition.file_name()
            }
            ToolPolicyWriteRequest::Malformed => return write(),
        };
        let Some(_turn) = self.turn(engine, document) else {
            return ToolPolicyWriteReply::failed("the engine this was decided in is not running any more");
        };
        write()
    }

    fn turn(&self, engine: EngineGeneration, document: String) -> Option<Turn<'_>> {
        let waits = |writes: &mut Writes| writes.is_on(engine) && writes.under_way.contains_key(&document);
        let mut writes = self.moved.wait_while(lock(&self.writes), waits).unwrap_or_else(PoisonError::into_inner);
        if !writes.is_on(engine) {
            return None;
        }
        writes.under_way.insert(document.clone(), engine);
        drop(writes);
        Some(Turn { of: self, document })
    }

    /// `engine` ended: no write that was decided in it begins any more. Waits until `until` for one that has begun.
    pub fn end(&self, engine: EngineGeneration, until: Instant) -> EndState {
        lock(&self.writes).on.retain(|_, on| *on != engine);
        self.moved.notify_all();
        self.are_over(until, |by| by == engine)
    }

    /// The host ends: waits until `until` for every write that has begun, also for one that was decided in an engine which
    /// ended before.
    pub fn have_ended(&self, until: Instant) -> EndState {
        self.are_over(until, |_| true)
    }

    fn are_over(&self, until: Instant, is_meant: impl Fn(EngineGeneration) -> bool) -> EndState {
        let is_at_it = |writes: &mut Writes| writes.under_way.values().any(|by| is_meant(*by));
        let left = until.saturating_duration_since(Instant::now());
        let waited = self.moved.wait_timeout_while(lock(&self.writes), left, is_at_it);
        let mut writes = waited.unwrap_or_else(PoisonError::into_inner).0;
        if is_at_it(&mut writes) { EndState::StillThere } else { EndState::Ended }
    }
}

/// Does what `request` asks in `folder`, whole or not at all: whatever goes wrong, the document there was
/// is the one that counts.
pub fn write_tool_policy(
    folder: &Path,
    request: &ToolPolicyWriteRequest,
    now: UtcTimestamp,
    hardening: &dyn WriteHardening,
) -> ToolPolicyWriteReply {
    match request {
        ToolPolicyWriteRequest::Malformed => ToolPolicyWriteReply::failed("malformed tool policy write request"),
        ToolPolicyWriteRequest::Save { partition, records } => {
            let bytes = match tool_policy_document(partition, records) {
                Ok(bytes) => bytes,
                Err(refused) => return ToolPolicyWriteReply::failed(refused.to_string()),
            };
            let path = folder.join(partition.file_name());
            let is_there = || matches!(read_raw(&path), Ok(RawReadOutcome::Bytes(found)) if found == bytes);
            match write_durable(&path, &bytes, Confidentiality::Ordinary, hardening) {
                Ok(_) => ToolPolicyWriteReply::written(None),
                // It may be there all the same: what the engine reads next decides.
                Err(MutationFailure::Ambiguous { .. }) if is_there() => ToolPolicyWriteReply::written(None),
                Err(_) => ToolPolicyWriteReply::failed("the tool settings could not be written"),
            }
        }
        ToolPolicyWriteRequest::Reset { partition } => {
            let path = folder.join(partition.file_name());
            let mut aside = path.clone().into_os_string();
            aside.push(format!(".quarantined-{}", now.epoch_millis()));
            match std::fs::rename(&path, &aside) {
                Ok(()) => ToolPolicyWriteReply::written(aside.into_string().ok()),
                Err(error) if error.kind() == ErrorKind::NotFound => ToolPolicyWriteReply::written(None),
                Err(_) => ToolPolicyWriteReply::failed("the tool settings could not be put aside"),
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use codepuppy_permissions::tool_policy::ToolPolicyPartition;

    use super::*;

    const OLDER: EngineGeneration = EngineGeneration::new(1);
    const NEWER: EngineGeneration = EngineGeneration::new(2);

    fn of(workspace: &str) -> ToolPolicyWriteRequest {
        let partition = ToolPolicyPartition::new("somebody", workspace).unwrap();
        ToolPolicyWriteRequest::Save { partition, records: Vec::new() }
    }

    /// Red where only the arrival of a decision is looked at: one that waited while the next engine started would bring back
    /// a permission the user has taken back there.
    #[test]
    fn what_was_decided_in_an_engine_that_ended_is_not_written_over_what_the_next_was_told() {
        let (settings, written) = (ToolSettings::default(), Mutex::new(Vec::new()));
        let decides = |engine, what| {
            let write = || {
                lock(&written).push(what);
                ToolPolicyWriteReply::written(None)
            };
            settings.write(engine, &of("work"), write) == ToolPolicyWriteReply::written(None)
        };
        assert!(!decides(OLDER, "before it began"));
        settings.begins(EnginePurpose::Interactive, OLDER);
        assert!(decides(OLDER, "allowed"));
        settings.begins(EnginePurpose::Interactive, NEWER);
        assert!(decides(NEWER, "denied"));
        assert!(!decides(OLDER, "allowed once more, and late"));
        assert_eq!(settings.end(OLDER, Instant::now()), EndState::Ended);
        assert!(decides(NEWER, "asked"), "the end of the one before is not its own");
        assert_eq!(settings.end(NEWER, Instant::now()), EndState::Ended);
        assert!(!decides(NEWER, "nobody is there any more"));
        assert_eq!(*lock(&written), ["allowed", "denied", "asked"]);
    }

    /// Red where an engine counts as ended while its last decision is on its way to the disk: the next one would read the
    /// settings without it. Red also where the end of the host looks only at the engine that ends with it: the application
    /// would end in the middle of that of an earlier one, and say nothing.
    #[test]
    fn the_end_of_an_engine_waits_for_a_write_that_has_begun_and_names_one_that_takes_too_long() {
        let settings = ToolSettings::default();
        settings.begins(EnginePurpose::Interactive, OLDER);
        let (begins, has_begun) = mpsc::channel();
        let (goes_on, waits) = mpsc::channel();
        thread::scope(|scope| {
            let settings = &settings;
            scope.spawn(move || {
                settings.write(OLDER, &of("work"), || {
                    begins.send(()).unwrap();
                    waits.recv().unwrap();
                    ToolPolicyWriteReply::written(None)
                })
            });
            has_begun.recv().unwrap();
            let ends = scope.spawn(move || settings.end(OLDER, Instant::now() + Duration::from_secs(20)));
            // From the moment it is told to end nothing else of it is written, and by then it waits for the first.
            let writes = || settings.write(OLDER, &of("elsewhere"), || ToolPolicyWriteReply::written(None));
            while writes() == ToolPolicyWriteReply::written(None) {
                thread::yield_now();
            }
            assert_eq!(settings.end(OLDER, Instant::now()), EndState::StillThere, "there is no time left for it");
            settings.begins(EnginePurpose::Interactive, NEWER);
            assert_eq!(settings.end(NEWER, Instant::now()), EndState::Ended, "this one has none");
            assert_eq!(settings.have_ended(Instant::now()), EndState::StillThere);
            goes_on.send(()).unwrap();
            assert_eq!(ends.join().unwrap(), EndState::Ended);
            assert_eq!(settings.have_ended(Instant::now()), EndState::Ended);
        });
    }
}
