//! What it means for whatever works for the user that they open a project: the folder is on record for every
//! fence to come, and an engine that runs has it open before it works there. Which folder is one is said by
//! [`OpenedProjects`] and [`ProtectedRoots`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_permissions::protected::ProtectedRoots;
use codepuppy_platform::{restat_directory, user_home};
use codepuppy_storage::ProjectsFileStore;
use codepuppy_workspace::{OpenedProjects, ProjectChange};

use super::local::protected_for_user;

/// The projects of the user, as the host and its engines share them.
#[derive(Clone)]
pub struct UserProjects(Arc<Inner>);

struct Inner {
    record: ProjectsFileStore,
    /// The data root as nobody may open it.
    protected: Box<dyn Fn() -> ProtectedRoots + Send + Sync>,
    run: Mutex<Run>,
}

#[derive(Default)]
struct Run {
    /// Those that were opened in this run and not closed since. They stay open until it ends, whatever becomes of
    /// the record.
    opened: OpenedProjects,
    /// What is not on record yet, in its order.
    unstored: Vec<ProjectChange>,
    /// How often a project was taken off the record, and which time that was of each that was not opened again.
    closings: u64,
    closed: BTreeMap<CanonicalDirectory, u64>,
}

impl std::fmt::Debug for UserProjects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserProjects").field("record", &self.0.record).finish_non_exhaustive()
    }
}

impl UserProjects {
    pub fn new(
        record: ProjectsFileStore,
        protected: impl Fn() -> ProtectedRoots + Send + Sync + 'static,
    ) -> UserProjects {
        UserProjects(Arc::new(Inner { record, protected: Box::new(protected), run: Mutex::default() }))
    }

    /// The user opened `folder`, a real path. One that is no project, as their home, stays as it is: whoever
    /// works there asks about each folder. Looks at the disk, so never from a frame.
    pub fn open(&self, folder: &CanonicalDirectory) {
        let home = user_home().ok().and_then(|home| restat_directory(home.to_str()?).ok());
        let is_project = home.is_some_and(|home| {
            let protected = protected_for_user((self.0.protected)());
            protected.may_be_project(folder.as_str(), home.canonical_dir.as_str())
        });
        if is_project {
            let (mut run, change) = (self.run(), ProjectChange::Opened(folder.clone()));
            run.closed.remove(folder);
            run.opened.apply(&change);
            run.unstored.push(change);
        }
    }

    /// The user closed `folder` everywhere: no engine starts with it any more. One that runs keeps it and goes on
    /// until it did its work ([`Self::closed_since`]).
    pub fn close(&self, folder: CanonicalDirectory) {
        let (mut run, change) = (self.run(), ProjectChange::Closed(folder));
        run.opened.apply(&change);
        run.unstored.push(change);
    }

    /// How often a project was closed so far, for [`Self::closed_since`].
    pub(super) fn closings(&self) -> u64 {
        self.run().closings
    }

    /// Whether what started as that was `closings` may have a project open that is closed now.
    pub(super) fn closed_since(&self, closings: u64) -> bool {
        self.run().closed.values().any(|closing| *closing > closings)
    }

    /// What is to be put on record, for whoever does that.
    pub fn take_unstored(&self) -> Vec<ProjectChange> {
        std::mem::take(&mut self.run().unstored)
    }

    /// `changes` were not put on record yet.
    pub fn keep_unstored(&self, changes: Vec<ProjectChange>) {
        self.run().unstored.splice(..0, changes);
    }

    /// Puts `changes` on record. Without one the next run asks about a folder. Never from a frame.
    pub fn store(&self, changes: &[ProjectChange]) {
        self.0.record.store(changes).ok();
        // Not before: what starts until then reads there that it is open.
        for change in changes {
            let ProjectChange::Closed(folder) = change else { continue };
            let mut run = self.run();
            if !run.opened.folders().contains(folder) {
                run.closings += 1;
                let closing = run.closings;
                run.closed.insert(folder.clone(), closing);
            }
        }
    }

    /// Whether `folder` is a project or lies in one. Looks at the disk, so never from a frame.
    pub fn holds(&self, folder: &CanonicalDirectory) -> bool {
        let is_open = self.run().opened.holds(folder);
        is_open || self.0.record.read().is_ok_and(|projects| projects.holds(folder))
    }

    fn run(&self) -> MutexGuard<'_, Run> {
        self.0.run.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
