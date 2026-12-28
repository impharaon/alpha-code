//! Which tools and shells of an engine run now, and whether the connections they open need a question.
//!
//! A connection does not say who opened it. So nobody is asked about it only while everything that runs goes back
//! to a step whose tier does not ask (`pass` of `network-egress-approval.ts`): with one other at work, or as long
//! as it is not known what runs or what it goes back to, the user decides about each site.

use std::collections::{BTreeMap, VecDeque};

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId};
use codepuppy_contracts::permissions::{PermissionTier, READONLY_AGENT};

use crate::egress_documents::{EgressPassBasis, EgressPassSession, EgressPassTier, EgressSessionRef};
use crate::unfence::{EngineSessions, WorkOrigin};

/// What runs: one call of a tool, or one shell that outlives its call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkKind {
    Tool {
        invocation: String,
        /// The step that makes the call.
        message: MessageId,
        call: String,
        tool: String,
    },
    Shell(String),
}

/// One thing that runs for a session and may connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningWork {
    pub kind: WorkKind,
    pub session: EgressSessionRef,
    /// `None` where the engine did not say what it goes back to.
    pub origin: Option<WorkOrigin>,
}

impl RunningWork {
    pub const fn new(kind: WorkKind, session: EgressSessionRef) -> Self {
        Self { kind, session, origin: None }
    }

    pub const fn session(&self) -> &EgressSessionRef {
        &self.session
    }

    /// The shell it is, unless it is a tool.
    pub fn shell(&self) -> Option<&str> {
        match &self.kind {
            WorkKind::Tool { .. } => None,
            WorkKind::Shell(shell) => Some(shell),
        }
    }

    /// Tells it from everything else that runs.
    pub fn key(&self) -> (bool, &str) {
        match &self.kind {
            WorkKind::Tool { invocation, .. } => (false, invocation),
            WorkKind::Shell(shell) => (true, shell),
        }
    }
}

/// What the engine's extension reports, one after the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkReport {
    /// It begins. It waits until this was taken.
    Began(RunningWork),
    Ended(RunningWork),
    /// Everything that runs, and nothing else does.
    All(Vec<RunningWork>),
}

impl WorkReport {
    /// What is said to run.
    pub fn running(&self) -> &[RunningWork] {
        match self {
            Self::Began(work) => std::slice::from_ref(work),
            Self::Ended(_) => &[],
            Self::All(all) => all,
        }
    }

    /// The same without the shells that `is_over` is true of: they ended before the report was sent.
    #[must_use]
    pub fn without(self, is_over: impl Fn(&RunningWork) -> bool) -> Self {
        match self {
            Self::Began(work) if is_over(&work) => Self::Ended(work),
            Self::Began(_) | Self::Ended(_) => self,
            Self::All(all) => Self::All(all.into_iter().filter(|work| !is_over(work)).collect()),
        }
    }

    /// The same with what `origin` finds that each thing it says is running goes back to.
    #[must_use]
    pub fn traced(self, origin: impl Fn(&RunningWork) -> Option<WorkOrigin>) -> Self {
        let traced = |work: RunningWork| RunningWork { origin: origin(&work), ..work };
        match self {
            Self::Began(work) => Self::Began(traced(work)),
            Self::Ended(_) => self,
            Self::All(all) => Self::All(all.into_iter().map(traced).collect()),
        }
    }
}

/// What runs in the engine of one generation, as far as its extension said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineWork {
    running: BTreeMap<(bool, String), BTreeMap<CanonicalDirectory, RunningWork>>,
    ended_shells: VecDeque<(CanonicalDirectory, String)>,
    seq: u64,
    /// Every report since the last whole one was heard.
    is_known: bool,
    /// Counts the changes, for the record of what passed.
    revision: u64,
}

impl EngineWork {
    /// Takes report `seq` of the engine `generation`. `false` when one before it is missing or it speaks of
    /// another engine: what runs is not known then, until the extension says everything once more.
    pub fn take(&mut self, generation: u64, seq: u64, report: WorkReport) -> bool {
        let is_whole = matches!(report, WorkReport::All(_));
        let of_this = |work: &RunningWork| work.session().generation == generation;
        let speaks_of_this = match &report {
            WorkReport::Began(work) | WorkReport::Ended(work) => of_this(work),
            WorkReport::All(all) => all.iter().all(of_this),
        };
        if speaks_of_this && seq <= self.seq {
            // Heard already.
            return false;
        }
        self.revision += 1;
        if !speaks_of_this || (!is_whole && seq != self.seq + 1) {
            self.is_known = false;
            return false;
        }
        self.seq = seq;
        self.is_known |= is_whole;
        let report = report.traced(|work| self.origin_of(work).or_else(|| work.origin.clone()));
        match report {
            WorkReport::Began(work) => self.begin(work),
            WorkReport::Ended(work) => self.end(work),
            WorkReport::All(all) => {
                self.running.clear();
                all.into_iter().for_each(|work| self.begin(work));
            }
        }
        true
    }

    /// What `work` was found to go back to when it began. Later steps give their calls the same names again, so who
    /// looks once more may find another one.
    pub fn origin_of(&self, work: &RunningWork) -> Option<WorkOrigin> {
        self.running.get(&owned(work.key()))?.get(&work.session.directory)?.origin.clone()
    }

    pub fn running(&self) -> impl Iterator<Item = &RunningWork> {
        self.running.values().flat_map(BTreeMap::values)
    }

    /// The end of a shell at a location may have overtaken its beginning there, and a traced owner
    /// supersedes any untraced report from another location.
    fn begin(&mut self, work: RunningWork) {
        if work
            .shell()
            .is_some_and(|shell| self.ended_shells.contains(&(work.session.directory.clone(), shell.to_owned())))
        {
            return;
        }
        let at = self.running.entry(owned(work.key())).or_default();
        if work.origin.is_some() {
            at.clear();
        } else if at
            .values()
            .any(|running| running.origin.is_some() && running.session.directory != work.session.directory)
        {
            return;
        }
        at.insert(work.session.directory.clone(), work);
    }

    /// An end takes away only what runs under the same directory.
    fn end(&mut self, work: RunningWork) {
        let key = owned(work.key());
        if let Some(at) = self.running.get_mut(&key) {
            at.remove(&work.session.directory);
            if at.is_empty() {
                self.running.remove(&key);
            }
        }
        if let WorkKind::Shell(shell) = work.kind {
            self.ended_shells.push_front((work.session.directory, shell));
            self.ended_shells.truncate(1_000);
        }
    }

    /// Whether anything runs for `session` still, its subagents included.
    pub fn is_for(&self, session: &SessionId) -> bool {
        let goes_back = |origin: &WorkOrigin| origin.lineage.contains(session);
        self.running().any(|work| work.session.session == *session || work.origin.as_ref().is_some_and(goes_back))
    }

    /// Why connections nobody allowed pass now: everything that runs goes back to a step that works without asking.
    /// `None` when one asks, when what one goes back to is not known, and while nothing runs.
    pub fn basis_by_step(&self, sessions: &EngineSessions) -> Option<EgressPassBasis> {
        self.basis_of(|work| step_tier(sessions, work.origin.as_ref()?))
    }

    fn basis_of(&self, tier: impl Fn(&RunningWork) -> Option<PermissionTier>) -> Option<EgressPassBasis> {
        if !self.is_known {
            return None;
        }
        let mut sessions: Vec<EgressPassSession> = Vec::new();
        for work in self.running() {
            let tier = match tier(work)? {
                PermissionTier::Auto => EgressPassTier::Allow,
                PermissionTier::FullUnsandboxed => EgressPassTier::Unsandboxed,
                PermissionTier::ReadOnly | PermissionTier::Ask => return None,
            };
            let vouches = EgressPassSession { session: work.session.clone(), tier };
            if !sessions.contains(&vouches) {
                sessions.push(vouches);
            }
        }
        EgressPassBasis::new(sessions, self.revision)
    }
}

fn owned((is_shell, name): (bool, &str)) -> (bool, String) {
    (is_shell, name.to_owned())
}

const fn tier_rank(tier: PermissionTier) -> u8 {
    match tier {
        PermissionTier::ReadOnly => 0,
        PermissionTier::Ask => 1,
        PermissionTier::Auto => 2,
        PermissionTier::FullUnsandboxed => 3,
    }
}

const fn stricter_tier(left: PermissionTier, right: PermissionTier) -> PermissionTier {
    if tier_rank(left) <= tier_rank(right) { left } else { right }
}

/// Resolves the effective tier of `origin`: where the user message (`origin.prompt`) and the step's tier-bearing
/// agent (`origin.agent`) disagree, the stricter tier holds.
fn step_tier(sessions: &EngineSessions, origin: &WorkOrigin) -> Option<PermissionTier> {
    let tier = sessions.tier_of(origin)?;
    let Some(of_agent) = PermissionTier::named_by_agent(&origin.agent) else {
        return Some(tier);
    };
    let without_prompt = sessions.tier_of(&WorkOrigin { prompt: None, ..origin.clone() })?;
    let tier = stricter_tier(tier, without_prompt);
    let is_unattended =
        sessions.tier_of(&WorkOrigin { prompt: None, agent: READONLY_AGENT.to_owned(), ..origin.clone() })
            == Some(PermissionTier::Auto);
    Some(if is_unattended { tier } else { stricter_tier(tier, of_agent) })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::CanonicalDirectory;

    use super::*;

    fn session(id: &str, generation: u64) -> EgressSessionRef {
        let directory = CanonicalDirectory::new("/w").unwrap();
        EgressSessionRef { generation, session: SessionId::new(id).unwrap(), directory }
    }

    fn called(id: &str) -> WorkKind {
        let message = MessageId::new("msg_1").unwrap();
        WorkKind::Tool { invocation: id.to_owned(), message, call: "call_1".to_owned(), tool: "shell".to_owned() }
    }

    fn tool(id: &str, of: &str) -> RunningWork {
        RunningWork::new(called(id), session(of, 1))
    }

    fn shell(id: &str, of: &str) -> RunningWork {
        RunningWork::new(WorkKind::Shell(id.to_owned()), session(of, 1))
    }

    /// `ses_auto`, `ses_free` and `ses_ask` work in the tier of their name; nothing is known of any other.
    fn tiers(of: &SessionId) -> Option<PermissionTier> {
        match of.as_str() {
            "ses_auto" => Some(PermissionTier::Auto),
            "ses_free" => Some(PermissionTier::FullUnsandboxed),
            "ses_ask" => Some(PermissionTier::Ask),
            _ => None,
        }
    }

    fn passes(work: &EngineWork) -> bool {
        work.basis_of(|work| tiers(&work.session.session)).is_some()
    }

    #[test]
    fn connections_pass_while_everything_that_runs_is_of_a_chat_that_does_not_ask() {
        let mut work = EngineWork::default();
        assert!(work.take(1, 1, WorkReport::Began(tool("a", "ses_auto"))));
        assert!(!passes(&work), "nobody said yet what else runs");
        assert!(work.take(1, 2, WorkReport::All(vec![tool("a", "ses_auto")])) && passes(&work));
        assert!(work.take(1, 3, WorkReport::Began(tool("b", "ses_free"))) && passes(&work));
        for asks in ["ses_ask", "ses_unknown"] {
            let mut work = work.clone();
            assert!(work.take(1, 4, WorkReport::Began(tool("c", asks))) && !passes(&work), "{asks}");
            assert!(work.take(1, 5, WorkReport::Ended(tool("c", asks))) && passes(&work), "{asks}");
        }
        assert!(work.take(1, 4, WorkReport::All(Vec::new())) && !passes(&work), "nothing runs");
    }

    #[test]
    fn a_report_that_is_missing_leaves_it_unknown_what_runs_until_everything_is_said() {
        let mut work = EngineWork::default();
        assert!(work.take(1, 1, WorkReport::All(vec![tool("a", "ses_auto")])));
        assert!(!work.take(1, 1, WorkReport::All(Vec::new())) && passes(&work), "it was heard before");
        assert!(!work.take(1, 3, WorkReport::Began(tool("b", "ses_auto"))) && !passes(&work));
        assert!(work.take(1, 4, WorkReport::All(vec![tool("a", "ses_auto")])) && passes(&work));
        let other = RunningWork::new(called("c"), session("ses_auto", 2));
        assert!(!work.take(1, 5, WorkReport::All(vec![other])) && !passes(&work), "another engine");
    }

    /// Models give their calls the same names again: whoever looks later may find a newer step for an old command.
    #[test]
    fn a_command_keeps_the_step_it_was_found_with() {
        let chat = SessionId::new("ses_chat").unwrap();
        let mut sessions = EngineSessions::default();
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), None);
        sessions.prompted(&chat, Some(PermissionTier::Auto), None, None);
        let found = |agent: &str| {
            let origin =
                WorkOrigin { lineage: vec![chat.clone()], agent: agent.to_owned(), is_driven: true, prompt: None };
            RunningWork { origin: Some(origin), ..shell("sh_old", "ses_chat") }
        };
        let mut work = EngineWork::default();
        assert!(work.take(1, 1, WorkReport::All(vec![found("codepuppy-ask")])));
        for (seq, report) in [
            (2, WorkReport::All(vec![found("build")])),
            (3, WorkReport::Began(found("build"))),
            (4, WorkReport::All(vec![shell("sh_old", "ses_chat")])),
            (5, WorkReport::All(vec![found("build")])),
        ] {
            assert!(work.take(1, seq, report));
            assert_eq!(work.basis_by_step(&sessions), None, "report {seq}: its step asked");
        }
        assert!(work.take(1, 6, WorkReport::Ended(shell("sh_old", "ses_chat"))));
        assert_eq!(work.running().count(), 0);
    }

    /// `steps`, `sameRoot` and `mixedSessions` of the permission acceptance (EP-09): in one chat a step that asks and
    /// one that does not are at work at the same time, whichever of the two the user chose later.
    #[test]
    fn a_step_at_work_keeps_its_rules_for_connections_when_its_chat_gets_another_tier() {
        const ASKS: Option<&str> = Some("codepuppy-ask");
        let chat = SessionId::new("ses_chat").unwrap();
        // The call is named like the agent of the step it goes back to.
        let origin = |work: &RunningWork| {
            let (is_shell, agent) = work.key();
            let agent = if is_shell { "build" } else { agent };
            let lineage = vec![work.session.session.clone(), chat.clone()];
            (agent != "nobody").then(|| WorkOrigin { lineage, agent: agent.to_owned(), is_driven: true, prompt: None })
        };
        for ((first_tier, first), (then_tier, then)) in [
            ((PermissionTier::Ask, ASKS), (PermissionTier::Auto, None)),
            ((PermissionTier::Auto, None), (PermissionTier::Ask, ASKS)),
        ] {
            let mut sessions = EngineSessions::default();
            sessions.prompted(&chat, Some(first_tier), first, None);
            let mut work = EngineWork::default();
            let first = tool(first.unwrap_or("build"), "ses_chat");
            let is_free = work.take(1, 1, WorkReport::All(vec![first.clone()]).traced(origin))
                && work.basis_by_step(&sessions).is_some();
            assert_eq!(is_free, then == ASKS);
            let other = SessionId::new("ses_other").unwrap();
            assert_eq!((work.is_for(&chat), work.is_for(&other)), (true, false));
            // Submitted while the step runs, from another window.
            sessions.prompted(&chat, Some(then_tier), then, None);
            assert_eq!(work.basis_by_step(&sessions).is_some(), is_free, "it goes on as it began");
            let next = tool(then.unwrap_or("build"), "ses_child");
            assert!(work.take(1, 2, WorkReport::Began(next.clone()).traced(origin)));
            assert_eq!(work.basis_by_step(&sessions), None, "one of the two asks");
            assert!(work.take(1, 3, WorkReport::Ended(first)));
            assert_eq!(work.basis_by_step(&sessions).is_some(), !is_free, "the next one has the new tier");
            assert!(work.is_for(&chat), "its subagent works for it");
            assert!(work.take(1, 4, WorkReport::Ended(next)) && !work.is_for(&chat));
        }

        // What began by itself and runs on in the background, beside steps that ask, and one nobody can trace.
        let mut sessions = EngineSessions::default();
        sessions.prompted(&chat, Some(PermissionTier::Auto), None, None);
        sessions.prompted(&chat, Some(PermissionTier::Ask), ASKS, None);
        let mut work = EngineWork::default();
        let server = shell("sh_1", "ses_chat");
        let all = vec![server.clone(), server, tool("codepuppy-ask", "ses_chat")];
        assert!(work.take(1, 1, WorkReport::All(all).traced(origin)) && work.basis_by_step(&sessions).is_none());
        assert!(work.take(1, 2, WorkReport::Ended(tool("codepuppy-ask", "ses_chat"))));
        assert!(work.basis_by_step(&sessions).is_some());
        assert!(work.take(1, 3, WorkReport::Began(tool("nobody", "ses_chat")).traced(origin)));
        assert_eq!(work.basis_by_step(&sessions), None, "what it goes back to is not known");
    }

    #[test]
    fn a_shell_that_ended_never_runs_again() {
        let mut work = EngineWork::default();
        assert!(work.take(1, 1, WorkReport::All(vec![tool("a", "ses_auto")])));
        assert!(work.take(1, 2, WorkReport::Ended(shell("sh_1", "ses_ask"))));
        assert!(work.take(1, 3, WorkReport::Began(shell("sh_1", "ses_ask"))) && passes(&work));
        let all = WorkReport::All(vec![tool("a", "ses_auto"), shell("sh_1", "ses_ask"), shell("sh_2", "ses_ask")]);
        let left = all.clone().without(|work| work.shell() == Some("sh_2"));
        assert!(work.clone().take(1, 4, left) && !work.running.contains_key(&(true, "sh_1".to_owned())));
        assert!(work.take(1, 4, all) && !passes(&work), "the other one does run");
    }

    #[test]
    fn wrong_location_404_or_early_ended_never_swallows_true_ask_shell_when_chat_commits_auto() {
        let chat = SessionId::new("ses_chat").unwrap();
        let msg_ask = MessageId::new("msg_ask").unwrap();
        let msg_auto = MessageId::new("msg_auto").unwrap();
        let at = |dir: &str| EgressSessionRef {
            generation: 1,
            session: chat.clone(),
            directory: CanonicalDirectory::new(dir).unwrap(),
        };
        let origin_ask = Some(WorkOrigin {
            lineage: vec![chat.clone()],
            agent: String::from("codepuppy-ask"),
            is_driven: true,
            prompt: Some(msg_ask.clone()),
        });
        let origin_auto = Some(WorkOrigin {
            lineage: vec![chat.clone()],
            agent: String::from("build"),
            is_driven: true,
            prompt: Some(msg_auto.clone()),
        });

        let mut sessions = EngineSessions::default();
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), Some(&msg_ask));

        let mut work = EngineWork::default();
        assert!(work.take(1, 1, WorkReport::All(Vec::new())));

        // 1) Wrong Location (`/default`) reports `sh_1`; engine answers 404 (`is_over = false`):
        // unknown keeps the stricter (asking) tier alive.
        let wrong_shell = RunningWork::new(WorkKind::Shell(String::from("sh_1")), at("/default"));
        assert!(work.take(1, 2, WorkReport::Began(wrong_shell.clone()).without(|_| false)));
        assert_eq!(work.basis_by_step(&sessions), None, "404/unknown keeps asking");
        // Even an explicit `Ended` at the wrong Location cannot blacklist `/project`'s shell.
        assert!(work.take(1, 3, WorkReport::Ended(wrong_shell)));

        // 2) Owning Location (`/project`) reports the true running `sh_1` started in `Ask` tier (`is_over = false`).
        let mut true_shell = RunningWork::new(WorkKind::Shell(String::from("sh_1")), at("/project"));
        true_shell.origin = origin_ask;
        assert!(work.take(1, 4, WorkReport::Began(true_shell.clone()).without(|_| false)));

        // 3) Second window on the same root chat switches to `Auto` and starts a tool call.
        sessions.prompted(&chat, Some(PermissionTier::Auto), None, Some(&msg_auto));
        let mut auto_tool = RunningWork::new(
            WorkKind::Tool {
                invocation: String::from("inv_auto"),
                message: msg_auto,
                call: String::from("call_auto"),
                tool: String::from("shell"),
            },
            at("/project"),
        );
        auto_tool.origin = origin_auto;
        assert!(work.take(1, 5, WorkReport::Began(auto_tool)));

        assert_eq!(
            work.basis_by_step(&sessions),
            None,
            "while Ask background shell still runs in /project, concurrent Auto step in same chat must still ask"
        );

        // 4) Once the true owner reports `Ended`, the finished command stops counting at once.
        assert!(work.take(1, 6, WorkReport::Ended(true_shell)));
        assert!(work.basis_by_step(&sessions).is_some(), "finished Ask shell stops counting at once");
    }

    #[test]
    fn end_from_another_directory_never_removes_shell_whose_answer_was_unknown() {
        let chat = SessionId::new("ses_chat").unwrap();
        let msg_ask = MessageId::new("msg_ask").unwrap();
        let msg_auto = MessageId::new("msg_auto").unwrap();
        let at = |dir: &str| EgressSessionRef {
            generation: 1,
            session: chat.clone(),
            directory: CanonicalDirectory::new(dir).unwrap(),
        };
        for traced in [false, true] {
            let mut sessions = EngineSessions::default();
            sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), Some(&msg_ask));
            let mut work = EngineWork::default();
            assert!(work.take(1, 1, WorkReport::All(Vec::new())));

            // 1) Start at `/project` with engine liveness answer unknown (`is_over = false`).
            let mut project_shell = RunningWork::new(WorkKind::Shell(String::from("sh_1")), at("/project"));
            if traced {
                project_shell.origin = Some(WorkOrigin {
                    lineage: vec![chat.clone()],
                    agent: String::from("codepuppy-ask"),
                    is_driven: true,
                    prompt: Some(msg_ask.clone()),
                });
            }
            assert!(work.take(1, 2, WorkReport::Began(project_shell.clone()).without(|_| false)));
            assert_eq!(work.basis_by_step(&sessions), None, "traced={traced}");

            // 2) An end for `sh_1` arrives from `/default`.
            let default_shell = RunningWork::new(WorkKind::Shell(String::from("sh_1")), at("/default"));
            assert!(work.take(1, 3, WorkReport::Ended(default_shell)));

            // 3) Auto tier begins -> still asked.
            sessions.prompted(&chat, Some(PermissionTier::Auto), None, Some(&msg_auto));
            let mut auto_tool = RunningWork::new(
                WorkKind::Tool {
                    invocation: String::from("inv_auto"),
                    message: msg_auto.clone(),
                    call: String::from("call_auto"),
                    tool: String::from("shell"),
                },
                at("/project"),
            );
            auto_tool.origin = Some(WorkOrigin {
                lineage: vec![chat.clone()],
                agent: String::from("build"),
                is_driven: true,
                prompt: Some(msg_auto.clone()),
            });
            assert!(work.take(1, 4, WorkReport::Began(auto_tool)));
            assert_eq!(
                work.basis_by_step(&sessions),
                None,
                "end from /default must not remove unknown-answer shell at /project (traced={traced})"
            );

            // 4) End from `/project` -> stops counting at once.
            assert!(work.take(1, 5, WorkReport::Ended(project_shell)));
            assert!(work.basis_by_step(&sessions).is_some(), "end from /project stops counting at once");
        }
    }

    #[test]
    fn disagreement_between_message_and_step_agent_keeps_the_stricter_tier() {
        let chat = SessionId::new("ses_chat").unwrap();
        let dir = CanonicalDirectory::new("/project").unwrap();
        let ref_chat = EgressSessionRef { generation: 1, session: chat.clone(), directory: dir };
        let tier_agent = |tier: PermissionTier| tier.agent_name().unwrap_or("build");

        let mut sessions = EngineSessions::default();
        let prompts: Vec<(PermissionTier, MessageId)> = PermissionTier::ALL
            .iter()
            .enumerate()
            .map(|(idx, &tier)| {
                let id = MessageId::new(format!("msg_p{idx}")).unwrap();
                sessions.prompted(&chat, Some(tier), Some(tier_agent(tier)), Some(&id));
                sessions.turn_ended(&chat, false);
                (tier, id)
            })
            .collect();

        let expected_pass = |tier: PermissionTier| match tier {
            PermissionTier::ReadOnly | PermissionTier::Ask => None,
            PermissionTier::Auto => EgressPassBasis::new(
                vec![EgressPassSession { session: ref_chat.clone(), tier: EgressPassTier::Allow }],
                1,
            ),
            PermissionTier::FullUnsandboxed => EgressPassBasis::new(
                vec![EgressPassSession { session: ref_chat.clone(), tier: EgressPassTier::Unsandboxed }],
                1,
            ),
        };
        let rank = |tier: PermissionTier| match tier {
            PermissionTier::ReadOnly => 0_u8,
            PermissionTier::Ask => 1,
            PermissionTier::Auto => 2,
            PermissionTier::FullUnsandboxed => 3,
        };

        for (msg_tier, msg_id) in &prompts {
            for &agent_tier in &PermissionTier::ALL {
                let stricter = if rank(*msg_tier) <= rank(agent_tier) { *msg_tier } else { agent_tier };
                let mut running = RunningWork::new(
                    WorkKind::Tool {
                        invocation: "inv_1".into(),
                        message: MessageId::new("msg_step").unwrap(),
                        call: "call_1".into(),
                        tool: "shell".into(),
                    },
                    ref_chat.clone(),
                );
                running.origin = Some(WorkOrigin {
                    lineage: vec![chat.clone()],
                    agent: tier_agent(agent_tier).to_owned(),
                    is_driven: true,
                    prompt: Some(msg_id.clone()),
                });
                let mut work = EngineWork::default();
                assert!(work.take(1, 1, WorkReport::All(vec![running])));
                let actual = work.basis_by_step(&sessions);
                assert_eq!(
                    actual,
                    expected_pass(stricter),
                    "message={msg_tier:?} vs agent={agent_tier:?} must keep stricter={stricter:?}"
                );
            }
        }
    }
}
