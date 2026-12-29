//! What the page asks the user: to agree to an install, to a skill of a connector, and the dialogs the user opens.

use codepuppy_ui::components::{Banner, Button, ConsentDialog, ConsentItem, InlineNotice, SettingGroup, SettingRow};
use codepuppy_ui::{IconName, Tone};

use super::*;

impl ConsentPrompt {
    /// About the newer version of `item`, called `name`, that a command of a marketplace finds: whose command, and which.
    /// Before it runs, nobody knows more of what it finds.
    pub fn of_command(say: &I18nCatalog, item: ItemRef, name: String, [place, command]: [&str; 2]) -> Self {
        let notes = [(Message::InstallSource, place), (Message::CustomizationUpdateRuns, command)];
        let notes = notes.map(|(says, of)| say.filled(says, of)).into();
        Self { item, name, description: String::new(), runs_code: false, fields: Vec::new(), notes }
    }
}

/// One line that names a package and says what it does.
fn named(name: &str, description: &str) -> String {
    let words = [name, description].map(str::trim).into_iter().filter(|words| !words.is_empty());
    words.collect::<Vec<_>>().join("\n")
}

fn runs_code() -> ConsentItem {
    ConsentItem::new(Message::CustomizationRunsCode).icon(IconName::SquareTerminal)
}

fn noted(notes: &[String]) -> impl Iterator<Item = ConsentItem> {
    notes.iter().map(|note| ConsentItem::new(note.clone()).icon(IconName::Info))
}

fn consent(props: &ViewProps, prompt: &ConsentPrompt) -> Node {
    let fields = import::matched(props, &prompt.fields);
    let items = prompt.runs_code.then(runs_code).into_iter().chain(fields).chain(noted(&prompt.notes)).collect();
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
    let code = prompt.runs_code.then(runs_code);
    let items = [package, scope].into_iter().chain(code).chain(noted(&prompt.notes)).collect();
    ConsentDialog::new(REQUEST_KEY, Message::CustomizationInstallConfirm, items)
        .description(named(&prompt.name, &prompt.description))
        .allow_label(Message::CustomizationInstallConfirm)
        .allow(REQUEST_CONFIRM)
        .deny_label(Message::CustomizationInstallDecline)
        .deny(REQUEST_DECLINE)
        .into()
}

/// The one dialog that is open. What somebody waits for an answer to comes first.
pub(crate) fn dialog(props: &ViewProps) -> Option<Node> {
    let asked =
        props.consent.as_ref().map(|prompt| consent(props, prompt)).or_else(|| props.requested.as_ref().map(requested));
    asked.or_else(|| match props.dialog? {
        PageDialog::Options => options::dialog(&props.package()?.1.about.name, &props.options),
        PageDialog::Import => Some(foreign::dialog(props)),
        PageDialog::OwnConnector => Some(own_connector::dialog(&props.own_connector)),
        PageDialog::Source => sources::dialog(props),
        PageDialog::Rewrite(at) => builtin::rewrite(props, at),
        PageDialog::DisableDefault => Some(builtin::ask_ban()),
        PageDialog::Defaults => Some(builtin::ask_defaults()),
    })
}

/// The question whether the extensions of the project that is open may be loaded, or that it cannot be read.
pub(crate) fn project_trust(trust: &ProjectTrust) -> Node {
    if *trust == ProjectTrust::Unread {
        return InlineNotice::new("customization/project-unread", Tone::Warning, Message::WorkspaceFilesFailed).into();
    }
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
