//! The files that tasks made for a project, as they lie below it: a group for each task, whichever chat ordered it,
//! and those that no chat did.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Serialize};

/// What is known of a saved file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileState {
    Verified,
    #[default]
    Unverified,
    Mismatch,
    Missing,
}

/// A file of a run, as it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedFile {
    pub name: String,
    /// Its id in the cloud; `None` for a file that is on no record.
    pub id: Option<String>,
    /// Where it is in the project.
    pub path: String,
    pub bytes: Option<u64>,
    /// `None` for a file that is on no record.
    pub state: Option<FileState>,
}

/// One run with files in a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRun {
    pub run: String,
    /// When something of it was saved last.
    pub updated_at: Option<UtcTimestamp>,
    pub session: Option<String>,
    pub files: Vec<SavedFile>,
    /// Whether its record can be read, or it has none.
    pub is_readable: bool,
}

/// A task that ended, and whose files are not all in the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwedRun {
    pub run: String,
    pub ended_at: UtcTimestamp,
    pub session: Option<SessionId>,
}

/// What the runs in a project take on the disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectUsage {
    pub bytes: u64,
    /// How many files are there. One that is on record and gone takes nothing.
    pub files: usize,
}

/// The runs with files in one project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectOutput(Vec<SavedRun>);

impl ProjectOutput {
    pub fn new(runs: Vec<SavedRun>) -> Self {
        Self(runs)
    }

    pub fn usage(&self) -> ProjectUsage {
        let there = self.0.iter().flat_map(|run| &run.files).filter(|file| file.state != Some(FileState::Missing));
        there.fold(ProjectUsage::default(), |usage, file| ProjectUsage {
            bytes: usage.bytes.saturating_add(file.bytes.unwrap_or_default()),
            files: usage.files + 1,
        })
    }

    /// Where the file is saved that the cloud calls `id` and names `name` among those of `run`. One without an id is known
    /// by its name while no other file has it. `None` for one that is not there.
    pub fn saved(&self, run: &str, id: Option<&str>, name: &str) -> Option<&SavedFile> {
        let files = &self.0.iter().find(|saved| saved.run == run)?.files;
        let last = |name: &str| name.rsplit(['/', '\\']).next().map(str::to_owned);
        let mut named = files.iter().filter(|file| match id {
            Some(id) => file.id.as_deref() == Some(id),
            None => last(&file.name) == last(name),
        });
        let file = named.next().filter(|_| named.next().is_none())?;
        (file.state != Some(FileState::Missing)).then_some(file)
    }

    /// The runs there is something to say of, the one that was saved last first and those nobody knows the time of
    /// last: all of them, or with `ordered_by` those that these sessions ordered. The `owed` ones are among them, also
    /// without any file yet.
    pub fn runs(&self, owed: &[OwedRun], ordered_by: Option<&BTreeSet<SessionId>>) -> Vec<SavedRun> {
        let is_owed = |run: &str| owed.iter().any(|owed| owed.run == run);
        let has_part = |run: &&SavedRun| !run.files.is_empty() || !run.is_readable || is_owed(&run.run);
        let mut runs: Vec<SavedRun> = self.0.iter().filter(has_part).cloned().collect();
        for OwedRun { run, ended_at, session } in owed {
            if !runs.iter().any(|saved| saved.run == *run) {
                runs.push(SavedRun {
                    run: run.clone(),
                    updated_at: Some(*ended_at),
                    session: session.as_ref().map(|session| session.as_str().to_owned()),
                    files: Vec::new(),
                    is_readable: true,
                });
            }
        }
        if let Some(sessions) = ordered_by {
            runs.retain(|run| run.session.as_ref().is_some_and(|by| sessions.iter().any(|one| one.as_str() == by)));
        }
        runs.sort_by(|one, other| (other.updated_at, &one.run).cmp(&(one.updated_at, &other.run)));
        runs
    }
}

/// What a page knows of the runs in a project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProjectFound {
    #[default]
    Reading,
    /// The folder of the runs cannot be read.
    Failed,
    Is(ProjectOutput),
}

/// One project.
#[derive(Clone, Debug)]
struct ProjectRead<M> {
    found: ProjectFound,
    /// How far the tasks were when it was read last; `None` when it has to be read anew.
    asked: Option<M>,
    is_on_its_way: bool,
}

/// The runs in the projects that windows show. A project is read again once its tasks are at another mark.
#[derive(Clone, Debug)]
pub struct ProjectReads<M>(BTreeMap<CanonicalDirectory, ProjectRead<M>>);

impl<M> Default for ProjectReads<M> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<M: PartialEq> ProjectReads<M> {
    pub fn of(&self, project: &CanonicalDirectory) -> &ProjectFound {
        self.0.get(project).map_or(&ProjectFound::Reading, |read| &read.found)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Forgets the projects that no page shows any more.
    pub fn keep(&mut self, projects: &BTreeSet<CanonicalDirectory>) {
        self.0.retain(|project, read| read.is_on_its_way || projects.contains(project));
    }

    /// Whether `project`, whose tasks are at `mark` now, is to be read.
    pub fn is_due(&self, project: &CanonicalDirectory, mark: &M) -> bool {
        self.0.get(project).is_none_or(|read| !read.is_on_its_way && read.asked.as_ref() != Some(mark))
    }

    /// `project` is read, for its tasks at `mark`.
    pub fn begun(&mut self, project: &CanonicalDirectory, mark: M) {
        let found = self.0.remove(project).map(|read| read.found).unwrap_or_default();
        self.0.insert(project.clone(), ProjectRead { found, asked: Some(mark), is_on_its_way: true });
    }

    /// The user looks at `project` now, or wants it read once more. What is known holds until then.
    pub fn look_again(&mut self, project: &CanonicalDirectory) {
        if let Some(read) = self.0.get_mut(project) {
            read.asked = None;
            if read.found == ProjectFound::Failed {
                read.found = ProjectFound::Reading;
            }
        }
    }

    /// A read of `project` ended; `None` when its folder cannot be read. Whether that is another answer than before.
    pub fn ended(&mut self, project: &CanonicalDirectory, runs: Option<Vec<SavedRun>>) -> bool {
        let Some(read) = self.0.get_mut(project) else { return false };
        read.is_on_its_way = false;
        let found = runs.map_or(ProjectFound::Failed, |runs| ProjectFound::Is(ProjectOutput::new(runs)));
        let is_new = found != read.found;
        read.found = found;
        is_new
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn session(id: &str) -> SessionId {
        SessionId::new(id).unwrap()
    }

    fn run(id: &str, at: Option<i64>, by: Option<&str>, files: &[(Option<FileState>, u64)]) -> SavedRun {
        let file = |(index, (state, bytes)): (usize, &(Option<FileState>, u64))| SavedFile {
            name: format!("{index}.md"),
            id: None,
            path: format!(".codepuppy/runs/{id}/artifacts/{index}.md"),
            bytes: Some(*bytes),
            state: *state,
        };
        SavedRun {
            run: id.to_owned(),
            updated_at: at.map(UtcTimestamp::from_epoch_millis),
            session: by.map(str::to_owned),
            files: files.iter().enumerate().map(file).collect(),
            is_readable: true,
        }
    }

    fn names(runs: &[SavedRun]) -> Vec<&str> {
        runs.iter().map(|run| run.run.as_str()).collect()
    }

    /// The project has every run, the chat those that it or one of its subagents ordered. A form is no chat.
    #[test]
    fn a_project_has_the_runs_of_every_chat_and_a_chat_its_own_and_those_of_its_subagents() {
        let one = [(Some(FileState::Verified), 5)];
        let output = ProjectOutput::new(vec![
            run("job_old", Some(1), Some("ses_1"), &one),
            run("job_no_time", None, Some("ses_other"), &one),
            run("job_helper", Some(3), Some("ses_helper"), &one),
            run("job_form", Some(4), None, &one),
            run("job_nothing", Some(9), Some("ses_1"), &[]),
            SavedRun { is_readable: false, ..run("job_broken", None, Some("ses_1"), &[]) },
        ]);
        let chat = BTreeSet::from([session("ses_1"), session("ses_helper")]);
        let all = ["job_form", "job_helper", "job_old", "job_broken", "job_no_time"];
        assert_eq!(names(&output.runs(&[], None)), all);
        assert_eq!(names(&output.runs(&[], Some(&chat))), ["job_helper", "job_old", "job_broken"]);
        assert_eq!(names(&output.runs(&[], Some(&BTreeSet::new()))), [""; 0]);

        // The cloud still has files of two: of one nothing is here yet.
        let owed = |run: &str, at, by: Option<&str>| OwedRun {
            run: run.to_owned(),
            ended_at: UtcTimestamp::from_epoch_millis(at),
            session: by.map(session),
        };
        let owed = [owed("job_new", 7, Some("ses_1")), owed("job_nothing", 9, Some("ses_1"))];
        assert_eq!(names(&output.runs(&owed, Some(&chat)))[..3], ["job_nothing", "job_new", "job_helper"]);
        assert_eq!(output.runs(&owed, None).len(), all.len() + 2);
    }

    #[test]
    fn what_is_gone_from_the_disk_takes_nothing_of_it() {
        let files = [(Some(FileState::Verified), 5), (Some(FileState::Missing), 100), (None, 7)];
        let output = ProjectOutput::new(vec![
            run("job_1", None, None, &files),
            run("job_2", None, None, &[(Some(FileState::Mismatch), 1)]),
        ]);
        assert_eq!(output.usage(), ProjectUsage { bytes: 13, files: 3 });
        assert_eq!(ProjectOutput::default().usage(), ProjectUsage::default());
    }

    /// Two files of one name are saved under two, so the id the cloud gave says which one is meant.
    #[test]
    fn a_file_of_a_run_is_found_by_its_id_and_by_a_name_that_only_one_has() {
        let file = |id: Option<&str>, name: &str, path: &str, state| SavedFile {
            name: name.to_owned(),
            id: id.map(str::to_owned),
            path: path.to_owned(),
            bytes: None,
            state,
        };
        let there = Some(FileState::Verified);
        let files = vec![
            file(Some("art_a"), "out/report.md", "report.md", there),
            file(Some("art_b"), "report.md", "art_b-report.md", there),
            file(Some("art_c"), "chart.png", "chart.png", there),
            file(Some("art_d"), "gone.md", "gone.md", Some(FileState::Missing)),
            file(None, "notes.txt", "notes.txt", None),
        ];
        let output = ProjectOutput::new(vec![SavedRun { files, ..run("job_1", None, None, &[]) }]);
        let saved = |id, name| output.saved("job_1", id, name).map(|file| file.path.as_str());
        assert_eq!(
            (saved(Some("art_a"), "report.md"), saved(Some("art_b"), "report.md")),
            (Some("report.md"), Some("art_b-report.md"))
        );
        assert_eq!((saved(None, "report.md"), saved(None, "chart.png")), (None, Some("chart.png")));
        assert_eq!((saved(None, "notes.txt"), saved(Some("art_x"), "notes.txt")), (Some("notes.txt"), None));
        assert_eq!((saved(Some("art_d"), "gone.md"), output.saved("job_2", None, "notes.txt")), (None, None));
    }

    #[test]
    fn a_project_is_read_again_when_its_tasks_went_on_or_the_user_looks() {
        let (mut reads, project) = (ProjectReads::default(), CanonicalDirectory::new("/tmp/project").unwrap());
        assert!(reads.is_due(&project, &1));
        reads.begun(&project, 1);
        assert!(!reads.is_due(&project, &2), "it is on its way");
        assert!(reads.ended(&project, Some(Vec::new())));
        assert!(!reads.is_due(&project, &1));
        assert!(reads.is_due(&project, &2), "a task went on");
        reads.look_again(&project);
        assert!(reads.is_due(&project, &1), "the user looks");
        assert_eq!(reads.of(&project), &ProjectFound::Is(ProjectOutput::default()), "what is known holds until then");
        reads.begun(&project, 1);
        reads.look_again(&project);
        assert!(!reads.ended(&project, Some(Vec::new())), "it is what it was");
        assert!(reads.is_due(&project, &1), "what was read may be older than the look");
        reads.begun(&project, 1);
        assert!(reads.ended(&project, None));
        assert_eq!(reads.of(&project), &ProjectFound::Failed);
        assert!(!reads.is_due(&project, &1), "it is not tried without end");
        reads.look_again(&project);
        assert_eq!(reads.of(&project), &ProjectFound::Reading, "the user sees that it is tried");
        reads.keep(&BTreeSet::new());
        assert!(reads.is_due(&project, &1));
    }
}
