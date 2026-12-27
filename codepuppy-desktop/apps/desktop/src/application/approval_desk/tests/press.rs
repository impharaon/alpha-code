//! What a press changed, in the real documents and beside the real journal: it stays when the engine took the answer,
//! and goes before its card does when nobody took one.

use std::sync::atomic::{AtomicBool, Ordering};

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_permissions::PolicyBasis;
use codepuppy_permissions::tool_policy::{ToolPolicyRecord, ToolPolicySelector, ToolPolicyState};
use codepuppy_storage::io::WriteHardening;

use super::*;

/// The rules of the tools as the engine's extension keeps them: one at most about a tool in a place.
#[derive(Default)]
pub(super) struct Tools(pub(super) Mutex<Vec<(ToolRulePlace, ToolPolicyRecord)>>);

impl ToolRules for Tools {
    fn rule(
        &self,
        place: &ToolRulePlace,
        about: &ToolPolicySelector,
    ) -> Result<Option<ToolPolicyRecord>, StorageFailure> {
        let rules = lock(&self.0);
        Ok(rules.iter().find(|(at, rule)| at == place && rule.selector() == about).map(|(_, rule)| rule.clone()))
    }

    fn set(
        &self,
        place: &ToolRulePlace,
        about: &ToolPolicySelector,
        rule: Option<&ToolPolicyRecord>,
        _: bool,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let mut rules = lock(&self.0);
        rules.retain(|(at, rule)| at != place || rule.selector() != about);
        rules.extend(rule.map(|rule| (place.clone(), rule.clone())));
        Ok(())
    }
}

/// A disk that refuses what is written, or takes it without anybody being able to tell, until it is well again.
#[derive(Default)]
pub(super) struct Disk {
    is_full: AtomicBool,
    is_unseen: AtomicBool,
    hidden: Mutex<Vec<PathBuf>>,
}

impl WriteHardening for Disk {
    fn restrict_to_owner(&self, _: &Path) -> std::io::Result<()> {
        if self.is_full.load(Ordering::SeqCst) { Err(std::io::ErrorKind::PermissionDenied.into()) } else { Ok(()) }
    }

    fn sync_directory(&self, folder: &Path) -> std::io::Result<()> {
        if !self.is_unseen.load(Ordering::SeqCst) {
            return Ok(());
        }
        may("000", folder);
        lock(&self.hidden).push(folder.to_path_buf());
        Err(std::io::ErrorKind::Other.into())
    }
}

impl Disk {
    pub(super) fn fills(&self) {
        self.is_full.store(true, Ordering::SeqCst);
    }

    pub(super) fn recovers(&self) {
        self.is_full.store(false, Ordering::SeqCst);
        self.is_unseen.store(false, Ordering::SeqCst);
        lock(&self.hidden).drain(..).for_each(|folder| may("700", &folder));
    }
}

pub(super) fn may(mode: &str, path: &Path) {
    run_tool("/bin/chmod", &[mode, &path.to_string_lossy()], &std::env::temp_dir());
}

/// The documents and the journal of `root`, each on a disk of its own.
pub(super) fn stores_of(root: &TestRoot) -> ((PolicyJsonStores, Arc<Disk>), (ApprovalDecisionJournalStore, Arc<Disk>)) {
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.path.clone()).unwrap() };
    let layout = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap().layout;
    let (rules, journal) = (Arc::<Disk>::default(), Arc::<Disk>::default());
    let documents = PolicyJsonStores::new(&layout, Arc::<Disk>::clone(&rules));
    let decisions = ApprovalDecisionJournalStore::new(&layout, Arc::<Disk>::clone(&journal));
    ((documents, rules), (decisions, journal))
}

fn origin() -> ApprovalOrigin {
    ApprovalOrigin {
        project: ProjectId::new("prj_1").unwrap(),
        workspace: WorkspaceId::new("wsp_1").unwrap(),
        directory: CanonicalDirectory::new("/work/repo").unwrap(),
        engines: Some(ProjectId::new("eng_1").unwrap()),
    }
}

fn always() -> ApprovalChoice {
    ApprovalChoice::Always { project: origin().project, workspace_key: "wsp_1".to_owned() }
}

const TOOL: &str = "mcp:github:create_issue";

fn digest() -> String {
    format!("sha256:{}", "b".repeat(64))
}

fn about(state: ToolPolicyState) -> ToolPolicyRecord {
    let digest = (state == ToolPolicyState::Enabled).then(digest);
    ToolPolicyRecord::new(ToolPolicySelector::Tool { canonical: TOOL.to_owned() }, state, digest).unwrap()
}

/// A desk with what it reads and writes, and the engine behind it.
struct World {
    policy: PolicyJsonStores,
    rules: Arc<Disk>,
    journal: Arc<Disk>,
    tools: Tools,
    clock: ManualClock,
    replies: Arc<Replies>,
    desk: ApprovalDesk,
    _root: TestRoot,
}

impl World {
    fn new(tag: &str) -> Self {
        let root = TestRoot::new(tag);
        let ((policy, rules), (decisions, journal)) = stores_of(&root);
        Self {
            policy,
            rules,
            journal,
            tools: Tools::default(),
            clock: ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)),
            replies: Arc::default(),
            desk: ApprovalDesk::new(host_fence(), Some(decisions)),
            _root: root,
        }
    }

    fn asks(&mut self, id: &str, facts: ApprovalFacts, remember: Option<RememberBasis>) -> PresentedApproval {
        let request = ApprovalRequestId::new(id).unwrap();
        self.desk.ask(request.clone(), session("ses_a"), facts, id.to_owned(), host_fence(), &self.clock).unwrap();
        self.desk.bind_origin(&request, Some(origin()));
        self.desk.bind_remember(&request, remember);
        self.desk.get(&request).unwrap().presented()
    }

    /// The engine asks about a tool that needs the word of the user.
    fn asks_tool(&mut self, id: &str) -> PresentedApproval {
        let facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new(TOOL).unwrap(),
            origin: ToolOrigin::Mcp,
            namespace: Some(String::from("github")),
            action: ApprovalAction::Tool,
            normalized_resources: vec![String::from("call:1")],
            binding_evidence_digest: Some(Sha256Digest::parse_prefixed(&digest()).unwrap()),
            workspace_directory: Some(origin().directory),
            target_identity: None,
        };
        let policy = Some(PolicyBasis {
            by_policy: true,
            canonical: Some(TOOL.to_owned()),
            binding_digest: Some(digest()),
            directory: Some(String::from("/work/repo")),
        });
        let basis = RememberBasis { action: TOOL.to_owned(), save: Vec::new(), policy, access: None };
        self.asks(id, facts, Some(basis))
    }

    fn asks_command(&mut self, id: &str) -> PresentedApproval {
        let facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::shell").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Shell { program: "cargo".to_owned() },
            normalized_resources: vec!["cargo check".to_owned()],
            binding_evidence_digest: None,
            workspace_directory: Some(origin().directory),
            target_identity: None,
        };
        self.asks(id, facts, None)
    }

    fn with<T>(&mut self, work: impl FnOnce(&mut ApprovalDesk, &DecisionStores<'_>, &ManualClock) -> T) -> T {
        let port: Arc<dyn ApprovalReplyPort> = Arc::<Replies>::clone(&self.replies);
        let stores = DecisionStores {
            policy: &self.policy,
            tools: Some(&self.tools),
            replies: Some(&port),
            directory: &crate::composition::local::LocalDirectoryApprovals { stores: &self.policy, account: None },
            protected: &ProtectedRoots::default(),
        };
        work(&mut self.desk, &stores, &self.clock)
    }

    fn press(&mut self, card: &PresentedApproval, choice: ApprovalChoice) -> Result<bool, ApprovalError> {
        let context = DecisionContext { account: None };
        self.with(|desk, stores, clock| desk.decide(card, choice, &context, stores, clock, &*IDS))
            .map(|receipt| receipt.is_some())
    }

    /// What every job of the decision lane ends with.
    fn settles(&mut self) -> bool {
        self.with(|desk, stores, _| desk.settle_ended(stores))
    }

    /// The engine says nothing to the answer `choice`, and then that nobody waits any more.
    fn loses(&mut self, card: &PresentedApproval, choice: ApprovalChoice) {
        self.replies.is_silent.store(true, Ordering::SeqCst);
        assert_eq!(self.press(card, choice), Err(PermissionsError::ReplyUnconfirmed.into()));
        assert_eq!(self.desk.pending().len(), 1, "the answer can be given again");
        self.replies.is_silent.store(false, Ordering::SeqCst);
        self.desk.settled_by_engine(&card.request, None);
        assert_eq!((self.settles(), self.desk.pending()), (false, &[][..]), "nobody knows yet whether it took it");
        assert!(!self.desk.look_up_answers(|_| None));
    }

    fn tool_rules(&self) -> Vec<ToolPolicyRecord> {
        lock(&self.tools.0).iter().map(|(_, rule)| rule.clone()).collect()
    }

    /// The commands that run in the project without a question.
    fn commands(&self) -> Vec<String> {
        let scope = ApprovalScope::Project { project_id: origin().project, workspace_key: "wsp_1".to_owned() };
        let partitions = partitions_of(&scope, None, origin().engines);
        let rules = self.policy.rules().unwrap();
        rules.grants_in(&partitions).into_iter().map(|grant| grant.resource.clone()).collect()
    }
}

/// The user had switched the tool off. Allowed for good on a card, it is on only once the engine took that answer.
#[test]
fn a_tool_goes_by_the_rule_it_had_when_nobody_took_the_answer() {
    let mut world = World::new("press-tool");
    let (off, on) = (about(ToolPolicyState::Disabled), about(ToolPolicyState::Enabled));
    let place = ToolRulePlace { directory: Some(origin().directory), is_everywhere: false };
    world.tools.set(&place, off.selector(), Some(&off), false).unwrap();

    let card = world.asks_tool("per_cancelled");
    *lock(&world.replies.refusal) = Some(PermissionsError::UnknownRequest);
    assert_eq!(world.press(&card, always()), Err(PermissionsError::UnknownRequest.into()));
    assert_eq!((world.tool_rules(), world.desk.pending().len()), (vec![off.clone()], 0));
    *lock(&world.replies.refusal) = None;

    for (id, was_carried_out, then) in [("per_unanswered", false, &off), ("per_carried_out", true, &on)] {
        let card = world.asks_tool(id);
        world.loses(&card, always());
        assert_eq!(world.tool_rules(), std::slice::from_ref(&on), "{id}: as the user pressed");
        assert!(world.desk.look_up_answers(|asked| (asked.request == card.request).then_some(was_carried_out)));
        assert_eq!((world.settles(), world.tool_rules()), (!was_carried_out, vec![then.clone()]), "{id}");
    }
}

/// A rule is there only after the journal has the decision, and it goes before its card does.
#[test]
fn a_command_allowed_for_good_is_asked_about_again_when_nobody_took_the_answer() {
    let mut world = World::new("press-command");
    let failed = || Err(PermissionsError::SaveFailed.into());
    let card = world.asks_command("per_unwritten");
    world.journal.fills();
    assert_eq!((world.press(&card, always()), world.commands()), (failed(), Vec::new()));
    // The engine refuses it at its deadline.
    world.desk.settled_by_engine(&card.request, None);
    assert_eq!((world.settles(), world.desk.pending()), (false, &[][..]));
    world.journal.recovers();

    // The disk took the rule, says nothing of it and gives nothing back: the card stays until it is gone.
    let card = world.asks_command("per_unseen");
    world.rules.is_unseen.store(true, Ordering::SeqCst);
    assert_eq!(world.press(&card, always()), failed());
    world.desk.settled_by_engine(&card.request, None);
    assert_eq!((world.settles(), world.desk.pending().len()), (false, 1));
    assert_eq!(world.press(&card, always()), Err(PermissionsError::ReplyRefused.into()));
    world.rules.recovers();
    assert_eq!(world.commands(), ["cargo check"], "it is there");
    assert_eq!((world.settles(), world.commands(), world.desk.pending()), (true, Vec::new(), &[][..]));
    assert_eq!(world.desk.journaled(&card.request), None);
    assert_eq!(*lock(&world.replies.sent), Vec::<&str>::new(), "the engine heard of none of it");

    let card = world.asks_command("per_carried_out");
    world.loses(&card, always());
    assert!(world.desk.look_up_answers(|_| Some(true)));
    assert_eq!((world.settles(), world.commands()), (false, vec!["cargo check".to_owned()]));
}

/// The card says what is in force: a site is not before the journal has the decision, and the card can be answered again.
#[test]
fn a_site_is_in_force_only_when_its_card_says_so_and_what_failed_can_be_tried_again() {
    let root = TestRoot::new("press-site");
    let ((documents, sites), (decisions, journal)) = stores_of(&root);
    let egress = Egress::over(root, documents);
    let mut desk = ApprovalDesk::new(host_fence(), Some(decisions));
    desk.serve_egress(Arc::clone(&egress.desk));
    let everywhere = ApprovalChoice::AlwaysEverywhere;
    let waits_for = |desk: &mut ApprovalDesk, target: &EgressTarget| {
        let connection = egress.connect(target);
        egress.held(1);
        egress.follow(desk);
        (connection, desk.pending()[0].presented())
    };

    let target = to("api.example.com", 443);
    let (connection, card) = waits_for(&mut desk, &target);
    journal.fills();
    let failed = Err(PermissionsError::SaveFailed.into());
    assert_eq!(egress.answer(&mut desk, &card, everywhere.clone()), failed);
    assert!(asks(&egress.decide(&target)) && !connection.is_finished(), "nothing is in force yet");
    journal.recovers();
    assert!(egress.answer(&mut desk, &card, everywhere.clone()).unwrap().is_some());
    assert_eq!((connection.join().unwrap(), egress.decide(&target)), (ALLOWED, ALLOWED));

    // The disk took the site and says nothing of it. Refused then, it is not allowed by the next start either.
    let target = to("other.example.net", 443);
    let (connection, card) = waits_for(&mut desk, &target);
    sites.is_unseen.store(true, Ordering::SeqCst);
    assert_eq!(egress.answer(&mut desk, &card, everywhere), failed);
    sites.recovers();
    let kept = || egress.desk.documents.egress_sites().unwrap().sites().len();
    assert_eq!((kept(), egress.decide(&target) == ALLOWED), (2, false));
    assert_eq!(egress.answer(&mut desk, &card, ApprovalChoice::Deny), Ok(None));
    assert_eq!((kept(), connection.join().unwrap()), (1, REFUSED));
}
