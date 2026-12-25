//! Which tools and shells of an engine run now, and whether the connections they open need a question.
//!
//! A connection does not say who opened it. So nobody is asked about it only while everything that runs is of a
//! chat whose tier does not ask (`pass` of `network-egress-approval.ts`): with one other at work, or as long as
//! it is not known what runs, the user decides about each site.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::permissions::PermissionTier;

use crate::egress_documents::{EgressPassBasis, EgressPassSession, EgressPassTier, EgressSessionRef};

/// One call of a tool, or one shell that outlives its call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunningWork {
    Tool { invocation: String, session: EgressSessionRef },
    Shell { shell: String, session: EgressSessionRef },
}

impl RunningWork {
    pub const fn session(&self) -> &EgressSessionRef {
        match self {
            Self::Tool { session, .. } | Self::Shell { session, .. } => session,
        }
    }

    /// The shell it is, unless it is a tool.
    pub fn shell(&self) -> Option<&str> {
        match self {
            Self::Tool { .. } => None,
            Self::Shell { shell, .. } => Some(shell),
        }
    }

    /// Tells it from everything else that runs.
    fn key(&self) -> (bool, String) {
        match self {
            Self::Tool { invocation, .. } => (false, invocation.clone()),
            Self::Shell { shell, .. } => (true, shell.clone()),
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
}

/// What runs in the engine of one generation, as far as its extension said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineWork {
    running: BTreeMap<(bool, String), RunningWork>,
    ended_shells: BTreeSet<String>,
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
        match report {
            WorkReport::Began(work) => self.begin(work),
            WorkReport::Ended(work) => {
                self.running.remove(&work.key());
                self.ended_shells.extend(work.shell().map(str::to_owned));
            }
            WorkReport::All(all) => {
                self.running.clear();
                all.into_iter().for_each(|work| self.begin(work));
            }
        }
        true
    }

    /// The sessions of what runs.
    pub fn sessions(&self) -> impl Iterator<Item = &SessionId> {
        self.running.values().map(|work| &work.session().session)
    }

    /// The end of a shell may have overtaken its beginning.
    fn begin(&mut self, work: RunningWork) {
        if !work.shell().is_some_and(|shell| self.ended_shells.contains(shell)) {
            self.running.insert(work.key(), work);
        }
    }

    /// Why connections nobody allowed pass now: everything that runs is of a chat that works without asking.
    /// `None` when one asks, when the tier of one is not known, and while nothing runs.
    pub fn basis(&self, tier: impl Fn(&SessionId) -> Option<PermissionTier>) -> Option<EgressPassBasis> {
        if !self.is_known {
            return None;
        }
        let sessions: BTreeMap<&SessionId, &EgressSessionRef> =
            self.running.values().map(|work| (&work.session().session, work.session())).collect();
        let vouch = |session: &EgressSessionRef| {
            let tier = match tier(&session.session)? {
                PermissionTier::Auto => EgressPassTier::Allow,
                PermissionTier::FullUnsandboxed => EgressPassTier::Unsandboxed,
                PermissionTier::ReadOnly | PermissionTier::Ask => return None,
            };
            Some(EgressPassSession { session: session.clone(), tier })
        };
        EgressPassBasis::new(sessions.into_values().map(vouch).collect::<Option<_>>()?, self.revision)
    }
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

    fn tool(id: &str, of: &str) -> RunningWork {
        RunningWork::Tool { invocation: id.to_owned(), session: session(of, 1) }
    }

    fn shell(id: &str, of: &str) -> RunningWork {
        RunningWork::Shell { shell: id.to_owned(), session: session(of, 1) }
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
        work.basis(tiers).is_some()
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
        let other = RunningWork::Tool { invocation: "c".to_owned(), session: session("ses_auto", 2) };
        assert!(!work.take(1, 5, WorkReport::All(vec![other])) && !passes(&work), "another engine");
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
}
