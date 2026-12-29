//! Extensions from outside the catalogue in the words of the released client: where one came from, what of it does not run
//! here, and why nothing came of a source.

use codepuppy_extensions::provenance::{NotRunningReason, Provenance, SourceKind};
use codepuppy_extensions::sources::desk::{Row, Shown};
use codepuppy_extensions::sources::{FetchFault, SourceRefusal};
use codepuppy_extensions::{conversion::ConversionNotice, provenance};
use codepuppy_ui::Message;
use codepuppy_ui::components::ToastLook;
use codepuppy_ui::i18n::I18nCatalog;
use feature_customization::{NotRunning, Origin, Said, SourceOffer, SourcesView};

use crate::application::CustomizationWindow;

pub(super) const fn source(kind: SourceKind) -> Message {
    match kind {
        SourceKind::Catalog => Message::NavCustomization,
        SourceKind::Own => Message::CustomizationSourceOwn,
        SourceKind::Folder => Message::CustomizationFromFolder,
        SourceKind::Git => Message::CustomizationSourceGit,
        SourceKind::ClaudeMarket => Message::CustomizationSourceClaude,
        SourceKind::CodexMarket => Message::CustomizationSourceCodex,
        SourceKind::Npm => Message::CustomizationSourceNpm,
        SourceKind::Registry => Message::CustomizationSourceRegistry,
    }
}

pub(super) fn origin(provenance: &Provenance) -> Origin {
    Origin { kind: source(provenance.kind), place: provenance.place.clone() }
}

/// What does not run, with its reason. An event that never happens here has one of its own.
pub(super) fn not_running(part: &provenance::NotRunning) -> NotRunning {
    let reason = match (part.reason, part.name.as_str()) {
        (NotRunningReason::Trigger, "PermissionDenied") => Message::CustomizationNoDeniedEvent,
        (NotRunningReason::Trigger, "CwdChanged") => Message::CustomizationNoFolderEvent,
        (NotRunningReason::Trigger, "TaskCreated") => Message::CustomizationNoTaskEvent,
        (NotRunningReason::Trigger, "TaskCompleted") => Message::CustomizationNoTaskDoneEvent,
        (NotRunningReason::Trigger, "TeammateIdle") => Message::CustomizationNoTeamEvent,
        (NotRunningReason::Trigger, _) => Message::CustomizationNotRunningTrigger,
        (NotRunningReason::Definition, _) => Message::CustomizationNotRunningDefinition,
        (NotRunningReason::Missing, _) => Message::CustomizationNotRunningMissing,
        (NotRunningReason::AppId, _) => Message::CustomizationNotRunningAppId,
        (NotRunningReason::ForeignCode, _) => Message::CustomizationNotRunningCode,
        (NotRunningReason::Protocol, _) => Message::CustomizationNotRunningProtocol,
        (NotRunningReason::Setting, _) => Message::CustomizationNotRunningSetting,
    };
    NotRunning { name: part.name.clone(), reason }
}

/// One line for something a conversion could not carry over: what does not run and why, or where it was and what it was
/// about.
pub(super) fn note(say: &I18nCatalog, notice: &ConversionNotice) -> String {
    if let Some(part) = notice.not_running.as_ref().map(not_running) {
        return format!("{} · {}", part.name, say.text(part.reason));
    }
    let about = if notice.message.trim().is_empty() { &notice.code } else { &notice.message };
    if notice.path.trim().is_empty() { about.clone() } else { format!("{}: {about}", notice.path) }
}

/// Why nothing came of a source. What only the source itself, or a program that was asked, can say of it stands in
/// `unread`.
fn refusal(why: &SourceRefusal, unread: Message) -> (Message, Option<String>) {
    let words = match why {
        SourceRefusal::Address => Message::CustomizationGitInvalid,
        SourceRefusal::Fetch(FetchFault::Network) => Message::CustomizationSourceNetwork,
        SourceRefusal::Fetch(FetchFault::TooLarge) => Message::CustomizationSourceTooLarge,
        SourceRefusal::Unreadable => Message::CustomizationSourceContent,
        SourceRefusal::Changed => Message::InstallCardChanged,
        SourceRefusal::Nothing => Message::CustomizationSourceNothing,
        SourceRefusal::Fetch(FetchFault::Http(_)) | SourceRefusal::Said(_) => return (unread, why.detail()),
    };
    (words, None)
}

/// The same for the page, where no dialog is open that says it.
pub(crate) fn notice(why: &SourceRefusal) -> Said {
    let (words, detail) = refusal(why, Message::CustomizationSourceUnread);
    let said = Said::new(ToastLook::Error, words);
    if let Some(detail) = detail { said.about(detail) } else { said }
}

/// That this computer has none of the programs in `missing`, which an extension is started by.
pub(crate) fn lacks(missing: &[String]) -> Said {
    Said::new(ToastLook::Info, Message::CustomizationProgramsMissing).about(missing.join("、"))
}

/// What `window` adds from outside the catalogue.
pub(super) fn view(say: &I18nCatalog, window: &CustomizationWindow) -> SourcesView {
    let refused = |why: Option<&SourceRefusal>, unread| {
        let (words, detail) = refusal(why?, unread);
        Some(detail.map_or_else(|| say.text(words).to_owned(), |detail| say.filled(words, &detail)))
    };
    let offer = |Row { offer, is_busy, refusal }: Row<'_>| SourceOffer {
        package: offer.id.clone(),
        name: offer.name.clone(),
        description: super::customization::first_line(&offer.description),
        from: source(offer.kind),
        refused: refused(refusal, Message::CustomizationSourceUnread),
        is_busy: is_busy || window.installs(&offer.id),
    };
    match window.sources().shown() {
        Shown::Nothing => SourcesView::Nothing,
        Shown::Address { typed, is_busy, refusal } => SourcesView::Address {
            typed: typed.to_owned(),
            refused: refused(refusal, Message::CustomizationGitUnread),
            is_busy,
        },
        Shown::Market(rows) => SourcesView::Market(rows.into_iter().map(offer).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What only the source can say of it stands behind the words, and never what an address signs in with.
    #[test]
    fn why_nothing_came_of_a_source_is_said_with_what_the_source_says_itself() {
        let unread = Message::CustomizationGitUnread;
        let git = "fatal: unable to access\n 'https://me:key@example.com/a.git'";
        for (why, words, detail) in [
            (SourceRefusal::Address, Message::CustomizationGitInvalid, None),
            (SourceRefusal::Fetch(FetchFault::Network), Message::CustomizationSourceNetwork, None),
            (SourceRefusal::Fetch(FetchFault::TooLarge), Message::CustomizationSourceTooLarge, None),
            (SourceRefusal::Unreadable, Message::CustomizationSourceContent, None),
            (SourceRefusal::Changed, Message::InstallCardChanged, None),
            (SourceRefusal::Nothing, Message::CustomizationSourceNothing, None),
            (SourceRefusal::Fetch(FetchFault::Http(404)), unread, Some("HTTP 404")),
            (SourceRefusal::Said(git.to_owned()), unread, Some("fatal: unable to access 'https://example.com/a.git'")),
        ] {
            assert_eq!(refusal(&why, unread), (words, detail.map(str::to_owned)), "{why}");
        }
    }
}
