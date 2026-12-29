//! The installs the assistant asks for in a chat, as the engine asks for them and the user allowed them. Who is asked
//! about one, how it goes on and what became of it is said by [`codepuppy_extensions::install_desk`] and
//! [`codepuppy_extensions::chat_install`].

use codepuppy_contracts::entities::SessionId;
use codepuppy_engine::sidecar_wire::{
    HubRequestQuery, HubRequestRecord, HubRequestReply, InstallSubjectScope, InstalledNow, InstalledPart,
};
use codepuppy_extensions::chat_install::{AllowedInstalls, AskedInstall, Goes, InstallCard, NoInstall};
use codepuppy_extensions::install_desk::{ChatAsk, ChatStep};

use super::*;

impl ExtensionsHost {
    /// The package that is installed as `id` for `project` or for all of them, in whichever version.
    fn installed_as(&self, id: &PackageId, project: Option<&CanonicalDirectory>) -> Option<&LedgerPackage> {
        let is_it = |row: &&LedgerPackage| row.key.id == *id && row.project_path.as_ref() == project;
        self.committed.packages.iter().find(is_it)
    }

    /// What an install of `asked` would be of now, for the project at `project` or for all of them.
    fn asked_package(
        &self,
        asked: &AskedInstall<'_>,
        project: Option<&CanonicalDirectory>,
    ) -> Result<ChatPackage, NoInstall> {
        let installed = |id: &PackageId| {
            let package = self.installed_as(id, project).and_then(|row| self.runtime_package(&row.key));
            package.map(|package| package.entries.iter().map(|entry| entry.entry.clone()).collect()).unwrap_or_default()
        };
        asked.package(&self.shelf, self.committed.others(), installed, &|content| parse_jsonc(content).ok())
    }

    /// What the card of the install `request` is about says, for `project` or for all of them, and what allowing it
    /// agrees to. `None` for one that would be of nothing: nobody can agree to it.
    pub fn install_card(
        &self,
        request: &HubInstallSubjectRequest,
        project: Option<(ProjectId, CanonicalDirectory)>,
        language: &str,
    ) -> Option<InstallCard> {
        let package = self.asked_package(&request.asked(), project.as_ref().map(|(_, folder)| folder)).ok()?;
        Some(InstallCard::of(&package.definition, package.plan(language), project))
    }

    /// What an install would be of now, for the card the engine asks with.
    pub fn hub_install_subject(&self, request: &HubInstallSubjectRequest, language: &str) -> HubInstallSubjectReply {
        let folder = request.directory.as_ref().filter(|_| request.scope == Some(InstallSubjectScope::ThisProject));
        let project = folder.and_then(|folder| CanonicalDirectory::new(folder.clone()).ok());
        self.asked_package(&request.asked(), project.as_ref()).map_or_else(
            |nothing| HubInstallSubjectReply::failed(nothing.failure.into()),
            |package| HubInstallSubjectReply::shown(package.plan(language), &package.definition.digest),
        )
    }

    /// Takes on the install an engine of `account` asks for in a chat. One the user allowed on its card, which `allowed`
    /// knows, goes on without another question, and its files are fetched next ([`Self::take_agreed`]). Any other waits
    /// for the user on the page. What became of it is told by [`Self::hub_request`].
    pub fn request_from_chat(
        &mut self,
        request: &HubInstallRequest,
        account: AccountEpoch,
        allowed: &Mutex<AllowedInstalls>,
        language: &str,
    ) -> Result<(), HubInstallRefusal> {
        if !self.installs.is_here(account) {
            return Err(HubInstallRefusal::Unavailable);
        }
        let project = request.project()?;
        if let Some(is_the_same) = self.chat_installs.is_known(&request.request_id, account, request) {
            return if is_the_same { Ok(()) } else { Err(HubInstallRefusal::Invalid) };
        }
        let asked = request.asked();
        let is_due = asked.is_due(&self.searches);
        let (name, goes) = match is_due.and_then(|()| self.asked_package(&asked, project.as_ref())) {
            Ok(package) => {
                let name = package.definition.text(language).name.clone();
                (name, self.begin_from_chat(package, request, project, account, allowed))
            }
            Err(NoInstall { failure, detail }) => (asked.name(), Goes::Nowhere(failure, detail)),
        };
        let install = ChatInstall { asked: request.clone(), name, goes };
        self.chat_installs.remember(request.request_id.clone(), account, install);
        Ok(())
    }

    fn begin_from_chat(
        &mut self,
        package: ChatPackage,
        request: &HubInstallRequest,
        project: Option<CanonicalDirectory>,
        account: AccountEpoch,
        allowed: &Mutex<AllowedInstalls>,
    ) -> Goes<CustomizationError> {
        let definition = &package.definition;
        let subject = InstallSubject::of(definition, project.as_ref());
        // The card was for this one, whatever comes of it.
        let session = SessionId::new(request.session_id.clone()).ok();
        let agreed = session.and_then(|session| lock(allowed).take(&session, account, &subject));
        if !subject.was_shown(request.shown.as_deref()) {
            return Goes::failed(&CustomizationError::ConsentChanged);
        }
        self.settle(self.last_seen).ok();
        let ask = ChatAsk {
            request: request.request_id.clone(),
            subject,
            account,
            decision: self.decide(definition, project.as_ref(), InstallConsent::None, false),
            runs_code: definition.host_code,
            allowed: agreed
                .and_then(|scope| LedgerScope::of(scope, project))
                .map(|scope| PendingConsent::of(package.clone(), scope)),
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

    /// The installs the user allowed in chats whose files are still to be fetched, once.
    pub fn take_agreed(&mut self) -> Vec<PackageFetch> {
        std::mem::take(&mut self.agreed)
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
