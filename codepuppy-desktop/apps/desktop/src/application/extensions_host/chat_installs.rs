//! The installs the assistant asks for in a chat, as the engine asks for them and the user allowed them. Who is asked
//! about one, how it goes on and what became of it is said by [`codepuppy_extensions::install_desk`] and
//! [`codepuppy_extensions::chat_install`].

use codepuppy_contracts::entities::SessionId;
use codepuppy_engine::sidecar_wire::{HubRequestQuery, HubRequestRecord, HubRequestReply, InstalledPart};
use codepuppy_extensions::assistant::InstallPlan;
use codepuppy_extensions::chat_install::{AllowedInstalls, Goes, InstallCard};
use codepuppy_extensions::install_desk::{ChatAsk, ChatStep};

use super::*;

impl ExtensionsHost {
    /// What the card of an install of `id` says, for `project` or for all of them, and what allowing it agrees to. `None`
    /// for one the catalog does not offer: nobody can agree to it.
    pub fn install_card(
        &self,
        id: &str,
        project: Option<(ProjectId, CanonicalDirectory)>,
        language: &str,
    ) -> Option<InstallCard> {
        let offer = self.shelf.offer_in_chat(id).ok()?;
        Some(InstallCard::of(&offer.package, project, language))
    }

    /// What an install would be of, for the card the engine asks with. It is of what the catalog offers now.
    pub fn hub_install_subject(&self, request: &HubInstallSubjectRequest, language: &str) -> HubInstallSubjectReply {
        // A plugin made in a chat has to be packaged first, which this app does not do.
        let InstallSubjectRef::Reference(id) = &request.subject else {
            return HubInstallSubjectReply::failed(InstallSubjectFailure::Unavailable);
        };
        self.shelf.offer_in_chat(id).map_or_else(
            |failure| HubInstallSubjectReply::failed(failure.into()),
            |Offer { package, .. }| {
                HubInstallSubjectReply::shown(InstallPlan::of(&package, language), &package.definition.digest)
            },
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
        // A plugin made in a chat has to be packaged first, which this app does not do.
        let (true, HubInstallRef::Id { id }) = (self.installs.is_here(account), &request.subject) else {
            return Err(HubInstallRefusal::Unavailable);
        };
        let project = request.project()?;
        if let Some(is_the_same) = self.chat_installs.is_known(&request.request_id, account, request) {
            return if is_the_same { Ok(()) } else { Err(HubInstallRefusal::Invalid) };
        }
        let (name, goes) = match self.shelf.offer_in_chat(id) {
            Ok(offer) => {
                let name = offer.package.definition.text(language).name.clone();
                (name, self.begin_from_chat(offer, request, project, account, allowed))
            }
            Err(failure) => (id.clone(), Goes::Nowhere(failure, CustomizationError::NotOffered.to_string())),
        };
        let install = ChatInstall { asked: request.clone(), name, goes };
        self.chat_installs.remember(request.request_id.clone(), account, install);
        Ok(())
    }

    fn begin_from_chat(
        &mut self,
        offer: Offer,
        request: &HubInstallRequest,
        project: Option<CanonicalDirectory>,
        account: AccountEpoch,
        allowed: &Mutex<AllowedInstalls>,
    ) -> Goes<CustomizationError> {
        let definition = Arc::new(offer.package.definition.clone());
        let subject = InstallSubject::of(&definition, project.as_ref());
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
            decision: self.decide(&definition, project.as_ref(), InstallConsent::None, false),
            runs_code: definition.host_code,
            allowed: agreed.and_then(|scope| LedgerScope::of(scope, project)).map(|scope| {
                let source = PackageSource::Catalog(offer.clone());
                PendingConsent { definition, fields: Vec::new(), notices: Vec::new(), scope, source }
            }),
            of: offer,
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
        let parts = |subject: &InstallSubject| {
            let is_it = |row: &&LedgerPackage| row.key.id == subject.id && row.project_path == subject.project;
            let row = self.committed.packages.iter().find(is_it);
            let package = row.and_then(|row| self.runtime_package(&row.key));
            package.map(InstalledPart::all_of).unwrap_or_default()
        };
        let install = self.chat_installs.of(&query.request_id, account);
        let record = install.map(|install| HubRequestRecord::of(query.request_id.clone(), install, parts));
        HubRequestReply::Known { record }
    }
}
