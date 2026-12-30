//! Coordinator of structured edits to the user capability document (writer `capability-edits`,
//! design §4.7). The document is JSONC written by the user; an edit changes only the top-level
//! capability members it names and leaves every other byte, comments included, untouched.
//!
//! Every edit holds one queue for its whole read–compare–write–verify cycle and is guarded by a
//! revision over the exact stored bytes, so an edit made against a document the user has since
//! changed by hand is refused instead of overwriting it.
//!
//! The user may also edit the document as the text it is ([`CapabilityEditService::replace`]): what
//! they typed is stored byte for byte, under the same queue and plugin seal. What was stored since
//! they read it is brought together with it, and never written over unseen.
//!
//! The engine loads every entry of `plugin` and `plugins` into its own process, so no edit adds
//! one (ADR-040#host-code); taking entries away is always allowed.
#![allow(
    clippy::result_large_err,
    reason = "a refusal carries the authoritative view so the caller can re-render without another read"
)]

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, RevisionToken, Sha256Digest};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use serde_json::{Map, Value};

use crate::jsonc::{EditError, JsoncError, parse_object, remove_member, set_member};
use crate::sha256::revision_of;

mod draft;
mod merge;
mod written;

pub use draft::{CapabilityDraft, TextStanding};
pub use merge::ClashingPlace;
use merge::Merged;
pub use written::{
    KnownEntries, Moved, NoEffect, Written, WrittenAddress, WrittenAgent, WrittenChange, WrittenConnector,
    WrittenEffect, WrittenKind, WrittenMode, WrittenRef, WrittenRule, connector_addresses,
};

/// The top-level capability members an edit may touch, spelled as OpenCode 2 reads them. The
/// retired singular `agent` is never written: the engine projection reports it as a legacy
/// spelling of `agents`, so an edit to it would be saved and then not take effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CapabilityKey {
    Mcp,
    Instructions,
    /// The v1 spelling, which the engine still loads.
    Plugin,
    /// The OpenCode 2 spelling. The engine loads the entries of both.
    Plugins,
    Agents,
    Permission,
}

impl CapabilityKey {
    pub const ALL: [CapabilityKey; 6] =
        [Self::Mcp, Self::Instructions, Self::Plugin, Self::Plugins, Self::Agents, Self::Permission];

    /// The member name in the document.
    pub const fn member(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Instructions => "instructions",
            Self::Plugin => "plugin",
            Self::Plugins => "plugins",
            Self::Agents => "agents",
            Self::Permission => "permission",
        }
    }

    /// Shape every value of this member must have.
    fn accepts(self, value: &Value) -> bool {
        let named_objects = |value: &Value| value.as_object().is_some_and(|map| map.values().all(Value::is_object));
        let strings = |value: &Value| {
            value
                .as_array()
                .is_some_and(|items| items.iter().all(|item| item.as_str().is_some_and(|text| !text.is_empty())))
        };
        match self {
            Self::Mcp => mcp_members(value),
            Self::Agents => named_objects(value),
            Self::Instructions => strings(value),
            // Every entry must already be stored (`added_plugin`), so whatever form it has is the user's.
            Self::Plugin | Self::Plugins => value.is_array(),
            Self::Permission => value.is_object() || value.is_string(),
        }
    }
}

/// Whether `value` holds only what OpenCode 2 reads under `mcp`: `servers` by name, and `timeout`
/// as one limit or one per phase, in milliseconds. A server directly under `mcp` is the retired
/// v1 spelling: the engine projection strips it, so it would be saved and then not take effect.
fn mcp_members(value: &Value) -> bool {
    let limit = |value: &Value| value.as_u64().is_some_and(|millis| millis > 0);
    value.as_object().is_some_and(|members| {
        members.iter().all(|(member, value)| match member.as_str() {
            "servers" => value
                .as_object()
                .is_some_and(|servers| servers.iter().all(|(name, server)| !name.is_empty() && server.is_object())),
            "timeout" => limit(value) || value.as_object().is_some_and(|phases| phases.values().all(limit)),
            _ => false,
        })
    })
}

/// The first plugin list of `next` holding an entry `stored` does not hold under the same key
/// (ADR-040#host-code). Entries are counted, so a further copy of a stored entry is an addition,
/// and so is an entry moved from one key to the other.
fn added_plugin(
    stored: &BTreeMap<CapabilityKey, Value>,
    next: &BTreeMap<CapabilityKey, Value>,
) -> Option<CapabilityKey> {
    [CapabilityKey::Plugin, CapabilityKey::Plugins].into_iter().find(|key| {
        let entries = |values: &BTreeMap<CapabilityKey, Value>| {
            values.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
        };
        let mut kept = entries(stored);
        entries(next).iter().any(|entry| match kept.iter().position(|candidate| candidate == entry) {
            Some(at) => {
                kept.swap_remove(at);
                false
            }
            None => true,
        })
    })
}

/// One structured change to a capability member.
#[derive(Clone, Debug, PartialEq)]
pub enum CapabilityEdit {
    Set { key: CapabilityKey, value: Value },
    Remove { key: CapabilityKey },
}

impl CapabilityEdit {
    const fn key(&self) -> CapabilityKey {
        match self {
            Self::Set { key, .. } | Self::Remove { key } => *key,
        }
    }
}

/// The capability members of the stored document and the revision of its exact bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityConfigView {
    pub revision: RevisionToken,
    /// `false` when no document is stored yet; an edit then creates it.
    pub exists: bool,
    pub values: BTreeMap<CapabilityKey, Value>,
}

/// A committed (or unnecessary) edit.
#[derive(Clone, Debug, PartialEq)]
pub struct CapabilityEditSuccess {
    pub view: CapabilityConfigView,
    pub changed: bool,
}

/// The stored document as the user wrote it, usable or not.
#[derive(Clone, PartialEq, Eq)]
pub struct CapabilityDocument {
    pub revision: RevisionToken,
    pub text: String,
    /// Whether it is one capability document. What the user broke by hand has no effect until it is mended.
    pub is_usable: bool,
    /// The connectors and agents it has; none while it is not usable.
    pub written: Written,
}

impl std::fmt::Debug for CapabilityDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A server entry may hold a credential the user typed: only the size is shown.
        f.debug_struct("CapabilityDocument")
            .field("revision", &self.revision)
            .field("bytes", &self.text.len())
            .field("is_usable", &self.is_usable)
            .finish_non_exhaustive()
    }
}

/// A text that was typed over an earlier document, and what was stored since: both changed the same places.
#[derive(Clone, PartialEq, Eq)]
pub struct CapabilityClash {
    /// The document as it is stored.
    pub stored: String,
    /// It with every change of what was typed: in the clashing places it says what was typed. Typed over
    /// [`Self::stored`], it is the answer to them.
    pub text: String,
    pub places: Vec<ClashingPlace>,
}

impl std::fmt::Debug for CapabilityClash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CapabilityClash").field("places", &self.places).finish_non_exhaustive()
    }
}

/// Why an edit or read was refused. None shows document contents when it is printed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CapabilityEditError {
    #[error("the value for `{}` does not have the required shape", key.member())]
    InvalidValue { key: CapabilityKey },
    #[error("the text to store is not one JSONC object naming each capability member once")]
    InvalidText,
    #[error("`{}` may only lose entries, never gain one", key.member())]
    PluginAdditionRefused { key: CapabilityKey },
    #[error("the capability document could not be read: {0}")]
    ReadFailed(StorageFailure),
    #[error("the capability document is not text")]
    NotText { revision: RevisionToken },
    #[error("the capability document is not valid JSONC")]
    Malformed { revision: RevisionToken },
    #[error("the capability document's root is not an object")]
    NotAnObject { revision: RevisionToken },
    #[error("the capability document names `{}` more than once", key.member())]
    AmbiguousKey { key: CapabilityKey, revision: RevisionToken },
    /// `current` is `None` when what is stored now has no members to show.
    #[error("the capability document changed since it was read")]
    RevisionConflict { current: Option<Box<CapabilityConfigView>> },
    #[error("the capability document changed in the same places since it was read")]
    Clash(Box<CapabilityClash>),
    /// `failure` is `None` when the disk said nothing and holds something else.
    #[error("the capability document could not be written")]
    WriteFailed { persisted: Option<RevisionToken>, failure: Option<MutationFailure<StorageFailure>> },
}

/// Storage the coordinator needs: a side-effect-free read and an atomic durable commit.
pub trait CapabilityConfigPorts: Send + Sync {
    fn read_config(&self) -> Result<RawReadOutcome, StorageFailure>;
    fn commit_config(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>>;
}

/// The stored document as text, with its revision.
struct Loaded {
    raw: RawReadOutcome,
    text: String,
    revision: RevisionToken,
}

fn load_raw(raw: RawReadOutcome) -> Result<Loaded, CapabilityEditError> {
    match &raw {
        // An absent document is edited as an empty object.
        RawReadOutcome::Missing => Ok(Loaded { text: String::from("{}\n"), revision: revision_of(b""), raw }),
        RawReadOutcome::Bytes(bytes) => {
            let revision = revision_of(bytes);
            let text = String::from_utf8(bytes.clone())
                .map_err(|_| CapabilityEditError::NotText { revision: revision.clone() })?;
            Ok(Loaded { raw, text, revision })
        }
    }
}

fn view_of(loaded: &Loaded) -> Result<CapabilityConfigView, CapabilityEditError> {
    let members = parse_object(&loaded.text).map_err(|error| match error {
        JsoncError::Malformed => CapabilityEditError::Malformed { revision: loaded.revision.clone() },
        JsoncError::NotAnObject => CapabilityEditError::NotAnObject { revision: loaded.revision.clone() },
    })?;
    Ok(CapabilityConfigView {
        revision: loaded.revision.clone(),
        exists: loaded.raw != RawReadOutcome::Missing,
        values: values_of(&members),
    })
}

fn values_of(members: &Map<String, Value>) -> BTreeMap<CapabilityKey, Value> {
    let value = |key: CapabilityKey| members.get(key.member()).map(|value| (key, value.clone()));
    CapabilityKey::ALL.into_iter().filter_map(value).collect()
}

/// The capability members of `text`, which is to be stored. Named twice, two readers of the file could each
/// take another one.
fn typed_values(text: &str) -> Result<BTreeMap<CapabilityKey, Value>, CapabilityEditError> {
    let members = parse_object(text).map_err(|_| CapabilityEditError::InvalidText)?;
    let is_twice = |key: CapabilityKey| matches!(remove_member(text, key.member()), Err(EditError::Duplicate(_)));
    if CapabilityKey::ALL.into_iter().any(is_twice) {
        return Err(CapabilityEditError::InvalidText);
    }
    Ok(values_of(&members))
}

fn shown(loaded: Loaded) -> CapabilityDocument {
    let members = parse_object(&loaded.text).ok();
    let (is_usable, written) = (members.is_some(), members.as_ref().map(Written::of).unwrap_or_default());
    CapabilityDocument { revision: loaded.revision, text: loaded.text, is_usable, written }
}

/// The connectors that are on in the document `raw`, as [`Written::connectors_on`] has them. `None` where that has no
/// effect.
pub fn connectors_on(raw: RawReadOutcome) -> Option<BTreeMap<String, Sha256Digest>> {
    let read = load_raw(raw).ok().map(shown).filter(|document| document.is_usable)?;
    Some(read.written.connectors_on())
}

/// Why an edit of the member `key` in the document of `revision` was refused.
fn refused(error: EditError, key: CapabilityKey, revision: &RevisionToken) -> CapabilityEditError {
    match error {
        EditError::Duplicate(_) => CapabilityEditError::AmbiguousKey { key, revision: revision.clone() },
        EditError::Document(_) => CapabilityEditError::Malformed { revision: revision.clone() },
    }
}

/// Serial coordinator of the user capability document.
pub struct CapabilityEditService<P> {
    ports: P,
    queue: Mutex<()>,
}

impl<P> std::fmt::Debug for CapabilityEditService<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CapabilityEditService").finish_non_exhaustive()
    }
}

impl<P: CapabilityConfigPorts> CapabilityEditService<P> {
    pub fn new(ports: P) -> Self {
        Self { ports, queue: Mutex::new(()) }
    }

    /// The storage the document is in.
    pub const fn ports(&self) -> &P {
        &self.ports
    }

    fn load(&self) -> Result<Loaded, CapabilityEditError> {
        self.ports.read_config().map_err(CapabilityEditError::ReadFailed).and_then(load_raw)
    }

    /// The current capability members. Never writes, renames or repairs.
    pub fn read(&self) -> Result<CapabilityConfigView, CapabilityEditError> {
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        view_of(&self.load()?)
    }

    /// Applies `edits` against `expected`, the revision the caller read. Values are checked
    /// before anything is read; a stale revision is refused with the current view. The plugin
    /// seal judges the document about to be written, so no combination of edits gets past it.
    pub fn apply(
        &self,
        expected: &RevisionToken,
        edits: &[CapabilityEdit],
    ) -> Result<CapabilityEditSuccess, CapabilityEditError> {
        for edit in edits {
            if let CapabilityEdit::Set { key, value } = edit
                && !key.accepts(value)
            {
                return Err(CapabilityEditError::InvalidValue { key: *key });
            }
        }
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let loaded = self.load()?;
        let current = view_of(&loaded)?;
        if loaded.revision != *expected {
            return Err(CapabilityEditError::RevisionConflict { current: Some(Box::new(current)) });
        }
        let mut text = loaded.text.clone();
        for edit in edits {
            let key = edit.key();
            let next = match edit {
                CapabilityEdit::Set { value, .. } => set_member(&text, key.member(), value),
                CapabilityEdit::Remove { .. } => remove_member(&text, key.member()),
            };
            text = next.map_err(|error| refused(error, key, &loaded.revision))?;
        }
        let next = view_of(&Loaded { raw: loaded.raw.clone(), text: text.clone(), revision: loaded.revision.clone() })?;
        if let Some(key) = added_plugin(&current.values, &next.values) {
            return Err(CapabilityEditError::PluginAdditionRefused { key });
        }
        if text == loaded.text || next.values == current.values {
            return Ok(CapabilityEditSuccess { view: current, changed: false });
        }
        Ok(CapabilityEditSuccess { view: view_of(&self.commit(text)?)?, changed: true })
    }

    /// Makes `change` to the entry `of` as it is stored by now. Only its own place is written: what the user typed
    /// elsewhere in the document meanwhile stands.
    pub fn change_written(&self, of: &WrittenRef, change: WrittenChange) -> Result<(), CapabilityEditError> {
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let loaded = self.load()?;
        view_of(&loaded)?;
        let next = written::changed(&loaded.text, of, change);
        let next = next.map_err(|error| refused(error, of.kind.key(), &loaded.revision))?;
        if next == loaded.text { Ok(()) } else { self.commit(next).map(|_| ()) }
    }

    /// Has the connector `name` work in `to` from now on, where the document says at all where it works. That was `from`
    /// ([`Written::works_in`]) as the user was asked for another folder: what somebody wrote there since stands.
    pub fn move_connector(&self, name: &str, from: Option<&str>, to: &str) -> Result<Moved, CapabilityEditError> {
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let loaded = self.load()?;
        view_of(&loaded)?;
        let moved = written::moved(&loaded.text, name, (from, to));
        let (moved, next) = moved.map_err(|error| refused(error, CapabilityKey::Mcp, &loaded.revision))?;
        next.map_or(Ok(moved), |next| self.commit(next).map(|_| moved))
    }

    /// Writes `text` and reads it back; anything but exactly those bytes on disk is a failure.
    fn commit(&self, text: String) -> Result<Loaded, CapabilityEditError> {
        let bytes = text.into_bytes();
        let refused = self.ports.commit_config(&bytes).err();
        let Ok(persisted) = self.load() else {
            // It was written, and nobody can look whether it is there.
            let unseen = || MutationFailure::Ambiguous {
                correlation_id: String::from("config"),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            };
            let failure = Some(refused.unwrap_or_else(unseen));
            return Err(CapabilityEditError::WriteFailed { persisted: None, failure });
        };
        if refused.is_some() || persisted.raw != RawReadOutcome::Bytes(bytes) {
            let persisted = Some(persisted.revision);
            return Err(CapabilityEditError::WriteFailed { persisted, failure: refused });
        }
        Ok(persisted)
    }

    /// The document as text. One the user broke by hand is returned as it is, so it can be mended;
    /// only bytes that are no text at all are refused. Never writes, renames or repairs.
    pub fn read_document(&self) -> Result<CapabilityDocument, CapabilityEditError> {
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        self.load().map(shown)
    }

    /// Stores `text`, which was typed over `base`: byte for byte while `base` is what is stored. Of what was
    /// stored since, everything stays that `text` did not change as well; where both changed the same place
    /// nothing is stored, and the answer says what is there. The text must be one JSONC object, and a
    /// capability member it changes must have the shape the engine reads; what was already stored in another
    /// shape may stay. No text gains a plugin entry: against a stored document that cannot be parsed, every
    /// entry counts as gained.
    pub fn replace(&self, base: &str, text: &str) -> Result<CapabilityDocument, CapabilityEditError> {
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let loaded = self.load()?;
        if text == loaded.text {
            return Ok(shown(loaded));
        }
        let mut next = typed_values(text)?;
        let mut text = text.to_owned();
        if base != loaded.text {
            let Merged { text: merged, places } = merge::merged(base, &text, &loaded.text);
            if !places.is_empty() {
                let clash = CapabilityClash { stored: loaded.text, text: merged, places };
                return Err(CapabilityEditError::Clash(Box::new(clash)));
            }
            (next, text) = (typed_values(&merged)?, merged);
        }
        let stored = view_of(&loaded).map(|view| view.values).unwrap_or_default();
        for (key, value) in &next {
            if stored.get(key) != Some(value) && !key.accepts(value) {
                return Err(CapabilityEditError::InvalidValue { key: *key });
            }
        }
        if let Some(key) = added_plugin(&stored, &next) {
            return Err(CapabilityEditError::PluginAdditionRefused { key });
        }
        self.commit(text).map(shown)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct Memory {
        file: Mutex<Option<Vec<u8>>>,
        commits: Mutex<usize>,
        fault: Mutex<Option<&'static str>>,
    }

    impl Memory {
        fn with(text: &str) -> Self {
            let memory = Self::default();
            *memory.file.lock().unwrap() = Some(text.as_bytes().to_vec());
            memory
        }

        fn text(&self) -> Option<String> {
            self.file.lock().unwrap().clone().map(|bytes| String::from_utf8(bytes).unwrap())
        }

        fn commits(&self) -> usize {
            *self.commits.lock().unwrap()
        }
    }

    impl CapabilityConfigPorts for Memory {
        fn read_config(&self) -> Result<RawReadOutcome, StorageFailure> {
            if *self.fault.lock().unwrap() == Some("read") {
                return Err(StorageFailure::PermissionDenied);
            }
            Ok(self.file.lock().unwrap().clone().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes))
        }

        fn commit_config(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            *self.commits.lock().unwrap() += 1;
            match *self.fault.lock().unwrap() {
                Some("definite") => Err(MutationFailure::definite(StorageFailure::StorageFull)),
                Some("ambiguous") => {
                    *self.file.lock().unwrap() = Some(bytes.to_vec());
                    Err(MutationFailure::Ambiguous {
                        correlation_id: String::from("config"),
                        cause: AmbiguousCause::DurabilityUnconfirmed,
                    })
                }
                _ => {
                    *self.file.lock().unwrap() = Some(bytes.to_vec());
                    Ok(())
                }
            }
        }
    }

    const USER_DOC: &str = "{\n  // my own settings\n  \"theme\": \"dark\",\n  \"mcp\": {\n    \"servers\": { \"docs\": { \"type\": \"remote\" } }, // pinned\n  },\n  \"share\": \"manual\",\n}\n";

    #[test]
    fn an_edit_changes_only_its_member_and_keeps_user_keys_and_comments() {
        let service = CapabilityEditService::new(Memory::with(USER_DOC));
        let view = service.read().unwrap();
        assert!(view.exists);
        assert_eq!(view.values[&CapabilityKey::Mcp]["servers"]["docs"]["type"], "remote");
        let edits = [
            CapabilityEdit::Set { key: CapabilityKey::Instructions, value: json!(["AGENTS.md"]) },
            CapabilityEdit::Set {
                key: CapabilityKey::Mcp,
                value: json!({ "servers": { "docs": { "type": "local" } } }),
            },
        ];
        let saved = service.apply(&view.revision, &edits).unwrap();
        assert!(saved.changed);
        let text = service.ports.text().unwrap();
        assert!(text.contains("// my own settings"), "{text}");
        assert!(text.contains("\"theme\": \"dark\""), "{text}");
        assert!(text.contains("\"share\": \"manual\""), "{text}");
        assert_eq!(saved.view.values[&CapabilityKey::Instructions], json!(["AGENTS.md"]));
        assert_eq!(saved.view.values[&CapabilityKey::Mcp]["servers"]["docs"]["type"], "local");
        assert_eq!(saved.view.revision, revision_of(text.as_bytes()));
        let members = parse_object(&text).unwrap();
        assert_eq!(members.keys().collect::<Vec<_>>(), ["instructions", "mcp", "share", "theme"]);
    }

    #[test]
    fn a_stale_revision_is_refused_with_the_current_view_and_nothing_is_written() {
        let service = CapabilityEditService::new(Memory::with(USER_DOC));
        let seen = service.read().unwrap();
        // The user edits the file by hand.
        let edited = USER_DOC.replace("\"manual\"", "\"auto\"");
        *service.ports.file.lock().unwrap() = Some(edited.clone().into_bytes());
        let edit = [CapabilityEdit::Remove { key: CapabilityKey::Mcp }];
        let CapabilityEditError::RevisionConflict { current: Some(current) } =
            service.apply(&seen.revision, &edit).unwrap_err()
        else {
            panic!("expected a revision conflict")
        };
        assert_eq!(current.revision, revision_of(edited.as_bytes()));
        assert_eq!(service.ports.text().as_deref(), Some(edited.as_str()));
        assert_eq!(service.ports.commits(), 0);
        assert!(service.apply(&current.revision, &edit).unwrap().changed);
        assert!(!service.read().unwrap().values.contains_key(&CapabilityKey::Mcp));
    }

    #[test]
    fn malformed_and_non_object_documents_are_refused_without_a_write() {
        for (text, object) in [("{ \"mcp\": ", true), ("[1, 2]", false), ("\"plain\"", false), ("\u{0}{", true)] {
            let service = CapabilityEditService::new(Memory::with(text));
            let error = service.read().unwrap_err();
            let revision = revision_of(text.as_bytes());
            let expected = if object {
                CapabilityEditError::Malformed { revision: revision.clone() }
            } else {
                CapabilityEditError::NotAnObject { revision: revision.clone() }
            };
            assert_eq!(error, expected, "{text:?}");
            let edit = [CapabilityEdit::Set { key: CapabilityKey::Agents, value: json!({}) }];
            assert_eq!(service.apply(&revision, &edit).unwrap_err(), expected);
            assert_eq!(service.ports.text().as_deref(), Some(text));
            assert_eq!(service.ports.commits(), 0);
            // The page shows it all the same, and says that it is broken.
            let shown = service.read_document().unwrap();
            assert_eq!((shown.text.as_str(), shown.is_usable), (text, false));
        }
        let not_utf8 = Memory::default();
        *not_utf8.file.lock().unwrap() = Some(vec![0xff, 0xfe]);
        let service = CapabilityEditService::new(not_utf8);
        assert!(matches!(service.read(), Err(CapabilityEditError::NotText { .. })));
        assert!(matches!(service.read_document(), Err(CapabilityEditError::NotText { .. })));
    }

    #[test]
    fn values_with_the_wrong_shape_are_refused_before_any_read() {
        let memory = Memory::with(USER_DOC);
        *memory.fault.lock().unwrap() = Some("read");
        let service = CapabilityEditService::new(memory);
        let revision = revision_of(USER_DOC.as_bytes());
        let cases = [
            (CapabilityKey::Mcp, json!(["docs"])),
            (CapabilityKey::Mcp, json!({ "docs": "remote" })),
            (CapabilityKey::Agents, json!(true)),
            (CapabilityKey::Instructions, json!(["", "AGENTS.md"])),
            (CapabilityKey::Plugin, json!("notify")),
            (CapabilityKey::Permission, json!(3)),
        ];
        for (key, value) in cases {
            let error = service.apply(&revision, &[CapabilityEdit::Set { key, value }]).unwrap_err();
            assert_eq!(error, CapabilityEditError::InvalidValue { key });
        }
        assert_eq!(service.read(), Err(CapabilityEditError::ReadFailed(StorageFailure::PermissionDenied)));
    }

    #[test]
    fn a_disk_plugin_entry_is_never_added_and_existing_ones_can_be_taken_away() {
        let stored = r#"{ "plugin": ["a@1", ["b@1", { "x": 1, "y": 2 }], "a@1"], "share": "manual" }"#;
        let set = |value: Value| CapabilityEdit::Set { key: CapabilityKey::Plugin, value };
        for (document, value) in [
            ("{}", json!(["notify@1.2.0"])),
            (USER_DOC, json!(["notify@1.2.0"])),
            (stored, json!(["a@1", "notify@1.2.0"])),
            // A third copy, a changed option and a dropped option are all entries nobody listed.
            (stored, json!(["a@1", "a@1", "a@1"])),
            (stored, json!([["b@1", { "x": 1, "y": 3 }]])),
            (stored, json!(["b@1"])),
            // What a list that is not an array already holds cannot be proven.
            (r#"{ "plugin": "notify@1.2.0" }"#, json!(["notify@1.2.0"])),
        ] {
            let service = CapabilityEditService::new(Memory::with(document));
            let revision = service.read().unwrap().revision;
            let Err(error) = service.apply(&revision, &[set(value.clone())]) else { panic!("{value} was added") };
            let refused = CapabilityEditError::PluginAdditionRefused { key: CapabilityKey::Plugin };
            assert_eq!(error, refused, "{value}");
            assert_eq!(service.ports.text().as_deref(), Some(document), "{value}");
            assert_eq!(service.ports.commits(), 0, "{value}");
        }
        let missing = CapabilityEditService::new(Memory::default());
        let revision = missing.read().unwrap().revision;
        assert!(missing.apply(&revision, &[set(json!(["notify@1.2.0"]))]).is_err());
        assert_eq!(missing.ports.text(), None, "a refused edit creates no document");

        for value in [
            json!([]),
            json!(["a@1"]),
            json!([["b@1", { "y": 2, "x": 1 }], "a@1"]),
            json!(["a@1", "a@1", ["b@1", { "x": 1, "y": 2 }]]),
        ] {
            let service = CapabilityEditService::new(Memory::with(stored));
            let revision = service.read().unwrap().revision;
            let saved = service.apply(&revision, &[set(value.clone())]).unwrap();
            assert_eq!((saved.changed, &saved.view.values[&CapabilityKey::Plugin]), (true, &value));
        }
        let service = CapabilityEditService::new(Memory::with(stored));
        let revision = service.read().unwrap().revision;
        let removed = service.apply(&revision, &[CapabilityEdit::Remove { key: CapabilityKey::Plugin }]).unwrap();
        assert!(removed.changed && !removed.view.values.contains_key(&CapabilityKey::Plugin));
    }

    #[test]
    fn each_plugin_spelling_is_sealed_against_its_own_stored_entries() {
        let stored = r#"{ "plugin": ["a@1"], "plugins": [{ "package": "b@1", "options": { "x": 1 } }, "c@1"] }"#;
        let object = json!({ "package": "b@1", "options": { "x": 1 } });
        let apply = |edits: &[CapabilityEdit]| {
            let service = CapabilityEditService::new(Memory::with(stored));
            let revision = service.read().unwrap().revision;
            (service.apply(&revision, edits), service.ports.commits())
        };
        let set = |key, value| CapabilityEdit::Set { key, value };
        // Moving an entry to the other spelling is an addition there, even when it leaves the first.
        for (key, edits) in [
            (CapabilityKey::Plugins, vec![set(CapabilityKey::Plugins, json!(["c@1", "a@1"]))]),
            (CapabilityKey::Plugin, vec![set(CapabilityKey::Plugin, json!(["a@1", "c@1"]))]),
            (
                CapabilityKey::Plugins,
                vec![
                    CapabilityEdit::Remove { key: CapabilityKey::Plugin },
                    set(CapabilityKey::Plugins, json!([object, "c@1", "a@1"])),
                ],
            ),
        ] {
            assert_eq!(apply(&edits), (Err(CapabilityEditError::PluginAdditionRefused { key }), 0), "{edits:?}");
        }
        let (kept, commits) = apply(&[
            set(CapabilityKey::Plugins, json!([object])),
            CapabilityEdit::Remove { key: CapabilityKey::Plugin },
            set(CapabilityKey::Permission, json!("ask")),
        ]);
        let values = kept.unwrap().view.values;
        assert_eq!((values.get(&CapabilityKey::Plugins), commits), (Some(&json!([object])), 1));
        assert!(!values.contains_key(&CapabilityKey::Plugin));
    }

    #[test]
    fn mcp_takes_only_the_members_opencode_2_reads() {
        let apply = |value: Value| {
            let service = CapabilityEditService::new(Memory::with("{}"));
            let revision = service.read().unwrap().revision;
            let outcome = service.apply(&revision, &[CapabilityEdit::Set { key: CapabilityKey::Mcp, value }]);
            (outcome, service.ports.commits())
        };
        for value in [
            json!({}),
            json!({ "servers": {} }),
            json!({ "timeout": 30_000 }),
            json!({ "servers": { "docs": { "type": "local", "command": ["docs-mcp"] } }, "timeout": 30_000 }),
            json!({ "timeout": { "startup": 5_000, "catalog": 5_000, "execution": 60_000 } }),
        ] {
            let (outcome, _) = apply(value.clone());
            let saved = outcome.unwrap_or_else(|error| panic!("{value}: {error}"));
            assert_eq!(saved.view.values[&CapabilityKey::Mcp], value);
        }
        for value in [
            // The flat spelling the engine projection strips: it would be saved and never take effect.
            json!({ "docs": { "type": "local" } }),
            json!({ "servers": { "docs": { "type": "local" } }, "search": { "type": "remote" } }),
            json!({ "servers": { "type": "local" } }),
            json!({ "servers": { "": { "type": "local" } } }),
            json!({ "servers": ["docs"] }),
            json!({ "timeout": 0 }),
            json!({ "timeout": -1 }),
            json!({ "timeout": 1.5 }),
            json!({ "timeout": "30s" }),
            json!({ "timeout": { "startup": 0 } }),
        ] {
            let (outcome, commits) = apply(value.clone());
            let refused = CapabilityEditError::InvalidValue { key: CapabilityKey::Mcp };
            assert_eq!((outcome, commits), (Err(refused), 0), "{value}");
        }
    }

    #[test]
    fn a_missing_document_is_created_by_the_first_edit() {
        let service = CapabilityEditService::new(Memory::default());
        let view = service.read().unwrap();
        assert!(!view.exists && view.values.is_empty());
        let edit = [CapabilityEdit::Set { key: CapabilityKey::Permission, value: json!("ask") }];
        let saved = service.apply(&view.revision, &edit).unwrap();
        assert!(saved.view.exists);
        assert_eq!(service.ports.text().as_deref(), Some("{\n  \"permission\": \"ask\"\n}\n"));
    }

    #[test]
    fn duplicate_members_make_their_edit_ambiguous() {
        let text = "{\"agents\": {}, \"agents\": {\"x\": {}}}";
        let service = CapabilityEditService::new(Memory::with(text));
        let revision = service.read().unwrap().revision;
        let edit = [CapabilityEdit::Set { key: CapabilityKey::Agents, value: json!({}) }];
        assert_eq!(
            service.apply(&revision, &edit).unwrap_err(),
            CapabilityEditError::AmbiguousKey { key: CapabilityKey::Agents, revision }
        );
        assert_eq!(service.ports.commits(), 0);
    }

    #[test]
    fn agents_are_edited_under_the_opencode_2_member_and_a_legacy_agent_is_left_alone() {
        let text = "{\n  \"agent\": { \"old\": {} }\n}\n";
        let service = CapabilityEditService::new(Memory::with(text));
        let view = service.read().unwrap();
        assert!(!view.values.contains_key(&CapabilityKey::Agents), "the retired spelling is not read as agents");
        let reviewer = json!({ "reviewer": { "mode": "subagent" } });
        let edit = [CapabilityEdit::Set { key: CapabilityKey::Agents, value: reviewer.clone() }];
        assert!(service.apply(&view.revision, &edit).unwrap().changed);
        let stored: Value = serde_json::from_str(&service.ports.text().unwrap()).unwrap();
        assert_eq!(stored["agents"], reviewer, "the edit lands where OpenCode 2 reads agents");
        assert_eq!(stored["agent"], json!({ "old": {} }), "the user's legacy member is not rewritten");
        assert_eq!(service.read().unwrap().values[&CapabilityKey::Agents], reviewer);
    }

    #[test]
    fn an_entry_is_changed_in_the_document_as_it_is_stored_by_then() {
        let service = CapabilityEditService::new(Memory::with(USER_DOC));
        let docs = WrittenRef { kind: WrittenKind::Connector, name: String::from("docs") };
        let is_on = || service.read_document().unwrap().written.is_on(&docs);
        assert_eq!(is_on(), Some(true));
        // Somebody typed elsewhere in it since the page showed it: that stands.
        let typed = USER_DOC.replace("\"manual\"", "\"auto\"");
        *service.ports.file.lock().unwrap() = Some(typed.clone().into_bytes());
        service.change_written(&docs, WrittenChange::Switch { is_on: false }).unwrap();
        assert_eq!(is_on(), Some(false));
        let stored = service.ports.text().unwrap();
        assert_eq!(stored, typed.replace("\"remote\" }", "\"remote\", \"disabled\": true }"));
        service.change_written(&docs, WrittenChange::Switch { is_on: false }).unwrap();
        assert_eq!(service.ports.commits(), 1, "it is off already");
        service.change_written(&docs, WrittenChange::Remove).unwrap();
        assert_eq!((is_on(), service.ports.text().unwrap().contains("// pinned")), (None, true));

        // What could not be stored is told, and a document nobody can read is left as it is.
        *service.ports.fault.lock().unwrap() = Some("definite");
        *service.ports.file.lock().unwrap() = Some(typed.clone().into_bytes());
        let failed = service.change_written(&docs, WrittenChange::Remove).unwrap_err();
        assert!(matches!(failed, CapabilityEditError::WriteFailed { .. }), "{failed:?}");
        let broken = "{ \"mcp\": { \"servers\": { \"docs\": {} }";
        let service = CapabilityEditService::new(Memory::with(broken));
        let refused = service.change_written(&docs, WrittenChange::Remove).unwrap_err();
        assert!(matches!(refused, CapabilityEditError::Malformed { .. }), "{refused:?}");
        assert_eq!((service.ports.text().as_deref(), service.ports.commits()), (Some(broken), 0));
    }

    #[test]
    fn a_connector_is_moved_in_the_document_as_it_is_stored_by_then() {
        let own = |place: &str| {
            format!("{{ \"mcp\": {{ \"servers\": {{ \"notes\": {{ \"command\": [\"notes\"]{place} }} }} }} }}")
        };
        let service = CapabilityEditService::new(Memory::with(&own(", \"cwd\": \"/gone\"")));
        assert_eq!(service.move_connector("notes", Some("/gone"), "/there").unwrap(), Moved::Now);
        assert_eq!(service.ports.text().unwrap(), own(", \"cwd\": \"/there\""));
        assert_eq!(service.move_connector("notes", Some("/there"), "/there").unwrap(), Moved::Before);
        assert_eq!(service.ports.commits(), 1, "it works there already");
        let anywhere = CapabilityEditService::new(Memory::with(&own("")));
        assert_eq!(anywhere.move_connector("notes", None, "/there").unwrap(), Moved::Anywhere);
        assert_eq!((anywhere.ports.text(), anywhere.ports.commits()), (Some(own("")), 0));
        *service.ports.fault.lock().unwrap() = Some("definite");
        let failed = service.move_connector("notes", Some("/there"), "/elsewhere").unwrap_err();
        assert!(matches!(failed, CapabilityEditError::WriteFailed { .. }), "{failed:?}");
    }

    /// The user is asked for a folder, mends the place in an editor and chooses in the dialog that is open still.
    #[test]
    fn a_place_somebody_wrote_since_the_dialog_opened_stands_as_they_wrote_it() {
        let own = |place: &str| {
            format!("{{ \"mcp\": {{ \"servers\": {{ \"notes\": {{ \"command\": [\"notes\"]{place} }} }} }} }}")
        };
        let gone = own(", \"cwd\": \"/gone\"");
        for (before, since) in [
            (gone.clone(), own(", \"cwd\": \"/mended\"")),
            (gone.clone(), own("")),
            (own(""), own(", \"cwd\": \"/mended\"")),
            // Somebody else chose the same.
            (gone, own(", \"cwd\": \"/there\"")),
        ] {
            let service = CapabilityEditService::new(Memory::with(&before));
            let from = service.read_document().unwrap().written.works_in("notes").map(str::to_owned);
            *service.ports.file.lock().unwrap() = Some(since.clone().into_bytes());
            let moved = service.move_connector("notes", from.as_deref(), "/there").unwrap();
            assert_eq!((service.ports.text(), service.ports.commits()), (Some(since), 0), "{before}");
            assert_eq!(moved, Moved::Elsewhere, "{before}");
        }
    }

    /// "None" and "nobody knows" are two answers, and what counted last is kept with either reason.
    #[test]
    fn what_the_user_has_is_known_from_the_last_document_that_had_an_effect() {
        let service = CapabilityEditService::new(Memory::with("{ \"agents\": "));
        let has = |text: &str| *service.ports.file.lock().unwrap() = Some(text.as_bytes().to_vec());
        let mut known = KnownEntries::default();
        let told = |known: &KnownEntries| {
            let names: Vec<String> = known.entries().connectors.iter().map(|own| own.name.clone()).collect();
            (names, known.is_known(), known.why_not().cloned())
        };
        assert_eq!(told(&known), (Vec::new(), false, None), "nobody looked yet");
        known.read(&service.read_document());
        assert_eq!(told(&known), (Vec::new(), false, Some(NoEffect::Broken)));
        has(USER_DOC);
        known.read(&service.read_document());
        assert_eq!(told(&known), (vec![String::from("docs")], true, None));
        for broken in ["[]", "{ \"mcp\": "] {
            has(broken);
            known.read(&service.read_document());
            assert_eq!(told(&known), (vec![String::from("docs")], true, Some(NoEffect::Broken)), "{broken}");
        }
        let unread = CapabilityEditError::ReadFailed(StorageFailure::PermissionDenied);
        known.read(&Err(unread.clone()));
        assert_eq!(told(&known), (vec![String::from("docs")], true, Some(NoEffect::Unread(unread))));
        has("{}");
        known.read(&service.read_document());
        assert_eq!(told(&known), (Vec::new(), true, None), "they took all of it out");
    }

    #[test]
    fn an_edit_that_changes_no_value_commits_nothing() {
        let service = CapabilityEditService::new(Memory::with(USER_DOC));
        let view = service.read().unwrap();
        let same = view.values[&CapabilityKey::Mcp].clone();
        let edits = [
            CapabilityEdit::Set { key: CapabilityKey::Mcp, value: same },
            CapabilityEdit::Remove { key: CapabilityKey::Instructions },
        ];
        assert!(!service.apply(&view.revision, &edits).unwrap().changed);
        assert_eq!(service.ports.text().as_deref(), Some(USER_DOC));
        assert_eq!(service.ports.commits(), 0);
    }

    #[test]
    fn a_replaced_document_is_stored_exactly_as_typed() {
        let service = CapabilityEditService::new(Memory::with(USER_DOC));
        let shown = service.read_document().unwrap();
        assert_eq!(shown.text, USER_DOC);
        let typed = USER_DOC.replace("// pinned", "// 固定版本").replace("\"manual\"", "\"auto\"");
        let saved = service.replace(&shown.text, &typed).unwrap();
        assert_eq!((saved.text.as_str(), service.ports.text().as_deref()), (typed.as_str(), Some(typed.as_str())));
        assert_eq!(saved.revision, revision_of(typed.as_bytes()));
        // Saving what is stored writes nothing.
        assert_eq!(service.replace(&saved.text, &typed).unwrap(), saved);
        assert_eq!(service.ports.commits(), 1);
        assert!(!format!("{saved:?}").contains("docs"), "a printed document shows none of its text");

        // The first save creates the document.
        let missing = CapabilityEditService::new(Memory::default());
        let empty = missing.read_document().unwrap();
        missing.replace(&empty.text, r#"{ "permission": "ask" }"#).unwrap();
        assert_eq!(missing.ports.text().as_deref(), Some(r#"{ "permission": "ask" }"#));
    }

    #[test]
    fn a_replacement_that_is_no_capability_document_leaves_the_stored_one() {
        let sealed = r#"{ "plugin": ["a@1"], "mcp": { "servers": {} } }"#;
        let gained = |key| CapabilityEditError::PluginAdditionRefused { key };
        for (typed, expected) in [
            (r#"{ "mcp": "#, CapabilityEditError::InvalidText),
            ("", CapabilityEditError::InvalidText),
            ("[]", CapabilityEditError::InvalidText),
            // Two readers of the file could each take another list.
            (r#"{ "plugin": [], "plugin": ["a@1"] }"#, CapabilityEditError::InvalidText),
            (r#"{ "plugin": [], "plug\u0069n": ["a@1"] }"#, CapabilityEditError::InvalidText),
            (r#"{ "mcp": { "docs": {} } }"#, CapabilityEditError::InvalidValue { key: CapabilityKey::Mcp }),
            (r#"{ "plugin": ["a@1", "b@1"] }"#, gained(CapabilityKey::Plugin)),
            (r#"{ "plugins": ["a@1"] }"#, gained(CapabilityKey::Plugins)),
        ] {
            let service = CapabilityEditService::new(Memory::with(sealed));
            let shown = service.read_document().unwrap();
            let refused = service.replace(&shown.text, typed).unwrap_err();
            assert_eq!(refused, expected, "{typed}");
            assert_eq!((service.ports.text().as_deref(), service.ports.commits()), (Some(sealed), 0), "{typed}");
        }
    }

    #[test]
    fn a_replacement_writes_over_nothing_unseen_and_keeps_a_shape_that_was_already_stored() {
        // The user's own retired spelling stays while they edit something else.
        let service = CapabilityEditService::new(Memory::with(r#"{ "mcp": { "docs": {} } }"#));
        let shown = service.read_document().unwrap();
        let typed = r#"{ "mcp": { "docs": {} }, "permission": "ask" }"#;
        let saved = service.replace(&shown.text, typed).unwrap();
        assert_eq!((saved.text.as_str(), service.ports.text().as_deref()), (typed, Some(typed)));

        // Broken since it was read, it is as much a change nobody here saw, and is not written over.
        *service.ports.file.lock().unwrap() = Some(b"{ broken".to_vec());
        let refused = service.replace(&saved.text, "{}").unwrap_err();
        let CapabilityEditError::Clash(clash) = &refused else { panic!("{refused:?}") };
        assert_eq!((clash.stored.as_str(), clash.text.as_str(), clash.places.len()), ("{ broken", "{}", 1));
        assert_eq!(service.ports.text().as_deref(), Some("{ broken"));
        assert!(!format!("{refused:?}").contains("broken"), "a printed refusal shows none of its text");
        // Whoever saw it answers it.
        service.replace(&clash.stored, &clash.text).unwrap();
        assert_eq!(service.ports.text().as_deref(), Some("{}"));
    }

    #[test]
    fn what_was_stored_since_the_document_was_read_stays() {
        let service = CapabilityEditService::new(Memory::with(USER_DOC));
        let base = service.read_document().unwrap().text;
        let theirs = USER_DOC.replace(" // pinned", " // pinned\n    \"timeout\": 5000,");
        service.replace(&base, &theirs).unwrap();
        let saved = service.replace(&base, &USER_DOC.replace("\"manual\"", "\"auto\"")).unwrap();
        assert_eq!(saved.text, theirs.replace("\"manual\"", "\"auto\""));
        assert_eq!(service.ports.text(), Some(saved.text));

        // A plugin the other one took out does not come back with it.
        let service = CapabilityEditService::new(Memory::with(r#"{ "plugin": ["a@1"], "share": "manual" }"#));
        let base = service.read_document().unwrap().text;
        service.replace(&base, r#"{ "plugin": [], "share": "manual" }"#).unwrap();
        let saved = service.replace(&base, r#"{ "plugin": ["a@1"], "share": "auto" }"#).unwrap();
        assert_eq!(saved.text, r#"{ "plugin": [], "share": "auto" }"#);
        let clash = service.replace(&base, r#"{ "share": "manual" }"#).unwrap_err();
        assert!(matches!(clash, CapabilityEditError::Clash(_)), "{clash:?}");
    }

    #[test]
    fn a_document_broken_by_hand_can_be_read_and_mended_but_gains_no_plugin() {
        let broken = r#"{ "plugin": ["a@1"], "#;
        let service = CapabilityEditService::new(Memory::with(broken));
        let shown = service.read_document().unwrap();
        assert_eq!(shown.text, broken);
        // What a broken document listed cannot be proven.
        let refused = service.replace(&shown.text, r#"{ "plugin": ["a@1"] }"#);
        assert_eq!(refused, Err(CapabilityEditError::PluginAdditionRefused { key: CapabilityKey::Plugin }));
        assert_eq!(service.ports.commits(), 0);
        let mended = service.replace(&shown.text, r#"{ "permission": "ask" }"#).unwrap();
        assert_eq!(service.read().unwrap().revision, mended.revision);
    }

    #[test]
    fn unconfirmed_durability_is_never_success() {
        for fault in ["definite", "ambiguous"] {
            let memory = Memory::with("{}");
            *memory.fault.lock().unwrap() = Some(fault);
            let service = CapabilityEditService::new(memory);
            let revision = service.read().unwrap().revision;
            let edit = [CapabilityEdit::Set { key: CapabilityKey::Instructions, value: json!(["a"]) }];
            let error = service.apply(&revision, &edit).unwrap_err();
            let CapabilityEditError::WriteFailed { persisted: Some(_), failure: Some(failure) } = error else {
                panic!("{fault}: {error:?}")
            };
            assert_eq!(failure.is_ambiguous(), fault == "ambiguous", "what the disk said is kept: {failure:?}");
        }
    }
}
