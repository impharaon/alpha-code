//! The installs the assistant asks for in a chat, as the engine asks for them and the user allowed them. What one is of,
//! who is asked about it, how it goes on and what became of it is said by [`codepuppy_extensions::to_install`],
//! [`codepuppy_extensions::install_desk`] and [`codepuppy_extensions::chat_install`].

use codepuppy_engine::sidecar_wire::{HubRequestQuery, HubRequestRecord, HubRequestReply, InstalledNow, InstalledPart};
use codepuppy_extensions::chat_install::{
    AllowedInstalls, AskedInstall, ChatPackage, Goes, InstallCard, NoInstall, Shown, UnreadInstall,
};
use codepuppy_extensions::install_desk::{ChatAsk, ChatStep};

use super::*;

impl ExtensionsHost {
    /// The package that is installed as `id` for `project` or for all of them, in whichever version.
    fn installed_as(&self, id: &PackageId, project: Option<&CanonicalDirectory>) -> Option<&LedgerPackage> {
        let is_it = |row: &&LedgerPackage| row.key.id == *id && row.project_path.as_ref() == project;
        self.committed.packages.iter().find(is_it)
    }

    /// What is here already where something is about to be installed, for the project at `project` or for all of them.
    pub(super) fn here(&self, project: Option<&CanonicalDirectory>) -> Here<'_> {
        let project = project.cloned();
        let parts = move |id: &PackageId| {
            let package = self.installed_as(id, project.as_ref()).and_then(|row| self.runtime_package(&row.key));
            package.map(|package| package.entries.iter().map(|entry| entry.entry.clone()).collect()).unwrap_or_default()
        };
        Here { shelf: &self.shelf, others: self.committed.others().collect(), parts: Box::new(parts) }
    }

    fn shown(
        &self,
        asked: &AskedInstall<'_>,
        project: Option<&CanonicalDirectory>,
        language: &str,
    ) -> Result<Shown, NoInstall> {
        asked.shown(&self.here(project), &self.searches, &|content| parse_jsonc(content).ok(), language)
    }

    /// What the card of the install `request` is about says, for `project` or for all of them, and what allowing it
    /// agrees to. `None` for one that would be of nothing: nobody can agree to it.
    pub fn install_card(
        &self,
        request: &HubInstallSubjectRequest,
        project: Option<(ProjectId, CanonicalDirectory)>,
        language: &str,
    ) -> Option<InstallCard> {
        let shown = self.shown(&request.asked(), project.as_ref().map(|(_, folder)| folder), language).ok()?;
        Some(InstallCard::of(shown, project))
    }

    /// What an install would be of now, for the card the engine asks with.
    pub fn hub_install_subject(&self, request: &HubInstallSubjectRequest, language: &str) -> HubInstallSubjectReply {
        HubInstallSubjectReply::of(self.shown(&request.asked(), request.project().as_ref(), language))
    }

    /// Takes on the install an engine of `account` asks for in a chat, or goes on with it once its source `is_read`. One
    /// the user allowed on its card, which `allowed` knows, goes on without another question ([`Self::take_due`]). Any
    /// other waits for the user on the page. What became of it is told by [`Self::hub_request`].
    pub fn request_from_chat(
        &mut self,
        request: &HubInstallRequest,
        account: AccountEpoch,
        allowed: &Mutex<AllowedInstalls>,
        language: &str,
        is_read: bool,
    ) -> Result<(), HubInstallRefusal> {
        if !self.installs.is_here(account) {
            return Err(HubInstallRefusal::Unavailable);
        }
        let project = request.project()?;
        let known = self.chat_installs.is_known(&request.request_id, account, request);
        if let Some(is_the_same) = known.filter(|_| !is_read) {
            return if is_the_same { Ok(()) } else { Err(HubInstallRefusal::Invalid) };
        }
        let (asked, by) = (request.asked(), (request.session_id.as_str(), account));
        let read_jsonc = |content: &[u8]| parse_jsonc(content).ok();
        let package = asked.install(&self.here(project.as_ref()), &self.searches, &read_jsonc);
        let (name, goes) = match package {
            Ok(package) => {
                let agreed =
                    package.agreed(&mut lock(allowed), by, project.as_ref(), request.shown.as_deref(), language);
                let begin = |scope| self.begin_from_chat(package.clone(), request, project, account, scope);
                let goes = agreed.map_or_else(|_| Goes::failed(&CustomizationError::ConsentChanged), begin);
                (package.plan(language).name, goes)
            }
            Err(nothing) => (asked.name(), nothing.goes(&lock(allowed), by, project.as_ref(), is_read)),
        };
        asked.went(&goes, &self.searches);
        let install = ChatInstall { asked: request.clone(), name, goes };
        self.chat_installs.remember(request.request_id.clone(), account, install);
        Ok(())
    }

    /// `agreed` is where it goes, if the user allowed it already.
    fn begin_from_chat(
        &mut self,
        ChatPackage { install: package, .. }: ChatPackage,
        request: &HubInstallRequest,
        project: Option<CanonicalDirectory>,
        account: AccountEpoch,
        agreed: Option<InstallScope>,
    ) -> Goes<CustomizationError> {
        let definition = &package.definition;
        let subject = InstallSubject::of(definition, project.as_ref());
        self.settle(self.last_seen).ok();
        let ask = ChatAsk {
            request: request.request_id.clone(),
            subject,
            account,
            decision: self.decide(definition, project.as_ref(), InstallConsent::None, false),
            runs_code: definition.host_code,
            allowed: agreed
                .and_then(|scope| LedgerScope::of(scope, project))
                .map(|scope| PendingConsent { package: package.clone(), scope }),
            of: package,
        };
        let (agreed, answer, goes) = match self.installs.ask_in_chat(ask) {
            ChatStep::Is(goes) => return goes,
            ChatStep::Unpublished => return Goes::failed(&CustomizationError::SnapshotUnpublished),
            ChatStep::Begins(agreed, answer, goes) => (agreed, answer, goes),
        };
        match self.go_on(agreed, answer, InstallConsent::Package, account) {
            Ok(InstallStep::Fetch(fetch)) => self.agreed.push(*fetch),
            Ok(_) => {}
            Err(error) => return Goes::failed(&error),
        }
        goes
    }

    /// What installs of chats go on with, once: the files of those the user allowed, and the sources of those that are
    /// from outside.
    pub fn take_due(&mut self) -> (Vec<PackageFetch>, Vec<UnreadInstall<HubInstallRequest>>) {
        let unread = self.chat_installs.take_unread(|account| self.installs.is_here(account));
        (std::mem::take(&mut self.agreed), unread)
    }

    /// What became of the install an engine of `account` asked for under the name in `query`.
    pub fn hub_request(&self, query: &HubRequestQuery, account: AccountEpoch) -> HubRequestReply {
        let now = |subject: &InstallSubject| {
            let row = self.installed_as(&subject.id, subject.project.as_ref())?;
            let parts = self.runtime_package(&row.key).map(InstalledPart::all_of).unwrap_or_default();
            Some(InstalledNow::of(&row.facts.provenance, parts))
        };
        let install = self.chat_installs.of(&query.request_id, account);
        let record = install.map(|install| HubRequestRecord::of(query.request_id.clone(), install, now));
        HubRequestReply::Known { record }
    }
}
