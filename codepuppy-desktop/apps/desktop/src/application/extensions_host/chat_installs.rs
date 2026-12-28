//! The installs the assistant asks for in a chat: what the card of one says, how one goes on, and what became of it
//! for the tool that waits. The user is asked about such an install once, on that card. The page of the extensions asks
//! only about what no card says: that a package runs code of its own, and an install nobody allowed on a card.

use codepuppy_contracts::entities::SessionId;
use codepuppy_engine::sidecar_wire::{HubRequestQuery, HubRequestRecord, HubRequestReply, InstalledPart};
use codepuppy_extensions::assistant::InstallPlan;
use codepuppy_extensions::chat_install::{AllowedInstalls, Became, ChatInstallFailure, InChat, InstallCard};

use super::*;

/// An install a chat asked for, with what the package is called and how it goes.
#[derive(Debug)]
pub(super) struct ChatInstall {
    asked: HubInstallRequest,
    name: String,
    goes: Goes,
}

#[derive(Debug)]
enum Goes {
    /// It came to nothing before anything of it was fetched, for this reason in the words of the log.
    Nowhere(ChatInstallFailure, String),
    /// It was installed before anybody asked.
    WasThere(InstallSubject),
    OnItsWay(InstallSubject, AwaitedInstall),
    /// The page asks the user about it.
    Asks(InstallSubject, AwaitedInstall),
}

fn why(error: &CustomizationError) -> ChatInstallFailure {
    match error {
        CustomizationError::NotOffered | CustomizationError::Withdrawn => ChatInstallFailure::UnknownId,
        CustomizationError::ConsentChanged | CustomizationError::WrongContent | CustomizationError::WrongSize => {
            ChatInstallFailure::SourceChanged
        }
        CustomizationError::Unreachable(_) | CustomizationError::Answered(_) | CustomizationError::AddressRefused => {
            ChatInstallFailure::SourceUnreachable
        }
        _ => ChatInstallFailure::TransactionFailed,
    }
}

impl Goes {
    fn failed(error: &CustomizationError) -> Self {
        Self::Nowhere(why(error), error.to_string())
    }

    /// What became of it, and why nothing did in the words of the log.
    fn became(&self) -> (Became, Option<String>) {
        let (end, asks) = match self {
            Self::Nowhere(failure, detail) => return (Became::Failed(*failure), Some(detail.clone())),
            Self::WasThere(_) => return (Became::Installed, None),
            Self::OnItsWay(_, install) => (install.end(), false),
            Self::Asks(_, install) => (install.end(), true),
        };
        match end {
            Some(InstallEnd::Installed) => (Became::Installed, None),
            Some(InstallEnd::Failed(error)) => (Became::Failed(why(&error)), Some(error.to_string())),
            None if asks => (Became::AsksOnPage, None),
            None => (Became::OnItsWay, None),
            Some(InstallEnd::Dropped) if asks => (Became::Declined, None),
            Some(InstallEnd::Dropped) => (Became::Failed(ChatInstallFailure::TransactionFailed), None),
        }
    }

    const fn subject(&self) -> Option<&InstallSubject> {
        match self {
            Self::Nowhere(..) => None,
            Self::WasThere(subject) | Self::OnItsWay(subject, _) | Self::Asks(subject, _) => Some(subject),
        }
    }
}

/// Where an install agreed to for `scope` goes, whose project is the folder `project`. `None` where they are not of one
/// kind.
fn place(scope: InstallScope, project: Option<CanonicalDirectory>) -> Option<LedgerScope> {
    match (scope, project) {
        (InstallScope::Global, None) => Some(LedgerScope::Global),
        (InstallScope::Project { project_id }, Some(path)) => Some(LedgerScope::Project { project: project_id, path }),
        (InstallScope::Global, Some(_)) | (InstallScope::Project { .. }, None) => None,
    }
}

impl ExtensionsHost {
    /// The package `id` as the catalog offers it now, or why nobody can say what an install of it would be of.
    fn offer_for_chat(&self, id: &str) -> Result<Offer, ChatInstallFailure> {
        if !self.shelf.has_catalog() {
            return Err(ChatInstallFailure::SourceUnreachable);
        }
        let is_whole = |offer: &Offer| {
            let definition = &offer.package.definition;
            !self.shelf.is_denied(definition) && definition.check_names().is_ok()
        };
        self.shelf.offer(id).filter(is_whole).ok_or(ChatInstallFailure::UnknownId)
    }

    /// What the card of an install of `id` says, for `project` or for all of them, and what allowing it agrees to. `None`
    /// for one the catalog does not offer: nobody can agree to it.
    pub fn install_card(
        &self,
        id: &str,
        project: Option<(ProjectId, CanonicalDirectory)>,
        language: &str,
    ) -> Option<InstallCard> {
        let offer = self.offer_for_chat(id).ok()?;
        let (scope, project) = match project {
            None => (InstallScope::Global, None),
            Some((project_id, folder)) => (InstallScope::Project { project_id }, Some(folder)),
        };
        let subject = subject_of(&offer.package.definition, project.as_ref());
        Some(InstallCard { subject, scope, plan: InstallPlan::of(&offer.package, language) })
    }

    /// What an install would be of, for the card the engine asks with. It is of what the catalog offers now.
    pub fn hub_install_subject(&self, request: &HubInstallSubjectRequest, language: &str) -> HubInstallSubjectReply {
        // A plugin made in a chat has to be packaged first, which this app does not do.
        let InstallSubjectRef::Reference(id) = &request.subject else {
            return HubInstallSubjectReply::failed(InstallSubjectFailure::Unavailable);
        };
        match self.offer_for_chat(id) {
            Ok(Offer { package, .. }) => {
                HubInstallSubjectReply::shown(InstallPlan::of(&package, language), &package.definition.digest)
            }
            Err(ChatInstallFailure::UnknownId) => HubInstallSubjectReply::failed(InstallSubjectFailure::UnknownEntry),
            Err(_) => HubInstallSubjectReply::failed(InstallSubjectFailure::Unavailable),
        }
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
        if self.install_account.standing(account) == AccountStanding::Gone {
            return Err(HubInstallRefusal::Unavailable);
        }
        // A plugin made in a chat has to be packaged first, which this app does not do.
        let HubInstallRef::Id { id } = &request.subject else { return Err(HubInstallRefusal::Unavailable) };
        let project = match request.scope {
            InstallSubjectScope::AllProjects => None,
            InstallSubjectScope::ThisProject => {
                let directory = CanonicalDirectory::new(request.directory.clone());
                Some(directory.map_err(|_| HubInstallRefusal::Invalid)?)
            }
        };
        if let Some(known) = self.chat_installs.of(&request.request_id, account) {
            return if known.asked == *request { Ok(()) } else { Err(HubInstallRefusal::Invalid) };
        }
        let (name, goes) = match self.offer_for_chat(id) {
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
    ) -> Goes {
        let definition = Arc::new(offer.package.definition.clone());
        let (subject, digest) = (subject_of(&definition, project.as_ref()), definition.digest);
        // The card was for this one, whatever comes of it.
        let session = SessionId::new(request.session_id.clone()).ok();
        let agreed = session.and_then(|session| lock(allowed).take(&session, account, &subject));
        let is_it = |shown: &String| *shown == digest.to_hex() || *shown == digest.to_prefixed();
        if !request.shown.as_ref().is_none_or(is_it) {
            return Goes::failed(&CustomizationError::ConsentChanged);
        }
        self.settle(self.last_seen).ok();
        match self.decide(&definition, project.as_ref(), InstallConsent::None, false) {
            InstallDecision::IsThere => return Goes::WasThere(subject),
            InstallDecision::Unpublished => return Goes::failed(&CustomizationError::SnapshotUnpublished),
            _ => {}
        }
        if let Some(install) = self.on_its_way(&subject, account) {
            return Goes::OnItsWay(subject, install);
        }
        // Its card says nothing of code of its own.
        let scope = agreed.filter(|_| !definition.host_code).and_then(|scope| place(scope, project));
        let Some(scope) = scope else { return self.ask_on_page(offer, &request.request_id, subject, account) };
        let answer = self.take_question(&subject, account);
        let install = answer.awaited();
        let source = PackageSource::Catalog(offer);
        let agreed = PendingConsent { definition, notices: Vec::new(), scope, source, account, answer };
        match self.go_on(agreed, InstallConsent::Package, account) {
            Ok(InstallStep::Fetch(fetch)) => self.agreed.push(*fetch),
            Ok(_) => {}
            Err(error) => return Goes::failed(&error),
        }
        Goes::OnItsWay(subject, install)
    }

    /// Has the page ask the user about it, once for everybody who wants the same.
    fn ask_on_page(&mut self, offer: Offer, request: &str, subject: InstallSubject, account: AccountEpoch) -> Goes {
        let accounts = &self.install_account;
        let same = |owner, held: &InstallSubject| {
            accounts.relation(account, &subject, owner, held) == InstallRelation::SameInstall
        };
        let mut in_chats = self.requested.iter().filter(|asked| same(asked.account, &asked.subject));
        let mut on_page = self.consents.values().filter(|asked| same(asked.account, &asked.subject()));
        let asked = in_chats.next().map(|asked| &asked.answer).or_else(|| on_page.next().map(|asked| &asked.answer));
        if let Some(asked) = asked.map(InstallAnswer::awaited) {
            return Goes::Asks(subject, asked);
        }
        let answer = InstallAnswer::default();
        let asked = answer.awaited();
        let of = subject.clone();
        self.requested.push(RequestedInstall { request: request.to_owned(), offer, subject: of, account, answer });
        Goes::Asks(subject, asked)
    }

    /// The installs the user allowed in chats whose files are still to be fetched, once.
    pub fn take_agreed(&mut self) -> Vec<PackageFetch> {
        std::mem::take(&mut self.agreed)
    }

    /// What became of the install an engine of `account` asked for under the name in `query`.
    pub fn hub_request(&self, query: &HubRequestQuery, account: AccountEpoch) -> HubRequestReply {
        let install = self.chat_installs.of(&query.request_id, account);
        HubRequestReply::Known { record: install.map(|install| self.record_of(&query.request_id, install)) }
    }

    fn record_of(&self, request: &str, ChatInstall { name, goes, .. }: &ChatInstall) -> HubRequestRecord {
        let record = HubRequestRecord::submitted(request.to_owned(), name.clone());
        let (became, detail) = goes.became();
        match (became.failure(), goes.subject()) {
            (Some(failure), _) => record.failed(failure, detail.unwrap_or_else(|| "nothing was installed".to_owned())),
            (None, Some(subject)) if became == Became::Installed => {
                record.installed(&subject.id, self.parts_of(subject), matches!(goes, Goes::WasThere(_)))
            }
            (None, _) => record,
        }
    }

    /// What this run knows of the installs the chats of whoever is here asked for, by the name of each.
    pub(super) fn in_chats(&self) -> BTreeMap<String, InChat> {
        let is_here = |account| self.install_account.standing(account) == AccountStanding::Current;
        let view = |ChatInstall { goes, .. }: &ChatInstall| InChat {
            became: goes.became().0,
            package: goes.subject().map(|subject| subject.id.clone()),
        };
        self.chat_installs.asked(is_here).map(|(request, install)| (request.to_owned(), view(install))).collect()
    }

    /// The parts of the installed `subject` the engine has a name for.
    fn parts_of(&self, subject: &InstallSubject) -> Vec<InstalledPart> {
        let is_it = |row: &&LedgerPackage| row.key.id == subject.id && row.project_path == subject.project;
        let row = self.committed.packages.iter().find(is_it);
        let runtime = row.and_then(|row| self.committed.runtime(&row.key));
        let parts = runtime.into_iter().flat_map(|runtime| &runtime.entries).filter_map(|entry| {
            let text = |field: &str| entry.entry.get(field).and_then(Value::as_str);
            Some(InstalledPart {
                kind: LedgerComponentKind::of_word(text("kind")?)?.word(),
                host_name: entry.host_name.clone()?,
                source_name: text("sourceName")?.to_owned(),
            })
        });
        parts.collect()
    }
}
