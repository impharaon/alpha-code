//! The unified Claude Code and Codex import list inside the Customization Center's import dialog
//! (U-37, ADR-023#import). The page draws only what the extensions domain discovered and decided;
//! every checkbox toggle, rescan and import press becomes a [`FeatureAction`].

use codepuppy_ui::Tone;
use codepuppy_ui::components::{
    Align, Badge, BadgeLook, Button, Checkbox, Dialog, DialogSize, Divider, Ink, SaveStatus, SettingGroup, SettingRow,
    Skeleton, Status, StatusMark, Text, TextSize,
};

use super::*;

/// Listbox key for toggling selection of a discovered foreign entry by index.
pub const FOREIGN_TOGGLE: &str = "customization/foreign-toggle";
/// Button key for taking over all chosen entries from the discovered list in one press.
pub const FOREIGN_IMPORT_KEY: &str = "customization/foreign-import";
/// A press on the button of [`foreign_add_key`] is a choice of this list.
const FOREIGN_ADD: &str = "customization/foreign-add";
/// Button key for rescanning Claude Code and Codex locations.
pub const FOREIGN_RESCAN_KEY: &str = "customization/foreign-rescan";
const FOREIGN_IMPORT: &str = "customization.foreign.import";
const FOREIGN_RESCAN: &str = "customization.foreign.rescan";

/// Key of the rendered row of discovered foreign entry `index`.
pub fn foreign_row_key(index: usize) -> String {
    format!("customization/foreign-row/{index}")
}

/// Key of the checkbox of discovered foreign entry `index`.
pub fn foreign_check_key(index: usize) -> String {
    format!("customization/foreign-check/{index}")
}

/// Key of the button that asks for discovered foreign entry `index`, which runs code of its own.
pub fn foreign_add_key(index: usize) -> String {
    format!("customization/foreign-add/{index}")
}

/// Lifecycle phase of the foreign setup list inside the import dialog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForeignPhase {
    /// Not scanned yet (or manual path only).
    #[default]
    Idle,
    /// Reading Claude Code and Codex setup files off the UI thread.
    Loading,
    /// Scan completed; entries (if any) are ready to review and toggle.
    Ready,
    /// Chosen entries are being written into the ledger.
    Importing,
}

/// Domain-projected import status of one discovered row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForeignRowStatus {
    /// Not yet installed; may be imported.
    New,
    /// Previously imported from the same source, and the source has changed since.
    Changed,
    /// Previously imported and unchanged.
    Imported,
    /// It runs code of its own: its button leads to the question whether it may, as for a plugin from a folder.
    OwnCode {
        /// It was imported before, and there is another version of it now.
        is_changed: bool,
    },
    /// Cannot be taken over, with the localized reason from the one text table.
    Unimportable(ChoiceLabel),
}

impl ForeignRowStatus {
    pub const fn is_selectable(&self) -> bool {
        matches!(self, Self::New | Self::Changed)
    }
}

/// One row of the unified foreign import list. Carries only display metadata — never a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignRowView {
    /// Original name in the foreign configuration.
    pub name: String,
    /// Planned installed name shown to the user before pressing Import (differs on conflict).
    pub install_name: String,
    /// Source tool label (`Claude Code` / `Codex`).
    pub tool: Message,
    /// Scope label (`User` / `This project`).
    pub scope: Message,
    /// Entry kind label (`MCP server` / `Agent` / `Command` / `Skill` / `Plugin`).
    pub kind: Message,
    /// File path where this entry was found.
    pub source_file: String,
    pub status: ForeignRowStatus,
    pub selected: bool,
    /// True when the entry was switched off in its source tool.
    pub disabled_in_source: bool,
    /// Tools declared in `allowed-tools` that an imported agent or command uses without asking.
    pub allowed_tools: Vec<String>,
    /// Conflicts, unset `${NAME}` environment references, and unmapped field notices.
    pub notes: Vec<ChoiceLabel>,
    /// Failure message from the last import attempt on this row, if any.
    pub failure: Option<ChoiceLabel>,
    /// Live runtime status from `standing.rs` once installed ("已就绪" only when the engine offers it).
    pub live_status: Option<RuntimeStatus>,
}

impl ForeignRowView {
    /// What the row says of it. One the user agreed to since the list was read is there.
    fn standing(&self) -> &ForeignRowStatus {
        match &self.status {
            ForeignRowStatus::OwnCode { is_changed: false } if self.live_status.is_some() => {
                &ForeignRowStatus::Imported
            }
            status => status,
        }
    }
}

/// State of the discovered Claude Code / Codex import list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForeignImportView {
    pub phase: ForeignPhase,
    pub rows: Vec<ForeignRowView>,
}

impl ForeignImportView {
    pub fn selected_count(&self) -> usize {
        self.rows.iter().filter(|row| row.selected && row.status.is_selectable()).count()
    }
}

fn row_node(props: &ViewProps, index: usize, row: &ForeignRowView) -> Node {
    let say = props.catalog_of();
    let key = foreign_row_key(index);
    let check_key = foreign_check_key(index);
    let is_busy = props.foreign.phase == ForeignPhase::Importing;
    let status = row.standing();
    let checkbox = Checkbox::new(check_key, row.name.clone(), row.selected && status.is_selectable()).bare();
    let checkbox = match status {
        ForeignRowStatus::New | ForeignRowStatus::Changed => {
            Some(checkbox.enabled(!is_busy).press((FOREIGN_TOGGLE, index)))
        }
        ForeignRowStatus::Imported => Some(checkbox.blocked(Message::CustomizationForeignStatusImported)),
        ForeignRowStatus::Unimportable(reason) => Some(checkbox.blocked(reason.clone())),
        ForeignRowStatus::OwnCode { .. } => None,
    };
    let mut badges = vec![
        Badge::new(format!("{key}:tool"), row.tool).look(BadgeLook::Source).into(),
        Badge::new(format!("{key}:scope"), row.scope).look(BadgeLook::Source).into(),
        Badge::new(format!("{key}:kind"), row.kind).look(BadgeLook::Source).into(),
    ];
    if matches!(status, ForeignRowStatus::OwnCode { .. }) {
        badges.push(
            Badge::new(format!("{key}:code"), Message::CustomizationRunsCodeShort).look(BadgeLook::Source).into(),
        );
    }
    match status {
        ForeignRowStatus::New | ForeignRowStatus::OwnCode { is_changed: false } => {}
        ForeignRowStatus::Changed | ForeignRowStatus::OwnCode { is_changed: true } => {
            badges.push(
                StatusMark::new(format!("{key}:status"), Status::Warning)
                    .label(Message::CustomizationForeignStatusChanged)
                    .into(),
            );
        }
        ForeignRowStatus::Imported => {
            badges.push(
                StatusMark::new(format!("{key}:status"), Status::Success)
                    .label(Message::CustomizationForeignStatusImported)
                    .into(),
            );
        }
        ForeignRowStatus::Unimportable(_) => {
            badges.push(
                StatusMark::new(format!("{key}:status"), Status::Error)
                    .label(Message::CustomizationForeignStatusCannot)
                    .into(),
            );
        }
    }
    if let Some(live) = row.live_status {
        let (word, status) = live.word();
        badges.push(StatusMark::new(format!("{key}:live"), status).label(word).into());
    }
    let source = say.filled(Message::CustomizationForeignSource, &row.source_file);
    let mut below: Vec<Node> = Vec::new();
    if row.install_name != row.name {
        let renamed = say.filled(Message::CustomizationForeignWillInstallAs, &row.install_name);
        below.push(
            Text::new(format!("{key}:rename"), renamed).size(TextSize::Caption).ink(Ink::Tone(Tone::Warning)).into(),
        );
    }
    if row.disabled_in_source {
        below.push(
            Text::new(format!("{key}:disabled"), Message::CustomizationForeignStatusDisabledSource)
                .size(TextSize::Caption)
                .muted()
                .into(),
        );
    }
    if !row.allowed_tools.is_empty() {
        let allowed = say.filled(Message::CustomizationForeignAllowedTools, &row.allowed_tools.join(", "));
        below.push(
            Text::new(format!("{key}:allowed"), allowed).size(TextSize::Caption).ink(Ink::Tone(Tone::Warning)).into(),
        );
    }
    if let ForeignRowStatus::Unimportable(reason) = status {
        below.push(
            Text::new(format!("{key}:reason"), reason.clone())
                .size(TextSize::Caption)
                .ink(Ink::Tone(Tone::Danger))
                .into(),
        );
    }
    for (note_idx, note) in row.notes.iter().enumerate() {
        below.push(Text::new(format!("{key}:note{note_idx}"), note.clone()).size(TextSize::Caption).secondary().into());
    }
    let mut setting = SettingRow::new(key, row.name.clone()).description(source).badge(badges).below(below);
    setting = match checkbox {
        Some(checkbox) => setting.lead(nodes![checkbox]),
        None => {
            let add = say.filled(Message::CustomizationInstallNamed, &row.name);
            setting.control(nodes![card::add(foreign_add_key(index), add, false, (FOREIGN_ADD, index).into())])
        }
    };
    if let Some(failure) = &row.failure {
        setting = setting.status(SaveStatus::Error).error(failure.clone()).alert(true);
    }
    setting.into()
}

/// The import dialog: discovered Claude Code / Codex entries at the top, manual file path below.
pub(crate) fn dialog(props: &ViewProps) -> Node {
    let say = props.catalog_of();
    let foreign = &props.foreign;
    let is_importing = foreign.phase == ForeignPhase::Importing;
    let is_ready = foreign.phase == ForeignPhase::Ready;
    let has_rows = !foreign.rows.is_empty();
    let show_rows = matches!(foreign.phase, ForeignPhase::Ready | ForeignPhase::Importing) && has_rows;
    let selected = foreign.selected_count();
    let has_path = !props.import_path.trim().is_empty();
    let field = import::by_path(props);

    let mut body: Vec<Node> = Vec::new();
    match foreign.phase {
        ForeignPhase::Idle => {
            body.push(field.into());
        }
        ForeignPhase::Loading => {
            body.push(Skeleton::new("customization/foreign-loading").lines(3).into());
            body.push(Divider::new("customization/foreign-divider").label(Message::CustomizationForeignManual).into());
            body.push(field.into());
        }
        ForeignPhase::Ready | ForeignPhase::Importing if !has_rows => {
            body.push(
                Text::new("customization/foreign-empty", Message::CustomizationForeignEmpty)
                    .size(TextSize::Small)
                    .muted()
                    .into(),
            );
            body.push(Divider::new("customization/foreign-divider").label(Message::CustomizationForeignManual).into());
            body.push(field.into());
        }
        ForeignPhase::Ready | ForeignPhase::Importing => {
            let rows: Vec<Node> = foreign.rows.iter().enumerate().map(|(idx, row)| row_node(props, idx, row)).collect();
            body.push(
                SettingGroup::new("customization/foreign-list", Message::CustomizationForeignTitle)
                    .children(rows)
                    .into(),
            );
            body.push(Divider::new("customization/foreign-divider").label(Message::CustomizationForeignManual).into());
            let manual_button = Button::new(IMPORT_KEY, Message::CustomizationImport)
                .sm()
                .enabled(has_path && !is_importing)
                .press(IMPORT);
            let manual_row = Stack::row("customization/foreign-manual").gap(8).align(Align::End).children(nodes![
                Stack::column("customization/foreign-manual-field").grow().child(field),
                manual_button,
            ]);
            body.push(manual_row.into());
        }
    }

    let cancel =
        Button::ghost("customization/import-cancel", Message::CommonCancel).enabled(!is_importing).press(CLOSE_DIALOG);
    let mut dialog =
        Dialog::new("customization/import", Message::CustomizationImport).close(CLOSE_DIALOG).children(body);

    if show_rows {
        let action_label = say.filled(Message::CustomizationForeignAction, &selected.to_string());
        let start = Button::primary(FOREIGN_IMPORT_KEY, action_label)
            .enabled(is_ready && selected > 0)
            .busy(is_importing)
            .press(FOREIGN_IMPORT);
        let rescan = Button::ghost(FOREIGN_RESCAN_KEY, Message::CustomizationForeignRescan)
            .sm()
            .enabled(is_ready)
            .press(FOREIGN_RESCAN);
        dialog = dialog.size(DialogSize::Large).footer_start(nodes![rescan]).footer(nodes![cancel, start]);
    } else {
        let start =
            Button::primary(IMPORT_KEY, Message::CustomizationImport).enabled(has_path && !is_importing).press(IMPORT);
        if is_ready {
            let rescan =
                Button::ghost(FOREIGN_RESCAN_KEY, Message::CustomizationForeignRescan).sm().press(FOREIGN_RESCAN);
            dialog = dialog.footer_start(nodes![rescan]);
        }
        dialog = dialog.footer(nodes![cancel, start]);
    }
    dialog.into()
}

/// Handles checkbox toggles, rescan, and batch import actions inside [`PageDialog::Import`].
pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    if props.dialog != Some(PageDialog::Import) {
        return None;
    }
    let is_ready = props.foreign.phase == ForeignPhase::Ready;
    match intent {
        UiIntent::Choose { listbox: FOREIGN_TOGGLE, index } => {
            if !is_ready {
                return None;
            }
            let row = props.foreign.rows.get(index)?;
            row.status.is_selectable().then_some(FeatureAction::ToggleForeign(index))
        }
        UiIntent::Choose { listbox: FOREIGN_ADD, index } => {
            let row = props.foreign.rows.get(index).filter(|_| is_ready)?;
            matches!(row.standing(), ForeignRowStatus::OwnCode { .. }).then_some(FeatureAction::AddForeign(index))
        }
        UiIntent::Command(FOREIGN_IMPORT) => {
            (is_ready && props.foreign.selected_count() > 0).then_some(FeatureAction::ImportForeign)
        }
        UiIntent::Command(FOREIGN_RESCAN) => is_ready.then_some(FeatureAction::RefreshForeign),
        _ => None,
    }
}
