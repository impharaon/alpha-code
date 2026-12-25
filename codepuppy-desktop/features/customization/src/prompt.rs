//! What the page asks the user: to agree to an install, to a skill of a connector, and the dialogs the user opens.

use codepuppy_ui::components::{
    Banner, Button, ConsentDialog, ConsentItem, Dialog, InlineNotice, SettingGroup, SettingRow, TextField,
};
use codepuppy_ui::{IconName, Tone};

use super::*;

/// One line that names a package and says what it does.
fn named(name: &str, description: &str) -> String {
    let words = [name, description].map(str::trim).into_iter().filter(|words| !words.is_empty());
    words.collect::<Vec<_>>().join("\n")
}

fn runs_code() -> ConsentItem {
    ConsentItem::new(Message::CustomizationRunsCode).icon(IconName::SquareTerminal)
}

fn consent(prompt: &ConsentPrompt) -> Node {
    let notes = prompt.notes.iter().map(|note| ConsentItem::new(note.clone()).icon(IconName::Info));
    let items = prompt.runs_code.then(runs_code).into_iter().chain(notes).collect();
    ConsentDialog::new(CONSENT_KEY, Message::CustomizationInstallConfirm, items)
        .description(named(&prompt.name, &prompt.description))
        .allow_label(Message::CustomizationConsentAllow)
        .allow(CONSENT_ALLOW)
        .deny_label(Message::CommonCancel)
        .deny(CONSENT_DISMISS)
        .into()
}

fn requested(prompt: &InstallPrompt) -> Node {
    let scope = match &prompt.directory {
        Some(directory) => ConsentItem::new(directory.clone()).icon(IconName::Folder),
        None => ConsentItem::new(Message::CustomizationForAll).icon(IconName::Globe),
    };
    let package = ConsentItem::new(prompt.package.as_str().to_owned()).icon(IconName::Package);
    let items = [package, scope].into_iter().chain(prompt.runs_code.then(runs_code)).collect();
    ConsentDialog::new(REQUEST_KEY, Message::CustomizationInstallConfirm, items)
        .description(named(&prompt.name, &prompt.description))
        .allow_label(Message::CustomizationInstallConfirm)
        .allow(REQUEST_CONFIRM)
        .deny_label(Message::CustomizationInstallDecline)
        .deny(REQUEST_DECLINE)
        .into()
}

/// Where the user names a file of another tool to import: an MCP configuration, a skill or an agent.
fn import(path: &str) -> Node {
    let field = TextField::new(IMPORT_INPUT_KEY, Message::CustomizationImportPath, path).submit(IMPORT);
    let start = Button::primary(IMPORT_KEY, Message::CustomizationImport).enabled(!path.trim().is_empty());
    Dialog::new("customization/import", Message::CustomizationImport)
        .close(CLOSE_DIALOG)
        .children(nodes![field])
        .footer(nodes![
            Button::ghost("customization/import-cancel", Message::CommonCancel).press(CLOSE_DIALOG),
            start.press(IMPORT),
        ])
        .into()
}

/// The one dialog that is open. What somebody waits for an answer to comes first.
pub(crate) fn dialog(props: &ViewProps) -> Option<Node> {
    let asked = props.consent.as_ref().map(consent).or_else(|| props.requested.as_ref().map(requested));
    asked.or_else(|| match props.dialog? {
        PageDialog::Options => options::dialog(&props.package()?.1.about.name, &props.options),
        PageDialog::Import => Some(import(&props.import_path)),
        PageDialog::Rewrite(at) => builtin::rewrite(props, at),
        PageDialog::DisableDefault => Some(builtin::ask_ban()),
        PageDialog::Defaults => Some(builtin::ask_defaults()),
    })
}

/// The question whether the extensions of the project that is open may be loaded.
pub(crate) fn project_trust() -> Node {
    let allow = Button::new("customization/project-trust-allow", Message::CustomizationProjectTrustAllow).sm();
    let trust = Banner::new("customization/project-trust", Tone::Info, Message::CustomizationProjectTrust);
    trust.actions(nodes![allow.press(GRANT_PROJECT_TRUST)]).into()
}

/// What was changed last does not count yet, and when it will.
pub(crate) fn not_loaded() -> Node {
    InlineNotice::new("customization/not-loaded", Tone::Warning, Message::CustomizationNotLoaded).into()
}

/// The skills of connectors that wait for the user.
pub(crate) fn skills(skills: &[SkillPrompt]) -> Option<Node> {
    let row = |(at, prompt): (usize, &SkillPrompt)| {
        let key = format!("customization/skill{at}");
        let of = [&prompt.server_name, &prompt.description];
        let of: Vec<&str> = of.into_iter().filter(|text| !text.trim().is_empty()).map(String::as_str).collect();
        let later = Button::ghost(format!("{key}:later"), Message::ModelsCustomCancel).sm().press((SKILL_LATER, at));
        let allow = Button::new(format!("{key}:allow"), Message::ApprovalAllowAlways).sm().press((SKILL_ALLOW, at));
        let row = SettingRow::new(key, prompt.name.clone()).description(of.join(" · ")).icon(IconName::Zap);
        row.control(nodes![later, allow]).into()
    };
    let rows = skills.iter().enumerate().map(row).collect();
    let group = SettingGroup::new("customization/skill-consents", Message::CustomizationNeedsConsent);
    (!skills.is_empty()).then(|| group.children(rows).into())
}
