//! What the user decided about the extensions a project brings along, and what they are asked about one.

use codepuppy_extensions::project_extensions::{Asks, ProjectExtensions, question};

use super::*;

/// The parts of a package that run something.
const RUNS: [LedgerComponentKind; 5] = [
    LedgerComponentKind::Mcp,
    LedgerComponentKind::Hook,
    LedgerComponentKind::Lsp,
    LedgerComponentKind::Monitor,
    LedgerComponentKind::HostPlugin,
];

impl Committed {
    /// The projects the engine runs what is their own of.
    pub(super) fn trusted_projects(&self) -> BTreeSet<&str> {
        let decided = self.snapshot.iter().flat_map(|snapshot| &snapshot.project_trust);
        let trusted = decided.filter(|project| project.decision == TrustDecision::Trusted);
        trusted.map(|project| project.project_path.as_str()).collect()
    }
}

impl ExtensionsHost {
    /// What the user is asked about the project at `directory` that brings `found` along: that, and what is installed
    /// for it alone, called by its name in `language`; or which of its plugins may run once it is trusted. `None` when
    /// nothing is to be asked.
    pub fn project_question(
        &self,
        directory: &CanonicalDirectory,
        mut found: ProjectExtensions,
        language: &str,
    ) -> Option<Asks> {
        let decided = match (&self.committed.snapshot, &self.ledger) {
            (Some(snapshot), _) => &snapshot.project_trust[..],
            // There is no ledger before the first thing that is kept in it.
            (None, Ledger::NotCreated) => &[],
            // One that cannot be read tells nobody what the user decided.
            (None, _) => return None,
        };
        let decided = decided.iter().find(|project| project.project_path == directory.as_str());
        let trust = match decided.map(|project| project.decision) {
            Some(TrustDecision::Trusted) => ProjectTrustState::Trusted,
            Some(TrustDecision::Denied) => ProjectTrustState::Denied,
            None => ProjectTrustState::Undecided,
        };
        // Its own plugins are among what was found.
        let runs = |row: &&LedgerPackage| {
            row.enabled && row.content.is_some() && row.components.iter().any(|part| RUNS.contains(&part.kind))
        };
        let own = self.committed.packages.iter().filter(|row| row.project_path.as_ref() == Some(directory));
        found.packages = own.filter(runs).map(|row| self.texts(row, language).0).collect();
        question(trust, Some(found), |plugin| self.is_decided(directory, plugin))
    }

    /// Records what the user decided about `project` in the folder `path`. An engine that runs works by it from the
    /// next message on.
    pub fn decide_project_trust(
        &mut self,
        project: ProjectId,
        path: CanonicalDirectory,
        decision: TrustDecision,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        self.observe(at);
        self.save_quarantines(at).ok();
        let record =
            ProjectTrustRecord { project, path, decision, prompt_version: TRUST_PROMPT_VERSION, decided_at: at };
        let committed = self.db(at)?.record_project_trust_tx(&record)?;
        self.settle(committed, at)
    }

    pub(super) fn trust_of(&self, package: &LedgerPackage) -> ProjectTrustState {
        let InstallScope::Project { project_id } = &package.key.scope else { return ProjectTrustState::NotRequired };
        match self.committed.trust.get(project_id) {
            Some(TrustDecision::Trusted) => ProjectTrustState::Trusted,
            Some(_) => ProjectTrustState::Denied,
            None => ProjectTrustState::Undecided,
        }
    }

    pub(super) fn trusts(&self, directory: &str) -> bool {
        self.committed.trusted_projects().contains(directory)
    }
}
