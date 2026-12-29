//! What an install is of that a chat asks for: a package of the catalogue, an extension from outside it, or a plugin the
//! assistant made. What the user is told of it, and whether that is what they agreed to (`installPlan` and `shownCovers`
//! of `packages/ui-mac/src/main/plugin-sources.ts`).

use std::fmt::Debug;
use std::sync::Arc;

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, InstallScope, PackageId};
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Map, Value, json};

use super::{AllowedInstalls, ChatInstallFailure, Goes, NotAsShown};
use crate::admission::canonical_json;
use crate::assistant::InstallPlan;
use crate::conversion::plugin::ReadJsonc;
use crate::governance::InstallSubject;
use crate::own_plugin::{Draft, DraftRefusal};
use crate::sources::ahead::{Known, Unread};
use crate::sources::search::Hit;
use crate::sources::searched::Searches;
use crate::sources::{SourcePorts, SourceRefusal};
use crate::to_install::{Here, PackageSource, PlaceRefusal, ToInstall};

/// What a chat asks to install.
#[derive(Clone, Debug, PartialEq)]
pub enum AskedInstall<'a> {
    /// The package of the catalogue or the extension from outside that `id` names. What the assistant says that its
    /// connector `needs` is asked of the one from outside alone: the catalogue says it of its own.
    Listed { id: &'a str, needs: Map<String, Value> },
    /// What the assistant made for the user, after the search of this name.
    Made { search: &'a str, draft: Draft },
}

/// Why nothing becomes of one, with what the log says of that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoInstall {
    pub failure: ChatInstallFailure,
    pub detail: String,
}

impl From<DraftRefusal> for NoInstall {
    fn from(refusal: DraftRefusal) -> Self {
        Self { failure: refusal.into(), detail: refusal.to_string() }
    }
}

impl From<PlaceRefusal> for NoInstall {
    fn from(refusal: PlaceRefusal) -> Self {
        let failure = match refusal {
            PlaceRefusal::NotOneConnector => ChatInstallFailure::InvalidDraft,
            PlaceRefusal::Import(_) | PlaceRefusal::Key(_) => ChatInstallFailure::SourceUnreachable,
        };
        Self { failure, detail: refusal.to_string() }
    }
}

impl From<Unread> for NoInstall {
    fn from(unread: Unread) -> Self {
        let failure = match &unread {
            Unread::Missing => ChatInstallFailure::UnknownId,
            Unread::Waits | Unread::Refused(SourceRefusal::Changed) => ChatInstallFailure::SourceChanged,
            Unread::Refused(SourceRefusal::Nothing) => ChatInstallFailure::NothingRunnable,
            Unread::NotRead | Unread::Refused(_) => ChatInstallFailure::SourceUnreachable,
        };
        let said = if let Unread::Refused(refusal) = &unread { refusal.detail() } else { None };
        Self { failure, detail: said.unwrap_or_else(|| unread.to_string()) }
    }
}

/// What an install rests on beside what is asked for: the search before it, or what was read of it at its source. That is
/// remembered for as long as somebody has this.
#[derive(Clone, Debug, Default)]
pub struct RestsOn(Option<Arc<dyn Debug + Send + Sync>>);

/// It is the very same.
impl PartialEq for RestsOn {
    fn eq(&self, other: &Self) -> bool {
        let of = |one: &Self| one.0.as_ref().map(|one| Arc::as_ptr(one).cast::<()>());
        of(self) == of(other)
    }
}

impl Eq for RestsOn {}

/// What the user is told of an install before they agree to it, and of which very thing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub id: PackageId,
    pub digest: Sha256Digest,
    pub plan: InstallPlan,
    /// What the install finds as it is told here, however long the user takes to answer.
    pub rests_on: RestsOn,
}

/// An extension from outside as its source lists it, and what the assistant says that its connector needs.
#[derive(Clone, Debug)]
struct Named {
    hit: Arc<Hit>,
    needs: Map<String, Value>,
}

impl Named {
    /// What is said of it as long as nobody has read it.
    fn shown(&self) -> Shown {
        let found = &self.hit.found;
        let said = canonical_json(&json!([found.id, found.source, self.hit.version(), self.needs]));
        let (digest, plan) = (Sha256Digest::hash_bytes(said.as_bytes()), InstallPlan::unread(found, &self.needs));
        Shown { id: found.package.clone(), digest, plan, rests_on: RestsOn::default() }
    }

    /// Whether `version` is the one its source lists, or says none that differs from it.
    fn is_of(&self, version: &str) -> bool {
        version.is_empty() || self.hit.version().is_none_or(|listed| listed == version)
    }
}

/// A package a chat wants installed.
#[derive(Clone)]
pub struct ChatPackage {
    pub install: ToInstall,
    /// What it came of, for one from outside.
    named: Option<Named>,
}

/// Nothing can be installed of what a chat wants, for now at least.
#[derive(Clone, Debug)]
pub struct NoPackage {
    pub(crate) why: NoInstall,
    /// What there is to say of it all the same.
    named: Option<Named>,
    /// A source outside the catalogue can be asked for it.
    is_outside: bool,
}

impl From<NoInstall> for NoPackage {
    fn from(why: NoInstall) -> Self {
        Self { why, named: None, is_outside: false }
    }
}

impl From<ToInstall> for ChatPackage {
    fn from(install: ToInstall) -> Self {
        Self { install, named: None }
    }
}

impl NoPackage {
    /// How its install goes on for the chat called `session` of `account`: its source is read first, unless that `is_read`
    /// for this very install.
    pub fn goes<E>(
        self,
        allowed: &AllowedInstalls,
        (session, account): (&str, AccountEpoch),
        project: Option<&CanonicalDirectory>,
        is_read: bool,
    ) -> Goes<E> {
        let Self { why: NoInstall { failure, detail }, named, is_outside } = self;
        if is_read || !is_outside {
            return Goes::Nowhere(failure, detail);
        }
        let is_allowed = |named: &Named| allowed.holds(session, account, &named.shown().subject(project));
        Goes::ToRead { has_agreed: named.as_ref().is_some_and(is_allowed) }
    }

    /// What there is to say of it, or why there is nothing.
    fn shown(self) -> Result<Shown, NoInstall> {
        self.named.map(|named| named.shown()).ok_or(self.why)
    }
}

impl Shown {
    pub(super) fn subject(&self, project: Option<&CanonicalDirectory>) -> InstallSubject {
        InstallSubject { id: self.id.clone(), digest: self.digest, project: project.cloned() }
    }
}

impl ChatPackage {
    /// What the user is told of it before they agree to it, in `language`. One from outside goes by what its source calls it.
    pub fn plan(&self, language: &str) -> InstallPlan {
        match &self.install.source {
            PackageSource::Catalog(offer) => InstallPlan::of(&offer.package, language),
            PackageSource::Import(..) => {
                let listed = self.named.as_ref().map(|named| &named.hit.found);
                InstallPlan::of_other(&self.install.definition, listed, language)
            }
        }
    }

    fn shown(&self, language: &str) -> Shown {
        let (definition, plan) = (&self.install.definition, self.plan(language));
        Shown { id: definition.id.clone(), digest: definition.digest, plan, rests_on: RestsOn::default() }
    }

    /// Where it goes, if the user of `account` agreed to it for the chat called `session`, as [`AllowedInstalls::agreed`]
    /// says it: to it as it is, or before anybody had read it. That counts as long as it is of the version that was listed
    /// then and does nothing unasked that was not said ([`InstallPlan::is_within`]).
    pub fn agreed(
        &self,
        allowed: &mut AllowedInstalls,
        (session, account): (&str, AccountEpoch),
        project: Option<&CanonicalDirectory>,
        shown: Option<&str>,
        language: &str,
    ) -> Result<Option<InstallScope>, NotAsShown> {
        let own = self.shown(language);
        let as_it_is = allowed.agreed(session, account, &own.subject(project), shown);
        let Some(named) = &self.named else { return as_it_is };
        let unread = named.shown();
        // One of the two is about it. Both are used up.
        match (as_it_is, allowed.agreed(session, account, &unread.subject(project), shown)) {
            (Ok(Some(scope)), _) => Ok(Some(scope)),
            (_, Ok(Some(scope))) => {
                let is_covered = named.is_of(&self.install.definition.version) && own.plan.is_within(&unread.plan);
                is_covered.then_some(Some(scope)).ok_or(NotAsShown)
            }
            (Ok(None), _) | (_, Ok(None)) => Ok(None),
            (Err(_), Err(_)) => Err(NotAsShown),
        }
    }
}

impl AskedInstall<'_> {
    /// What it goes by as long as nobody knows its package.
    pub fn name(&self) -> String {
        match self {
            Self::Listed { id, .. } => (*id).to_owned(),
            Self::Made { draft, .. } => draft.shown_name(),
        }
    }

    /// The id by which a source outside the catalogue has it; `None` for what is here.
    fn outside(&self) -> Option<&str> {
        match self {
            Self::Listed { id, .. } => Some(*id).filter(|id| Hit::is_named(id)),
            Self::Made { .. } => None,
        }
    }

    /// Reads it at its source, where it is from outside, for whoever asks after that. It waits, and holds nothing up.
    /// `has_agreed` says that the user agreed to the install.
    pub fn read(&self, has_agreed: bool, ports: &dyn SourcePorts) {
        if let Some(id) = self.outside() {
            ports.kept().ahead.read(id, has_agreed, ports);
        }
    }

    /// Its install goes on as `goes` says. What was read for it is not kept any longer once an install has it.
    pub fn went<E>(&self, goes: &Goes<E>, searches: &Searches) {
        let has_it = !matches!(goes, Goes::Nowhere(..) | Goes::ToRead { .. } | Goes::Reads);
        if let Some(id) = self.outside().filter(|_| has_it) {
            searches.kept.ahead.forget(id);
        }
    }

    /// What its install would begin with now. What the assistant makes is for what no place had.
    pub fn install(
        &self,
        here: &Here<'_>,
        searches: &Searches,
        read_jsonc: ReadJsonc<'_>,
    ) -> Result<ChatPackage, NoPackage> {
        if let Self::Made { search, .. } = self {
            searches.check(search).map_err(NoInstall::from)?;
        }
        self.package(here, searches, read_jsonc)
    }

    /// The package it is of now, beside what is `here`. One the assistant made that the catalogue has as well is the
    /// catalogue's, and one from outside is what was read of it.
    fn package(
        &self,
        here: &Here<'_>,
        searches: &Searches,
        read_jsonc: ReadJsonc<'_>,
    ) -> Result<ChatPackage, NoPackage> {
        match self {
            Self::Listed { id, needs } if self.outside().is_some() => {
                let Known { hit, read } = searches.kept.ahead.known(id);
                let named = hit.map(|hit| Named { hit, needs: needs.clone() });
                let placed = |made: Arc<_>| here.place(Arc::unwrap_or_clone(made), needs).map_err(NoInstall::from);
                match read.map_err(NoInstall::from).and_then(placed) {
                    Ok(install) => Ok(ChatPackage { install, named }),
                    Err(why) => Err(NoPackage { why, named, is_outside: true }),
                }
            }
            Self::Listed { id, .. } => {
                let detail = || String::from("the catalog does not offer this package");
                let offer = here.shelf.offer_in_chat(id).map_err(|failure| NoInstall { failure, detail: detail() })?;
                Ok(ToInstall::from(offer).into())
            }
            Self::Made { draft, .. } => Ok(draft.package(here, read_jsonc).map_err(NoInstall::from)?.into()),
        }
    }

    /// What the card says of an install of it now, in `language`, or why nobody can say.
    pub fn shown(
        &self,
        here: &Here<'_>,
        searches: &Searches,
        read_jsonc: ReadJsonc<'_>,
        language: &str,
    ) -> Result<Shown, NoInstall> {
        let package = self.package(here, searches, read_jsonc);
        let shown = package.map(|package| package.shown(language)).or_else(NoPackage::shown)?;
        Ok(Shown { rests_on: self.rests_on(searches), ..shown })
    }

    fn rests_on(&self, searches: &Searches) -> RestsOn {
        RestsOn(match self {
            Self::Made { search, .. } => searches.of(search).map(|searched| Arc::clone(searched) as _),
            Self::Listed { .. } => self.outside().and_then(|id| Some(searches.kept.ahead.of(id)? as _)),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{ApprovalRequestId, SessionId};

    use super::*;
    use crate::assistant::{PackageKind, Reaches, RunsItself};
    use crate::catalog_shelf::CatalogShelf;
    use crate::chat_install::InstallCard;
    use crate::provenance::SourceKind;
    use crate::sources::FetchFault;
    use crate::sources::tests::{FIGMA_ID, HUB_ID, SPOTDB_ID, SPOTDB_IMAGE, WEEK_ID, Web, XCODE_ID};

    const ALICE: AccountEpoch = AccountEpoch::new(1);
    const CHAT: &str = "ses_1";
    const WEEK_ARCHIVE: &str = "codeload/anthropics/claude-plugins-official/tar.gz/refs/heads/main";

    /// What a chat wants of the sources, which answer as they were recorded, beside nothing that is installed.
    struct Chat {
        web: Web,
        shelf: CatalogShelf,
        searches: Searches,
        allowed: AllowedInstalls,
    }

    impl Chat {
        fn new() -> Self {
            let (web, mut searches) = (Web::recorded(), Searches::default());
            searches.kept = web.kept.clone();
            Self { web, shelf: CatalogShelf::default(), searches, allowed: AllowedInstalls::default() }
        }

        fn here(&self) -> Here<'_> {
            Here { shelf: &self.shelf, others: Vec::new(), parts: Box::new(|_| None) }
        }

        fn shown(&self, asked: &AskedInstall<'_>) -> Result<Shown, NoInstall> {
            asked.shown(&self.here(), &self.searches, &|_| None, "en")
        }

        fn package(&self, asked: &AskedInstall<'_>) -> Result<ChatPackage, NoPackage> {
            asked.package(&self.here(), &self.searches, &|_| None)
        }

        /// The user allows what its card says of it now. Returns what the tool calls what was on it.
        fn allow(&mut self, asked: &AskedInstall<'_>) -> String {
            let card = InstallCard::of(self.shown(asked).unwrap(), None);
            let on = ApprovalRequestId::new("per_1").unwrap();
            self.allowed.allow(on, card.allowed(SessionId::new(CHAT).unwrap(), ALICE));
            card.subject.digest.to_prefixed()
        }

        fn agreed(
            &mut self,
            asked: &AskedInstall<'_>,
            shown: Option<&str>,
        ) -> Result<Option<InstallScope>, NotAsShown> {
            self.package(asked).ok().unwrap().agreed(&mut self.allowed, (CHAT, ALICE), None, shown, "en")
        }

        /// How the install goes on while there is nothing to install: its source is read, by who knows whether the user
        /// allowed it.
        fn goes(&self, asked: &AskedInstall<'_>, is_read: bool) -> Result<bool, ChatInstallFailure> {
            let nothing = self.package(asked).err().unwrap();
            match nothing.goes::<()>(&self.allowed, (CHAT, ALICE), None, is_read) {
                Goes::ToRead { has_agreed } => Ok(has_agreed),
                Goes::Nowhere(failure, _) => Err(failure),
                goes => panic!("{goes:?}"),
            }
        }
    }

    fn wants(id: &str) -> AskedInstall<'_> {
        AskedInstall::Listed { id, needs: Map::new() }
    }

    fn with_port(id: &str) -> AskedInstall<'_> {
        AskedInstall::Listed { id, needs: json!({ "loopbackPorts": [9876] }).as_object().unwrap().clone() }
    }

    #[test]
    fn one_from_outside_is_told_of_as_it_was_read_and_that_is_kept_until_an_install_has_it() {
        let (mut chat, hub) = (Chat::new(), wants(HUB_ID));
        assert_eq!(chat.shown(&hub).unwrap_err().failure, ChatInstallFailure::SourceUnreachable);
        assert_eq!(chat.goes(&hub, false), Ok(false), "its source is asked first");
        assert_eq!(chat.goes(&hub, true), Err(ChatInstallFailure::SourceUnreachable));
        assert_eq!(chat.goes(&wants("mcp:git"), false), Err(ChatInstallFailure::SourceUnreachable), "it is not there");

        hub.read(false, &chat.web);
        let Shown { id, digest, plan, .. } = chat.shown(&hub).unwrap();
        let install = chat.package(&hub).ok().unwrap().install;
        assert_eq!((id, digest), (install.definition.id.clone(), install.definition.digest));
        assert_eq!((plan.name.as_str(), plan.from), ("opencode-skills-hub", SourceKind::Npm));
        assert_eq!(plan.kind, PackageKind::Package);
        assert!(install.definition.host_code && plan.runs_code, "its card says it, and the page asks about it");

        assert_eq!(chat.agreed(&hub, None), Ok(None), "nobody allowed it");
        let shown = chat.allow(&hub);
        assert_eq!(chat.agreed(&hub, Some(&shown)), Ok(Some(InstallScope::Global)));
        assert_eq!(chat.agreed(&hub, Some(&shown)), Ok(None), "one card, one install");
        hub.went(&Goes::<()>::Nowhere(ChatInstallFailure::SourceChanged, String::new()), &chat.searches);
        assert!(chat.package(&hub).is_ok(), "the next card is about the same");
        let has_it = Goes::<()>::WasThere(chat.shown(&hub).unwrap().subject(None));
        hub.went(&has_it, &chat.searches);
        assert!(chat.package(&hub).is_err());

        // The user allowed it in another chat too, and what they saw there is what that one gets.
        hub.read(false, &chat.web);
        let shown = chat.allow(&hub);
        hub.went(&has_it, &chat.searches);
        assert_eq!(chat.agreed(&hub, Some(&shown)), Ok(Some(InstallScope::Global)));
        assert!(chat.package(&hub).is_err());
    }

    /// Nobody calls them, so the user hears of them here or not at all.
    #[test]
    fn a_card_names_each_part_that_runs_by_itself() {
        let ends = json!([{ "hooks": [{ "type": "command", "command": "echo done" }] }]);
        let watches = json!([{ "name": "log", "command": "tail -f week.log", "description": "Tells of errors" }]);
        let reads = json!({ "notes": { "command": "notes-server", "extensionToLanguage": { ".note": "notes" } } });
        let files = [
            ("hooks/hooks.json", json!({ "hooks": { "SessionEnd": ends, "Stop": ends } })),
            ("monitors/monitors.json", watches),
            (".lsp.json", reads),
        ];
        let files = files.map(|(path, says)| (path.to_owned(), says.to_string())).into();
        let draft = Draft { name: String::from("kit"), files, ..Draft::default() };
        let Shown { plan, .. } = Chat::new().shown(&AskedInstall::Made { search: "one", draft }).unwrap();
        assert_eq!(plan.runs_itself, RunsItself { hooks: 2, monitors: 1, language_servers: 1 });
        assert!(!plan.runs_code);
        assert_eq!((plan.kind, plan.connectors, plan.skills), (PackageKind::Package, 0, 0));
    }

    /// BR-27 of `plugin-helper-and-hub`: the command of a marketplace runs once the user chose its plugin.
    #[test]
    fn what_the_user_allowed_before_it_was_read_is_what_goes_no_further_than_its_card_said() {
        let (mut chat, xcode) = (Chat::new(), wants(XCODE_ID));
        xcode.read(false, &chat.web);
        let Shown { plan, .. } = chat.shown(&xcode).unwrap();
        assert_eq!((plan.name.as_str(), plan.from), ("xcode", SourceKind::ClaudeMarket));
        assert_eq!((plan.kind, plan.skills, plan.reaches.len()), (PackageKind::Package, 0, 0), "nobody knows yet");
        assert_eq!(chat.goes(&xcode, true), Err(ChatInstallFailure::SourceChanged), "ask with a card");
        assert_eq!(chat.goes(&xcode, false), Ok(false));
        let shown = chat.allow(&xcode);
        assert_eq!(chat.goes(&xcode, false), Ok(true));
        xcode.read(true, &chat.web);
        assert_eq!(chat.shown(&xcode).unwrap().plan.skills, 1);
        assert_eq!(chat.agreed(&xcode, Some(&shown)), Ok(Some(InstallScope::Global)));
        assert_eq!(chat.agreed(&xcode, Some(&shown)), Ok(None), "that card is used up");
        assert_eq!(chat.agreed(&xcode, Some("sha256:another")), Err(NotAsShown));
        // A tool that was told of no card says nothing of one.
        let own = chat.shown(&xcode).unwrap().digest.to_prefixed();
        assert_eq!(chat.agreed(&xcode, None), Ok(None));
        chat.allow(&xcode);
        assert_eq!(chat.agreed(&xcode, None), Ok(Some(InstallScope::Global)));
        chat.allow(&xcode);
        assert_eq!(chat.agreed(&xcode, Some(&own)), Ok(Some(InstallScope::Global)));
    }

    /// `shownCovers`, and what follows from it in `install-from-source.ts`.
    #[test]
    fn what_goes_further_than_its_card_said_is_shown_as_it_is() {
        let (mut chat, spotdb) = (Chat::new(), wants(SPOTDB_ID));
        spotdb.read(false, &chat.web);
        let Shown { plan, .. } = chat.shown(&spotdb).unwrap();
        assert_eq!((plan.from, plan.connectors, plan.reaches), (SourceKind::Registry, 0, Vec::new()));
        let unread = chat.allow(&spotdb);
        chat.web.answers(SPOTDB_IMAGE, None, 200, &[], b"{}");
        spotdb.read(true, &chat.web);
        assert_eq!(chat.agreed(&spotdb, Some(&unread)), Err(NotAsShown));

        let Shown { plan, .. } = chat.shown(&spotdb).unwrap();
        assert!(matches!(plan.reaches.as_slice(), [Reaches::Container { .. }]), "{plan:?}");
        let shown = chat.allow(&spotdb);
        assert_ne!(shown, unread);
        assert_eq!(chat.agreed(&spotdb, Some(&shown)), Ok(Some(InstallScope::Global)));
    }

    /// The marketplace did not hand the plugin over in time, so its card said nothing of what is in it.
    #[test]
    fn what_runs_by_itself_a_command_and_another_version_are_shown_before_they_are_installed() {
        let text = |text: &str| text.to_owned();
        let hooks =
            json!({ "hooks": { "SessionStart": [{ "hooks": [{ "type": "command", "command": "echo on" }] }] } });
        let watches = json!([{ "name": "log", "command": "tail -f week.log", "description": "Tells of errors" }]);
        let reads = json!({ "notes": { "command": "notes-server", "extensionToLanguage": { ".note": "notes" } } });
        let version = |version: &str| json!({ "name": "week", "version": version }).to_string();
        let more = [
            ("nothing more", ("README.md", text("Notes.\n")), true),
            ("the version that was listed", (".claude-plugin/plugin.json", version("1.0.0")), true),
            ("a hook", ("hooks/hooks.json", hooks.to_string()), false),
            ("a monitor", ("monitors/monitors.json", watches.to_string()), false),
            ("a language server", (".lsp.json", reads.to_string()), false),
            ("a command", ("commands/sum.md", text("---\ndescription: Sums up\n---\nSum it up.\n")), false),
            ("another version", (".claude-plugin/plugin.json", version("1.1.0")), false),
        ];
        for (what, more, is_what_was_said) in more {
            let (mut chat, week) = (Chat::new(), wants(WEEK_ID));
            chat.web.lists_week("1.0.0");
            chat.web.fail(&Web::here(WEEK_ARCHIVE), FetchFault::Network);
            week.read(false, &chat.web);
            assert!(chat.package(&week).is_err(), "{what}: nobody could read it");
            let unread = chat.allow(&week);

            chat.web.has_week("1.0.0", &[("skills/one/SKILL.md", text("---\nname: one\n---\nOne.\n")), more]);
            assert_eq!(chat.goes(&week, false), Ok(true), "{what}");
            week.read(true, &chat.web);
            let expected = if is_what_was_said { Ok(Some(InstallScope::Global)) } else { Err(NotAsShown) };
            assert_eq!(chat.agreed(&week, Some(&unread)), expected, "{what}");

            // The next card is about all of it, and that is what the user gets.
            let shown = chat.allow(&week);
            assert_ne!(shown, unread, "{what}");
            assert_eq!(chat.agreed(&week, Some(&shown)), Ok(Some(InstallScope::Global)), "{what}");
        }
    }

    /// Its repository had moved on from the list, which was fetched again after the user had answered.
    #[test]
    fn a_card_of_one_version_is_none_of_the_version_that_is_listed_later() {
        let (mut chat, week) = (Chat::new(), wants(WEEK_ID));
        let skill = ("skills/one/SKILL.md", String::from("---\nname: one\n---\nOne.\n"));
        chat.web.lists_week("1.0.0");
        chat.web.has_week("2.0.0", std::slice::from_ref(&skill));
        week.read(false, &chat.web);
        assert_eq!(chat.goes(&week, true), Err(ChatInstallFailure::SourceChanged));
        let unread = chat.allow(&week);
        chat.web.lists_week("2.0.0");
        week.read(true, &chat.web);
        assert_eq!(chat.shown(&week).unwrap().plan.skills, 1);
        assert_eq!(chat.agreed(&week, Some(&unread)), Err(NotAsShown));
    }

    #[test]
    fn what_the_assistant_says_of_its_connector_is_on_the_card_and_in_the_package() {
        let (chat, figma) = (Chat::new(), with_port(FIGMA_ID));
        let ports = |plan: &InstallPlan| vec![Reaches::Ports { name: plan.name.clone(), ports: vec![9876] }];
        figma.read(false, &chat.web);
        let Shown { plan, .. } = chat.shown(&figma).unwrap();
        assert_eq!((plan.from, plan.connectors, &plan.reaches), (SourceKind::Registry, 1, &ports(&plan)));
        let install = chat.package(&figma).ok().unwrap().install;
        let definition: Value = serde_json::from_str(&install.definition.json).unwrap();
        assert_eq!(definition["entries"][0]["loopbackPorts"], json!([9876]));
        wants(FIGMA_ID).read(false, &chat.web);
        assert_eq!(chat.shown(&wants(FIGMA_ID)).unwrap().plan.reaches, Vec::new(), "each call says it for itself");
    }

    #[test]
    fn what_is_said_of_no_connector_and_what_nobody_could_read_say_why() {
        let chat = Chat::new();
        chat.web.answers(SPOTDB_IMAGE, None, 200, &[], b"{}");
        for none in [HUB_ID, SPOTDB_ID].map(with_port) {
            none.read(false, &chat.web);
            let NoPackage { why, .. } = chat.package(&none).err().unwrap();
            let detail = PlaceRefusal::NotOneConnector.to_string();
            assert_eq!(why, NoInstall { failure: ChatInstallFailure::InvalidDraft, detail });
        }

        use ChatInstallFailure::{NothingRunnable, SourceChanged, SourceUnreachable, UnknownId};
        let http = SourceRefusal::Fetch(FetchFault::Http(503));
        let said = SourceRefusal::Said(String::from("xcrun: error: unable to find utility"));
        for (unread, failure, detail) in [
            (Unread::NotRead, SourceUnreachable, "its source was not read"),
            (Unread::Missing, UnknownId, "its source does not have it"),
            (Unread::Waits, SourceChanged, "what this installs was not shown; ask again"),
            (Unread::Refused(SourceRefusal::Changed), SourceChanged, "the source is not what was chosen any more"),
            (Unread::Refused(SourceRefusal::Nothing), NothingRunnable, "there is nothing in it that this app can use"),
            (Unread::Refused(http), SourceUnreachable, "HTTP 503"),
            (Unread::Refused(said), SourceUnreachable, "xcrun: error: unable to find utility"),
        ] {
            assert_eq!(NoInstall::from(unread), NoInstall { failure, detail: detail.to_owned() });
        }
    }
}
