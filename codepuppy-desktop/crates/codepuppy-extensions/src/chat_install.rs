//! The installs the assistant asks for in a chat (writer `mcp-governance`): what the user agreed to on the card this
//! application showed for one, and what became of each, for the tool that waits for its end and for the card that
//! stays in the chat.
//!
//! That card is the one question about such an install (BR-10 of `plugin-helper-and-hub`). Allowing it agrees to
//! exactly what it named: this package as the catalog offered it then, for this project or for all of them, asked for
//! by this chat and this account, and once. Nothing else that asks for an install counts as an agreement of the user.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalRequestId, CanonicalDirectory, InstallScope, PackageId, ProjectId, SessionId,
};
use codepuppy_contracts::session::{InstallCall, InstallStage};

use crate::assistant::InstallPlan;
use crate::catalog::ReadingState;
use crate::governance::InstallSubject;
use crate::install_desk::{AwaitedInstall, InstallEnd};
use crate::own_plugin::DraftRefusal;

mod asked;

pub use asked::{AskedInstall, ChatPackage, NoInstall, NoPackage, RestsOn, Shown};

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
    /// What is remembered for it while it waits.
    rests_on: RestsOn,
}

impl InstallCard {
    /// That of an install of what is `shown`, for `project`, by its name and its folder, or for all of them.
    pub fn of(shown: Shown, project: Option<(ProjectId, CanonicalDirectory)>) -> Self {
        let (scope, folder) = match project {
            None => (InstallScope::Global, None),
            Some((project_id, folder)) => (InstallScope::Project { project_id }, Some(folder)),
        };
        Self { subject: shown.subject(folder.as_ref()), scope, plan: shown.plan, rests_on: shown.rests_on }
    }

    /// What the user of `account` agrees to who allows this for the tool of the chat `session`.
    pub fn allowed(&self, session: SessionId, account: AccountEpoch) -> AllowedInstall {
        let (subject, scope, rests_on) = (self.subject.clone(), self.scope.clone(), self.rests_on.clone());
        AllowedInstall { session, account, subject, scope, rests_on }
    }
}

/// An install the user allowed on its card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowedInstall {
    session: SessionId,
    account: AccountEpoch,
    subject: InstallSubject,
    scope: InstallScope,
    /// What is remembered for it until its tool asks for it.
    rests_on: RestsOn,
}

/// What a tool asks to install is not what its card showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotAsShown;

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

    fn at(&self, session: &str, account: AccountEpoch, subject: &InstallSubject) -> Option<usize> {
        let of = |one: &AllowedInstall| one.session.as_str() == session && one.account == account;
        self.0.iter().position(|(_, allowed)| of(allowed) && allowed.subject == *subject)
    }

    /// Whether the user of `account` agreed to exactly `subject` for the chat called `session`, and no tool has asked for
    /// it since.
    pub fn holds(&self, session: &str, account: AccountEpoch, subject: &InstallSubject) -> bool {
        self.at(session, account, subject).is_some()
    }

    /// Where `subject` goes, if the user of `account` agreed to exactly that for the chat called `session`. It counts for
    /// one install.
    pub fn take(&mut self, session: &str, account: AccountEpoch, subject: &InstallSubject) -> Option<InstallScope> {
        let at = self.at(session, account, subject)?;
        self.0.remove(at).map(|(_, allowed)| allowed.scope)
    }

    /// Where `subject` goes that a tool of the chat called `session` asks to install, as [`Self::take`] says it. That
    /// uses the card up, whatever comes of it: also where the card was about something else, as `shown` says.
    pub fn agreed(
        &mut self,
        session: &str,
        account: AccountEpoch,
        subject: &InstallSubject,
        shown: Option<&str>,
    ) -> Result<Option<InstallScope>, NotAsShown> {
        let scope = self.take(session, account, subject);
        subject.was_shown(shown).then_some(scope).ok_or(NotAsShown)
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
    /// It made a plugin before every place was asked for one.
    NotSearched,
    /// What it made cannot be read as a plugin.
    InvalidDraft,
    /// Nothing in what it made runs here.
    NothingRunnable,
}

impl ChatInstallFailure {
    const ALL: [Self; 9] = [
        Self::UnknownId,
        Self::SourceUnreachable,
        Self::SourceChanged,
        Self::TransactionFailed,
        Self::ConsentRequired,
        Self::InvalidConnector,
        Self::NotSearched,
        Self::InvalidDraft,
        Self::NothingRunnable,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::UnknownId => "unknown-id",
            Self::SourceUnreachable => "source-unreachable",
            Self::SourceChanged => "source-changed",
            Self::TransactionFailed => "transaction-failed",
            Self::ConsentRequired => "consent-required",
            Self::InvalidConnector => "invalid-connector",
            Self::NotSearched => "not-searched",
            Self::InvalidDraft => "invalid-draft",
            Self::NothingRunnable => "nothing-runnable",
        }
    }

    /// The one a tool calls `code`; `None` for one that cannot happen here.
    pub fn of_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|failure| failure.code() == code)
    }
}

/// What an install failed at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallFault {
    /// The catalog has no such package.
    NotOffered,
    /// The catalog took it back.
    TakenBack,
    /// It is not what the user was shown.
    NotAsShown,
    /// What came from its address is not the published file.
    NotThePublishedFile,
    /// Its address could not be asked, or had another answer.
    OutOfReach,
    /// Anything else kept it from being put on record.
    NotCommitted,
}

/// What whoever carries installs out says of one that failed, in the words of the log.
pub trait InstallFailure: fmt::Display {
    fn fault(&self) -> InstallFault;
}

impl From<DraftRefusal> for ChatInstallFailure {
    fn from(refusal: DraftRefusal) -> Self {
        match refusal {
            DraftRefusal::NotSearched => Self::NotSearched,
            DraftRefusal::Invalid | DraftRefusal::NotOneConnector => Self::InvalidDraft,
            DraftRefusal::Nothing => Self::NothingRunnable,
        }
    }
}

impl From<InstallFault> for ChatInstallFailure {
    fn from(fault: InstallFault) -> Self {
        match fault {
            InstallFault::NotOffered | InstallFault::TakenBack => Self::UnknownId,
            InstallFault::NotAsShown | InstallFault::NotThePublishedFile => Self::SourceChanged,
            InstallFault::OutOfReach => Self::SourceUnreachable,
            InstallFault::NotCommitted => Self::TransactionFailed,
        }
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

/// The extension of an install as it is now. `P` is what is known of one that is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstalledNow<P> {
    /// What is installed is being read.
    Reads,
    /// That could not be read, or nobody knows the project it is for.
    Unread,
    /// Nobody said which it is.
    Unnamed,
    Gone,
    There(P),
}

impl<P> InstalledNow<P> {
    /// The one the card of `call` is about in a chat of `project`, where `asked` is what this run knows of the install.
    /// `ledger` is how far what is installed was read, and `find` looks there for one in a scope.
    pub fn of(
        call: &InstallCall,
        asked: Option<&InChat>,
        project: Option<&ProjectId>,
        ledger: ReadingState,
        find: impl FnOnce(&PackageId, &InstallScope) -> Option<P>,
    ) -> Self {
        let Some((scope, package)) = card_is_of(call, asked, project) else { return Self::Unread };
        match (ledger, package) {
            (ReadingState::Loading, _) => Self::Reads,
            (ReadingState::Failed, _) => Self::Unread,
            (ReadingState::Known, None) => Self::Unnamed,
            (ReadingState::Known, Some(id)) => find(id, &scope).map_or(Self::Gone, Self::There),
        }
    }
}

/// The extension the card of `call` is about in a chat of `project`: where it belongs, and which one it is where this run
/// knows that (`asked`) or the call says it. One in another scope is another one. `None` for one of a project nobody knows.
fn card_is_of<'a>(
    call: &'a InstallCall,
    asked: Option<&'a InChat>,
    project: Option<&ProjectId>,
) -> Option<(InstallScope, Option<&'a PackageId>)> {
    let scope = match project {
        _ if !call.is_for_project => InstallScope::Global,
        Some(project) => InstallScope::Project { project_id: project.clone() },
        None => return None,
    };
    Some((scope, asked.and_then(|asked| asked.package.as_ref()).or(call.package.as_ref())))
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

/// How an install goes on that a chat asked for. `E` says why one failed.
#[derive(Debug)]
pub enum Goes<E> {
    /// It came to nothing before anything of it was fetched, for this reason in the words of the log.
    Nowhere(ChatInstallFailure, String),
    /// What it is of has to be read first, at the source outside the catalogue that has it. `has_agreed` says that the
    /// user allowed the install by what is known of it without that.
    ToRead {
        has_agreed: bool,
    },
    /// That is read now.
    Reads,
    /// It was installed before anybody asked.
    WasThere(InstallSubject),
    OnItsWay(InstallSubject, AwaitedInstall<E>),
    /// The page asks the user about it.
    Asks(InstallSubject, AwaitedInstall<E>),
}

/// What the tool that asked for an install is told of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told<'a> {
    OnItsWay,
    /// It is on record. `was_there` says that it was before anybody asked.
    Installed {
        subject: &'a InstallSubject,
        was_there: bool,
    },
    /// Nothing was installed, for this reason in the words of the log.
    Failed(ChatInstallFailure, String),
}

impl<E: InstallFailure + Clone> Goes<E> {
    pub fn failed(error: &E) -> Self {
        Self::Nowhere(error.fault().into(), error.to_string())
    }

    /// What became of it, and why nothing did in the words of the log.
    fn became(&self) -> (Became, Option<String>) {
        let (end, asks) = match self {
            Self::Nowhere(failure, detail) => return (Became::Failed(*failure), Some(detail.clone())),
            Self::ToRead { .. } | Self::Reads => return (Became::OnItsWay, None),
            Self::WasThere(_) => return (Became::Installed, None),
            Self::OnItsWay(_, install) => (install.end(), false),
            Self::Asks(_, install) => (install.end(), true),
        };
        match end {
            Some(InstallEnd::Installed) => (Became::Installed, None),
            Some(InstallEnd::Failed(error)) => (Became::Failed(error.fault().into()), Some(error.to_string())),
            None if asks => (Became::AsksOnPage, None),
            None => (Became::OnItsWay, None),
            Some(InstallEnd::Dropped) if asks => (Became::Declined, None),
            Some(InstallEnd::Dropped) => (Became::Failed(ChatInstallFailure::TransactionFailed), None),
        }
    }

    const fn subject(&self) -> Option<&InstallSubject> {
        match self {
            Self::Nowhere(..) | Self::ToRead { .. } | Self::Reads => None,
            Self::WasThere(subject) | Self::OnItsWay(subject, _) | Self::Asks(subject, _) => Some(subject),
        }
    }

    pub fn told(&self) -> Told<'_> {
        let (became, detail) = self.became();
        match (became.failure(), self.subject()) {
            (Some(failure), _) => Told::Failed(failure, detail.unwrap_or_else(|| "nothing was installed".to_owned())),
            (None, Some(subject)) if became == Became::Installed => {
                Told::Installed { subject, was_there: matches!(self, Self::WasThere(_)) }
            }
            (None, _) => Told::OnItsWay,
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
    /// `account` asked for `install` and calls it `request`. What it called so before is this by now.
    pub fn remember(&mut self, request: String, account: AccountEpoch, install: W) {
        match self.0.iter_mut().find(|asked| asked.request == request && asked.account == account) {
            Some(asked) => asked.install = install,
            None => keep(&mut self.0, Asked { request, account, install }),
        }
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

/// An install a chat asked for, as its tool asked for it (`Q`), with what the package is called and how it goes.
#[derive(Debug)]
pub struct ChatInstall<Q, E> {
    pub asked: Q,
    pub name: String,
    pub goes: Goes<E>,
}

/// An install the tool of `account` `asked` for whose source is to be read before it goes on ([`Goes::ToRead`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadInstall<Q> {
    pub asked: Q,
    pub account: AccountEpoch,
    pub has_agreed: bool,
}

impl<Q: Clone, E> ChatInstalls<ChatInstall<Q, E>> {
    /// Those of the accounts that `is_here` names whose source is still to be read. Whoever takes one reads it.
    pub fn take_unread(&mut self, is_here: impl Fn(AccountEpoch) -> bool) -> Vec<UnreadInstall<Q>> {
        let here = self.0.iter_mut().filter(|asked| is_here(asked.account));
        let unread = here.filter_map(|Asked { account, install, .. }| {
            let Goes::ToRead { has_agreed } = install.goes else { return None };
            install.goes = Goes::Reads;
            Some(UnreadInstall { asked: install.asked.clone(), account: *account, has_agreed })
        });
        unread.collect()
    }
}

impl<Q: PartialEq, E: InstallFailure + Clone> ChatInstalls<ChatInstall<Q, E>> {
    /// Whether that is the very install `account` asked for as `request` before, which goes on as it does: one name is
    /// for one install. `None` where it asked for none by that name.
    pub fn is_known(&self, request: &str, account: AccountEpoch, asked: &Q) -> Option<bool> {
        self.of(request, account).map(|known| known.asked == *asked)
    }

    /// How those go that the accounts asked for that `is_here` names, by the name the tool gave each.
    pub fn in_chats(&self, is_here: impl Fn(AccountEpoch) -> bool) -> BTreeMap<String, InChat> {
        let in_chat = |goes: &Goes<E>| InChat {
            became: goes.became().0,
            package: goes.subject().map(|subject| subject.id.clone()),
        };
        self.asked(is_here).map(|(request, install)| (request.to_owned(), in_chat(&install.goes))).collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::Sha256Digest;

    use super::*;
    use crate::assistant::PackageKind;
    use crate::install_desk::InstallAnswer;

    fn subject(id: &str, definition: &str, project: Option<&str>) -> InstallSubject {
        InstallSubject {
            id: PackageId::new(id).unwrap(),
            digest: Sha256Digest::hash_bytes(definition.as_bytes()),
            project: project.map(|project| CanonicalDirectory::new(project).unwrap()),
        }
    }

    fn plan() -> InstallPlan {
        InstallPlan { name: String::from("Git"), kind: PackageKind::Connector, connectors: 1, ..InstallPlan::default() }
    }

    /// A card of `subject`, which goes to the project `shop` where it is for one.
    fn card(subject: InstallSubject) -> InstallCard {
        let shop = || InstallScope::Project { project_id: ProjectId::new("shop").unwrap() };
        let scope = subject.project.as_ref().map_or(InstallScope::Global, |_| shop());
        InstallCard { subject, scope, plan: plan(), rests_on: RestsOn::default() }
    }

    #[test]
    fn a_card_is_about_what_was_shown_and_goes_where_it_says() {
        let InstallSubject { id, digest, .. } = subject("mcp:git", "as offered", None);
        let (shop, folder) = (ProjectId::new("shop").unwrap(), CanonicalDirectory::new("/work/shop").unwrap());
        for (project, scope) in
            [(None, InstallScope::Global), (Some((shop.clone(), folder)), InstallScope::Project { project_id: shop })]
        {
            let subject =
                InstallSubject { id: id.clone(), digest, project: project.as_ref().map(|(_, folder)| folder.clone()) };
            let shown = Shown { id: id.clone(), digest, plan: plan(), rests_on: RestsOn::default() };
            let InstallCard { rests_on, .. } = card(subject.clone());
            assert_eq!(InstallCard::of(shown, project), InstallCard { subject, scope, plan: plan(), rests_on });
        }
    }

    #[test]
    fn a_card_agrees_to_what_it_named_and_to_nothing_else_and_once() {
        let (session, account) = (|id| SessionId::new(id).unwrap(), AccountEpoch::new);
        let on = |id: &str| ApprovalRequestId::new(id).unwrap();
        let git = || subject("mcp:git", "as offered", None);
        let named = || card(git()).allowed(session("ses_1"), account(1));
        let mut installs = AllowedInstalls::default();
        let take = |installs: &mut AllowedInstalls| {
            let holds = installs.holds("ses_1", account(1), &git());
            let taken = installs.take("ses_1", account(1), &git());
            assert_eq!(taken.is_some(), holds, "to ask for it uses nothing up");
            taken
        };
        assert_eq!(take(&mut installs), None, "nobody allowed it");
        installs.allow(on("per_1"), named());
        for (chat, epoch, other) in [
            ("ses_2", 1, git()),
            ("ses_1", 2, git()),
            ("ses_1", 1, subject("mcp:time", "as offered", None)),
            ("ses_1", 1, subject("mcp:git", "changed since", None)),
            ("ses_1", 1, subject("mcp:git", "as offered", Some("/work/shop"))),
        ] {
            assert_eq!(installs.take(chat, account(epoch), &other), None, "{chat} {epoch} {other:?}");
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
        assert_eq!(installs.take("ses_1", account(1), &there), Some(of_project.scope.clone()));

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

    #[test]
    fn what_a_tool_asks_for_uses_its_card_up_also_where_that_showed_something_else() {
        let (session, account) = (SessionId::new("ses_1").unwrap(), AccountEpoch::new(1));
        let git = subject("mcp:git", "as offered", None);
        let shown = git.digest.to_prefixed();
        let mut installs = AllowedInstalls::default();
        let mut asks = |card: Option<&str>, session_id: &str, shown: Option<&str>| {
            if let Some(card) = card {
                let allowed = self::card(git.clone()).allowed(session.clone(), account);
                installs.allow(ApprovalRequestId::new(card).unwrap(), allowed);
            }
            installs.agreed(session_id, account, &git, shown)
        };
        assert_eq!(asks(None, "ses_1", Some(&shown)), Ok(None), "nobody allowed it: the page asks");
        assert_eq!(asks(Some("per_1"), "ses_1", Some(&shown)), Ok(Some(InstallScope::Global)));
        assert_eq!(asks(None, "ses_1", None), Ok(None), "one card, one install");
        assert_eq!(asks(Some("per_2"), "ses_1", Some("sha256:another")), Err(NotAsShown));
        assert_eq!(asks(None, "ses_1", Some(&shown)), Ok(None), "that card is used up");
        assert_eq!(asks(Some("per_3"), "no name of a chat", Some(&shown)), Ok(None));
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

    /// One in another scope is another one. Before what is installed was read nobody can say that it is gone.
    #[test]
    fn the_extension_of_a_card_is_looked_for_where_it_belongs_once_what_is_installed_was_read() {
        let of = |package: Option<&str>, is_for_project| InstallCall {
            name: String::from("Git"),
            source: None,
            request: None,
            package: package.map(|id| PackageId::new(id).unwrap()),
            is_for_project,
            stage: InstallStage::Committed,
        };
        let now = |call: &InstallCall, asked: Option<&InChat>, project: Option<&ProjectId>, ledger| {
            let find = |id: &PackageId, scope: &InstallScope| (id.as_str() == "mcp:git").then(|| scope.clone());
            InstalledNow::of(call, asked, project, ledger, find)
        };
        let (shop, known) = (ProjectId::new("shop").unwrap(), ReadingState::Known);
        let (everywhere, for_project) = (of(Some("mcp:git"), false), of(Some("mcp:git"), true));
        assert_eq!(now(&everywhere, None, Some(&shop), known), InstalledNow::There(InstallScope::Global));
        let in_shop = InstallScope::Project { project_id: shop.clone() };
        assert_eq!(now(&for_project, None, Some(&shop), known), InstalledNow::There(in_shop));
        assert_eq!(now(&for_project, None, None, known), InstalledNow::Unread, "nobody knows that project");
        let other = of(Some("mcp:time"), false);
        assert_eq!(now(&other, None, None, known), InstalledNow::Gone);
        let asked = InChat { became: Became::Installed, package: everywhere.package.clone() };
        assert_eq!(now(&other, Some(&asked), None, known), InstalledNow::There(InstallScope::Global), "this run knows");
        assert_eq!(now(&of(None, false), None, None, known), InstalledNow::Unnamed);
        for call in [&everywhere, &of(None, false)] {
            assert_eq!(now(call, None, None, ReadingState::Loading), InstalledNow::Reads);
            assert_eq!(now(call, None, None, ReadingState::Failed), InstalledNow::Unread);
        }
    }

    /// Why whoever carries an install out says that it failed.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Fails(InstallFault);

    impl fmt::Display for Fails {
        fn fmt(&self, line: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(line, "it failed at {:?}", self.0)
        }
    }

    impl InstallFailure for Fails {
        fn fault(&self) -> InstallFault {
            self.0
        }
    }

    /// The words are those of `InstallOutcomeV1` (`packages/ext/host/shared/plugin-install.ts`).
    #[test]
    fn a_tool_is_told_why_nothing_was_installed_by_what_that_failed_at() {
        for (fault, code) in [
            (InstallFault::NotOffered, "unknown-id"),
            (InstallFault::TakenBack, "unknown-id"),
            (InstallFault::NotAsShown, "source-changed"),
            (InstallFault::NotThePublishedFile, "source-changed"),
            (InstallFault::OutOfReach, "source-unreachable"),
            (InstallFault::NotCommitted, "transaction-failed"),
        ] {
            let answer = InstallAnswer::default();
            let on_its_way = Goes::OnItsWay(subject("mcp:git", "as offered", None), answer.awaited());
            answer.failed(Fails(fault));
            for goes in [Goes::failed(&Fails(fault)), on_its_way] {
                let Told::Failed(failure, detail) = goes.told() else { panic!("{goes:?}") };
                assert_eq!((failure.code(), detail), (code, format!("it failed at {fault:?}")), "{fault:?}");
            }
        }
    }

    #[test]
    fn an_install_of_a_chat_is_told_of_as_far_as_it_is_and_as_what_came_of_it() {
        use ChatInstallFailure::{ConsentRequired, TransactionFailed};
        let git = || subject("mcp:git", "as offered", None);
        let nothing = || String::from("nothing was installed");
        let ends = [|_: InstallAnswer<Fails>| {}, InstallAnswer::installed];
        let after = |goes: fn(InstallSubject, AwaitedInstall<Fails>) -> Goes<Fails>, end: usize| {
            let answer = InstallAnswer::default();
            let goes = goes(git(), answer.awaited());
            ends[end](answer);
            goes
        };
        let answer = InstallAnswer::default();
        let of = |goes: &Goes<Fails>| (goes.became().0, format!("{:?}", goes.told()));
        let told = |told: Told<'_>| format!("{told:?}");
        let there = |was_there| told(Told::Installed { subject: &git(), was_there });
        let on_its_way = Goes::OnItsWay(git(), answer.awaited());
        for goes in [&Goes::ToRead { has_agreed: true }, &Goes::Reads, &on_its_way] {
            assert_eq!(of(goes), (Became::OnItsWay, told(Told::OnItsWay)));
        }
        let asks = Goes::Asks(git(), answer.awaited());
        // The tool does not wait until the user comes to the page.
        assert_eq!(of(&asks), (Became::AsksOnPage, told(Told::Failed(ConsentRequired, nothing()))));
        assert_eq!(of(&after(Goes::Asks, 0)), (Became::Declined, told(Told::Failed(ConsentRequired, nothing()))));
        let lost = (Became::Failed(TransactionFailed), told(Told::Failed(TransactionFailed, nothing())));
        assert_eq!(of(&after(Goes::OnItsWay, 0)), lost, "it was lost on its way");
        for goes in [Goes::Asks, Goes::OnItsWay] {
            assert_eq!(of(&after(goes, 1)), (Became::Installed, there(false)));
        }
        assert_eq!(of(&Goes::WasThere(git())), (Became::Installed, there(true)));
    }

    #[test]
    fn one_name_is_for_one_install_of_one_account_and_its_card_says_how_that_goes() {
        let account = AccountEpoch::new;
        let mut installs = ChatInstalls::default();
        let git = || subject("mcp:git", "as offered", None);
        let (asked, name) = ("git for all projects", String::from("Git"));
        installs.remember(
            String::from("install_1"),
            account(1),
            ChatInstall { asked, name: name.clone(), goes: Goes::<Fails>::WasThere(git()) },
        );
        let goes = Goes::Nowhere(ChatInstallFailure::UnknownId, String::new());
        installs.remember(String::from("install_2"), account(2), ChatInstall { asked: "other", name, goes });
        assert_eq!(installs.is_known("install_1", account(1), &asked), Some(true));
        assert_eq!(installs.is_known("install_1", account(1), &"git for this project"), Some(false));
        assert_eq!(installs.is_known("install_1", account(2), &asked), None);
        assert_eq!(installs.is_known("install_3", account(1), &asked), None);
        let of = |epoch: u64| installs.in_chats(|asked| asked == account(epoch)).into_iter().collect::<Vec<_>>();
        let there = InChat { became: Became::Installed, package: Some(git().id) };
        assert_eq!(of(1), [(String::from("install_1"), there)]);
        let gone = InChat { became: Became::Failed(ChatInstallFailure::UnknownId), package: None };
        assert_eq!(of(2), [(String::from("install_2"), gone)]);
    }

    #[test]
    fn whose_source_is_to_be_read_is_read_once_for_who_is_still_here() {
        let account = AccountEpoch::new;
        let mut installs = ChatInstalls::default();
        let ask = |installs: &mut ChatInstalls<_>, epoch: u64, asked: &'static str, goes: Goes<Fails>| {
            let install = ChatInstall { asked, name: asked.to_owned(), goes };
            installs.remember(asked.to_owned(), account(epoch), install);
        };
        ask(&mut installs, 1, "hub", Goes::ToRead { has_agreed: false });
        ask(&mut installs, 1, "xcode", Goes::ToRead { has_agreed: true });
        ask(&mut installs, 1, "git", Goes::WasThere(subject("mcp:git", "as offered", None)));
        ask(&mut installs, 2, "of another", Goes::ToRead { has_agreed: true });
        let unread = |asked, epoch, has_agreed| UnreadInstall { asked, account: account(epoch), has_agreed };
        let is_here = |epoch: u64| move |asked| asked == account(epoch);
        assert_eq!(installs.take_unread(is_here(1)), [unread("hub", 1, false), unread("xcode", 1, true)]);
        assert_eq!(installs.take_unread(is_here(1)), []);
        assert_eq!(installs.of("hub", account(1)).unwrap().goes.told(), Told::OnItsWay);
        assert_eq!(installs.take_unread(is_here(2)), [unread("of another", 2, true)]);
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
        // By then it is something else, and the others are as they were.
        installs.remember(String::from("other"), account(2), 8);
        installs.remember(String::from("other"), account(1), 9);
        assert_eq!([1, 2].map(|epoch| installs.of("other", account(epoch))), [Some(&9), Some(&8)]);
        assert_eq!(installs.of("req2", account(1)), None, "there is one more");
    }
}
