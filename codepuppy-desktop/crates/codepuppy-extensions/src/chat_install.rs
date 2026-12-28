//! The installs the assistant asks for in a chat (writer `mcp-governance`): what the user agreed to on the card this
//! application showed for one, and what became of each, for the tool that waits for its end and for the card that
//! stays in the chat.
//!
//! That card is the one question about such an install (BR-10 of `plugin-helper-and-hub`). Allowing it agrees to
//! exactly what it named: this package as the catalog offered it then, for this project or for all of them, asked for
//! by this chat and this account, and once. Nothing else that asks for an install counts as an agreement of the user.

use std::collections::VecDeque;

use codepuppy_contracts::entities::{AccountEpoch, ApprovalRequestId, InstallScope, PackageId, SessionId};
use codepuppy_contracts::session::InstallStage;

use crate::assistant::InstallPlan;
use crate::governance::InstallSubject;

/// How many installs are remembered. The oldest is forgotten first.
const REMEMBERED: usize = 256;

fn keep<T>(all: &mut VecDeque<T>, one: T) {
    all.push_back(one);
    if all.len() > REMEMBERED {
        all.pop_front();
    }
}

/// What the card of an install says of it, and what allowing it agrees to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallCard {
    pub subject: InstallSubject,
    /// The project of `subject` by the name the packages have for it, or all of them.
    pub scope: InstallScope,
    pub plan: InstallPlan,
}

impl InstallCard {
    /// What the user of `account` agrees to who allows this for the tool of the chat `session`.
    pub fn allowed(&self, session: SessionId, account: AccountEpoch) -> AllowedInstall {
        AllowedInstall { session, account, subject: self.subject.clone(), scope: self.scope.clone() }
    }
}

/// An install the user allowed on its card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowedInstall {
    session: SessionId,
    account: AccountEpoch,
    subject: InstallSubject,
    scope: InstallScope,
}

/// What the user allowed on cards and no tool has asked for yet, each with the card.
#[derive(Debug, Default)]
pub struct AllowedInstalls(VecDeque<(ApprovalRequestId, AllowedInstall)>);

impl AllowedInstalls {
    /// The user allowed it on `card`, which agrees to no other.
    pub fn allow(&mut self, card: ApprovalRequestId, allowed: AllowedInstall) {
        self.take_back(&card);
        keep(&mut self.0, (card, allowed));
    }

    /// What the user allowed on `card` did not reach the engine.
    pub fn take_back(&mut self, card: &ApprovalRequestId) {
        self.0.retain(|(of, _)| of != card);
    }

    /// The user did not allow `install`. That is their last word on this package in the chat: what they allowed of it
    /// before, and no tool has asked for since, does not hold any more either.
    pub fn decline(&mut self, install: &AllowedInstall) {
        let of = |one: &AllowedInstall| (one.session.clone(), one.account, one.subject.id.clone());
        self.0.retain(|(_, allowed)| of(allowed) != of(install));
    }

    /// Where `subject` goes, if the user of `account` agreed to exactly that for the chat `session`. It counts for one
    /// install.
    pub fn take(
        &mut self,
        session: &SessionId,
        account: AccountEpoch,
        subject: &InstallSubject,
    ) -> Option<InstallScope> {
        let is_it = |one: &AllowedInstall| (&one.session, one.account, &one.subject) == (session, account, subject);
        let at = self.0.iter().position(|(_, allowed)| is_it(allowed))?;
        self.0.remove(at).map(|(_, allowed)| allowed.scope)
    }
}

/// Why an install the assistant asked for came to nothing, in the words of its tool (`InstallOutcomeV1` of
/// `packages/ext/host/shared/plugin-install.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatInstallFailure {
    /// The catalog does not offer it any more.
    UnknownId,
    SourceUnreachable,
    /// It is not what the user was shown.
    SourceChanged,
    TransactionFailed,
    /// The user has to agree to it on the page of the extensions.
    ConsentRequired,
    /// The assistant told of a connector what none has. Its tool finds that out itself.
    InvalidConnector,
}

impl ChatInstallFailure {
    const ALL: [Self; 6] = [
        Self::UnknownId,
        Self::SourceUnreachable,
        Self::SourceChanged,
        Self::TransactionFailed,
        Self::ConsentRequired,
        Self::InvalidConnector,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::UnknownId => "unknown-id",
            Self::SourceUnreachable => "source-unreachable",
            Self::SourceChanged => "source-changed",
            Self::TransactionFailed => "transaction-failed",
            Self::ConsentRequired => "consent-required",
            Self::InvalidConnector => "invalid-connector",
        }
    }

    /// The one a tool calls `code`; `None` for one that cannot happen here.
    pub fn of_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|failure| failure.code() == code)
    }
}

/// How an install a chat asked for goes, as this run of the application knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Became {
    OnItsWay,
    /// The page of the extensions asks the user about it.
    AsksOnPage,
    /// The user did not allow it there.
    Declined,
    /// It is on record, or was before anybody asked.
    Installed,
    Failed(ChatInstallFailure),
}

/// An install a chat of this run asked for, for its card there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InChat {
    pub became: Became,
    /// What it is of, where the catalog had it.
    pub package: Option<PackageId>,
}

impl Became {
    /// Why nothing of it is installed; `None` while it goes on and once it is. The chat does not wait until the user
    /// comes to the page.
    pub const fn failure(self) -> Option<ChatInstallFailure> {
        match self {
            Self::OnItsWay | Self::Installed => None,
            Self::AsksOnPage | Self::Declined => Some(ChatInstallFailure::ConsentRequired),
            Self::Failed(failure) => Some(failure),
        }
    }
}

/// What the card of a call that looks for an extension or installs one says of that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardSays {
    Searches,
    /// The user is asked over the composer.
    AwaitsUser,
    AwaitsPage,
    Declined,
    Installs,
    Failed(Option<ChatInstallFailure>),
    /// It is over. How the extension is now is said beside that, and changes nothing about it: that it is not there
    /// any more does not mean that it was not installed.
    Over {
        is_sure: bool,
    },
}

impl CardSays {
    /// Of a call that says it came to `stage`, of whose install this application knows `became`. What it knows counts
    /// for more than what the call says: a user who ends an answer after the install was taken on ends the call with
    /// an error, and the extension is installed all the same.
    pub fn of(stage: &InstallStage, became: Option<Became>) -> Self {
        match (stage, became) {
            (InstallStage::Searches, _) => Self::Searches,
            (InstallStage::Asks, _) => Self::AwaitsUser,
            (InstallStage::Declined, _) | (_, Some(Became::Declined)) => Self::Declined,
            (InstallStage::Committed, _) | (_, Some(Became::Installed)) => Self::Over { is_sure: true },
            (_, Some(Became::AsksOnPage)) => Self::AwaitsPage,
            (_, Some(Became::Failed(failure))) => Self::Failed(Some(failure)),
            (_, Some(Became::OnItsWay)) | (InstallStage::Submitted, None) => Self::Installs,
            (InstallStage::Failed(code), None) => Self::Failed(code.as_deref().and_then(ChatInstallFailure::of_code)),
            (InstallStage::Unsaid, None) => Self::Over { is_sure: false },
        }
    }
}

/// An install a tool asked for.
#[derive(Clone, Debug)]
struct Asked<W> {
    /// The name the tool gave it.
    request: String,
    account: AccountEpoch,
    install: W,
}

/// The installs asked for in chats while the application runs, each with what `W` knows of it.
#[derive(Debug)]
pub struct ChatInstalls<W>(VecDeque<Asked<W>>);

impl<W> Default for ChatInstalls<W> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<W> ChatInstalls<W> {
    /// `account` asked for `install` and calls it `request`.
    pub fn remember(&mut self, request: String, account: AccountEpoch, install: W) {
        keep(&mut self.0, Asked { request, account, install });
    }

    /// The install that `account` asked for as `request`. Of those of another it is told nothing.
    pub fn of(&self, request: &str, account: AccountEpoch) -> Option<&W> {
        let asked = self.0.iter().find(|asked| asked.request == request && asked.account == account);
        asked.map(|asked| &asked.install)
    }

    /// All those of the accounts that `is_here` names, by the name the tool gave each.
    pub fn asked(&self, is_here: impl Fn(AccountEpoch) -> bool) -> impl Iterator<Item = (&str, &W)> {
        let here = self.0.iter().filter(move |asked| is_here(asked.account));
        here.map(|asked| (asked.request.as_str(), &asked.install))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{CanonicalDirectory, ProjectId};
    use codepuppy_contracts::primitives::Sha256Digest;

    use super::*;
    use crate::assistant::PackageKind;

    fn subject(id: &str, definition: &str, project: Option<&str>) -> InstallSubject {
        InstallSubject {
            id: PackageId::new(id).unwrap(),
            digest: Sha256Digest::hash_bytes(definition.as_bytes()),
            project: project.map(|project| CanonicalDirectory::new(project).unwrap()),
        }
    }

    /// A card of `subject`, which goes to the project `shop` where it is for one.
    fn card(subject: InstallSubject) -> InstallCard {
        let shop = || InstallScope::Project { project_id: ProjectId::new("shop").unwrap() };
        let scope = subject.project.as_ref().map_or(InstallScope::Global, |_| shop());
        let plan = InstallPlan {
            name: String::from("Git"),
            kind: PackageKind::Connector,
            publisher: None,
            connectors: 1,
            skills: 0,
            agents: 0,
            commands: 0,
            tools: 0,
            needs_sign_in: false,
            needs_key: false,
            reaches: Vec::new(),
        };
        InstallCard { subject, scope, plan }
    }

    #[test]
    fn a_card_agrees_to_what_it_named_and_to_nothing_else_and_once() {
        let (session, account) = (|id| SessionId::new(id).unwrap(), AccountEpoch::new);
        let on = |id: &str| ApprovalRequestId::new(id).unwrap();
        let git = || subject("mcp:git", "as offered", None);
        let named = || card(git()).allowed(session("ses_1"), account(1));
        let mut installs = AllowedInstalls::default();
        let take = |installs: &mut AllowedInstalls| installs.take(&session("ses_1"), account(1), &git());
        assert_eq!(take(&mut installs), None, "nobody allowed it");
        installs.allow(on("per_1"), named());
        for (chat, epoch, other) in [
            ("ses_2", 1, git()),
            ("ses_1", 2, git()),
            ("ses_1", 1, subject("mcp:time", "as offered", None)),
            ("ses_1", 1, subject("mcp:git", "changed since", None)),
            ("ses_1", 1, subject("mcp:git", "as offered", Some("/work/shop"))),
        ] {
            assert_eq!(installs.take(&session(chat), account(epoch), &other), None, "{chat} {epoch} {other:?}");
        }
        assert_eq!(take(&mut installs), Some(InstallScope::Global));
        assert_eq!(take(&mut installs), None, "one card, one install");
        installs.allow(on("per_2"), named());
        installs.allow(on("per_3"), named());
        assert!(take(&mut installs).is_some() && take(&mut installs).is_some(), "two cards, two installs");
        installs.allow(on("per_4"), named());
        installs.allow(on("per_4"), named());
        assert!(take(&mut installs).is_some() && take(&mut installs).is_none(), "pressed again, one card still");
        installs.allow(on("per_5"), named());
        installs.take_back(&on("per_5"));
        assert_eq!(take(&mut installs), None, "the engine never heard of it");
        let there = subject("mcp:git", "as offered", Some("/work/shop"));
        let of_project = card(there.clone());
        installs.allow(on("per_6"), of_project.allowed(session("ses_1"), account(1)));
        assert_eq!(installs.take(&session("ses_1"), account(1), &there), Some(of_project.scope.clone()));

        installs.allow(on("per_7"), named());
        let other = card(subject("mcp:time", "as offered", None)).allowed(session("ses_1"), account(1));
        for declined in [other, card(git()).allowed(session("ses_2"), account(1))] {
            installs.decline(&declined);
        }
        installs.decline(&card(git()).allowed(session("ses_1"), account(2)));
        assert!(take(&mut installs).is_some(), "a no to something else");
        installs.allow(on("per_8"), named());
        installs.decline(&of_project.allowed(session("ses_1"), account(1)));
        assert_eq!(take(&mut installs), None, "the last word on this package was no");
    }

    /// As in the released client (`cards/hub-install-card.tsx`), which says of a page that asks that nothing could be
    /// installed.
    #[test]
    fn a_card_says_what_is_known_of_the_very_install_before_what_its_call_says() {
        use ChatInstallFailure::{ConsentRequired, SourceChanged, UnknownId};
        let failed = |code: &str| InstallStage::Failed(Some(code.to_owned()));
        let all = [None, Some(Became::OnItsWay), Some(Became::Installed), Some(Became::Failed(SourceChanged))];
        for became in all {
            assert_eq!(CardSays::of(&InstallStage::Searches, became), CardSays::Searches);
            assert_eq!(CardSays::of(&InstallStage::Asks, became), CardSays::AwaitsUser, "the card over the composer");
            assert_eq!(CardSays::of(&InstallStage::Declined, became), CardSays::Declined);
            assert_eq!(CardSays::of(&InstallStage::Committed, became), CardSays::Over { is_sure: true });
        }
        for (stage, became, says) in [
            (InstallStage::Submitted, None, CardSays::Installs),
            (InstallStage::Submitted, Some(Became::Installed), CardSays::Over { is_sure: true }),
            // The user ended the answer after it was taken on.
            (InstallStage::Failed(None), Some(Became::OnItsWay), CardSays::Installs),
            (InstallStage::Failed(None), Some(Became::Installed), CardSays::Over { is_sure: true }),
            (InstallStage::Failed(None), None, CardSays::Failed(None)),
            (failed("unknown-id"), None, CardSays::Failed(Some(UnknownId))),
            (failed("no-such-code"), None, CardSays::Failed(None)),
            (InstallStage::Submitted, Some(Became::Failed(SourceChanged)), CardSays::Failed(Some(SourceChanged))),
            // What the page asks is still open, and is answered there.
            (failed("consent-required"), Some(Became::AsksOnPage), CardSays::AwaitsPage),
            (failed("consent-required"), Some(Became::Declined), CardSays::Declined),
            (failed("consent-required"), Some(Became::Installed), CardSays::Over { is_sure: true }),
            (failed("consent-required"), None, CardSays::Failed(Some(ConsentRequired))),
            (InstallStage::Unsaid, None, CardSays::Over { is_sure: false }),
        ] {
            assert_eq!(CardSays::of(&stage, became), says, "{stage:?} {became:?}");
        }
        for failure in ChatInstallFailure::ALL {
            assert_eq!(ChatInstallFailure::of_code(failure.code()), Some(failure));
            assert_eq!(Became::Failed(failure).failure(), Some(failure));
        }
        assert_eq!([Became::AsksOnPage, Became::Declined].map(Became::failure), [Some(ConsentRequired); 2]);
        assert_eq!([Became::OnItsWay, Became::Installed].map(Became::failure), [None; 2]);
    }

    #[test]
    fn an_install_is_told_of_by_its_name_to_the_account_that_asked() {
        let mut installs = ChatInstalls::default();
        let account = AccountEpoch::new;
        for number in 0..=REMEMBERED {
            installs.remember(format!("req{number}"), account(1), number);
        }
        assert_eq!(installs.of("req0", account(1)), None, "the oldest is forgotten");
        assert_eq!(installs.of("req1", account(1)), Some(&1));
        assert_eq!(installs.of("req1", account(2)), None);
        installs.remember(String::from("other"), account(2), 7);
        let of = |epoch| installs.asked(move |asked| asked == account(epoch)).collect::<Vec<_>>();
        assert_eq!((of(2), of(1).len()), (vec![("other", &7)], REMEMBERED - 1));
    }
}
