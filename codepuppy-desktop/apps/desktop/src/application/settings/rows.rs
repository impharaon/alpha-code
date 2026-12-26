//! What the rows of the settings page say of the changes made in a window: a change shows at once, the row says
//! whether it is on its way, stored, or not and why, and has it made again.

use codepuppy_settings::DocumentState;
use codepuppy_ui::components::SaveStatus;
use feature_settings::RowSave;

use super::*;

/// How long a row says that its change is stored (`SAVED_HINT_MS` of `settings-store.ts`).
const SAID_FOR_NANOS: u64 = 1_600_000_000;

/// The last change of one row.
#[derive(Clone, Debug)]
struct RowEdit {
    seq: u64,
    action: SettingsAction,
    state: RowState,
}

#[derive(Clone, Debug)]
enum RowState {
    Saving,
    Saved(MonotonicInstant),
    Refused(HostError),
}

/// The last change of each row, by the key of its control.
#[derive(Clone, Debug, Default)]
pub(super) struct RowEdits(BTreeMap<&'static str, RowEdit>);

impl RowEdits {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The change `seq` of `row` is on its way. What the row said before is over.
    pub(super) fn begin(&mut self, row: &'static str, seq: u64, action: SettingsAction) {
        self.0.insert(row, RowEdit { seq, action, state: RowState::Saving });
    }

    /// The change `seq` of `row` ended at `now`. One the row was changed again after says nothing any more.
    pub(super) fn settle(&mut self, row: &str, seq: u64, refused: Option<HostError>, now: MonotonicInstant) {
        if let Some(edit) = self.0.get_mut(row).filter(|edit| edit.seq == seq) {
            edit.state = refused.map_or(RowState::Saved(now), RowState::Refused);
        }
    }

    /// Whether a row stopped saying that its change is stored.
    pub(super) fn expire(&mut self, now: MonotonicInstant) -> bool {
        let before = self.0.len();
        self.0.retain(|_, edit| match edit.state {
            RowState::Saved(at) => now.nanos().saturating_sub(at.nanos()) < SAID_FOR_NANOS,
            RowState::Saving | RowState::Refused(_) => true,
        });
        self.0.len() != before
    }

    /// The change of `row` that was not stored.
    pub(super) fn refused(&self, row: &str) -> Option<SettingsAction> {
        let edit = self.0.get(row).filter(|edit| matches!(edit.state, RowState::Refused(_)))?;
        Some(edit.action.clone())
    }

    /// What is chosen and not stored, in the order it was chosen in.
    pub(super) fn unstored(&self) -> Vec<SettingsAction> {
        let mut edits: Vec<&RowEdit> =
            self.0.values().filter(|edit| !matches!(edit.state, RowState::Saved(_))).collect();
        edits.sort_unstable_by_key(|edit| edit.seq);
        edits.into_iter().map(|edit| edit.action.clone()).collect()
    }

    /// What each row says while the settings are in the state `now`.
    pub(super) fn saves(&self, now: DocumentState) -> BTreeMap<&'static str, RowSave> {
        let said = |edit: &RowEdit| match &edit.state {
            RowState::Saving => RowSave { status: SaveStatus::Saving, error: None },
            RowState::Saved(_) => RowSave { status: SaveStatus::Saved, error: None },
            RowState::Refused(reason) => {
                RowSave { status: SaveStatus::Error, error: Some(settings_binding::last_error(reason, now)) }
            }
        };
        self.0.iter().map(|(row, edit)| (*row, said(edit))).collect()
    }
}
