//! Asks about the extensions a project brings along, once, when a window enters its first chat there
//! (`SPEC-project-engine-config-takeover` BR-04, BR-06). What is asked and whether is decided in
//! `codepuppy_extensions::project_extensions`; this reads the folder of the project for it and keeps the answer.

use std::io::ErrorKind;

use codepuppy_engine::jsonc::parse_jsonc;
use codepuppy_extensions::project_extensions::{PROJECT_FOLDER, PROJECT_PLUGINS, PROJECT_SETTINGS, ProjectExtensions};
use codepuppy_platform::filesystem::{list_tree, read_named_file};
use codepuppy_platform::{ContainmentError, DirectoryIdentity, directory_identity, user_home};
use codepuppy_storage::packages_db::TrustDecision;
use codepuppy_workspace::TreeRowKind;

use super::*;

/// The largest settings of a project that are read.
const SETTINGS_CAP: u64 = 4 * 1024 * 1024;

/// What a window asks about the project of its chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectQuestion {
    project: ProjectId,
    directory: CanonicalDirectory,
    /// The folder that was read. The answer is for no other one that takes its place.
    identity: DirectoryIdentity,
    pub brings: ProjectExtensions,
    /// The answer is being kept.
    pub is_busy: bool,
    /// The last answer could not be kept.
    pub has_failed: bool,
}

/// How far a window is with the project of its chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectAsked {
    /// The project that was looked at since the window came into it.
    entered: Option<CanonicalDirectory>,
    question: Option<ProjectQuestion>,
}

impl ProjectAsked {
    pub const fn question(&self) -> Option<&ProjectQuestion> {
        self.question.as_ref()
    }

    /// The window is in `folder` now, if in any. Whether it asked about another one, which is over.
    fn is_in(&mut self, folder: Option<&CanonicalDirectory>) -> bool {
        if self.entered.as_ref() == folder {
            return false;
        }
        self.entered = None;
        self.question.take_if(|asked| Some(&asked.directory) != folder).is_some()
    }

    /// `folder` was read, with `question` about it. A question that is there already is asked with what the folder
    /// has now, and still says that its answer was not kept.
    fn was_read(&mut self, folder: &CanonicalDirectory, question: Option<ProjectQuestion>) {
        if self.entered.as_ref() == Some(folder) {
            let has_failed = self.question.as_ref().is_some_and(|asked| asked.has_failed);
            self.question = question.map(|asked| ProjectQuestion { has_failed, ..asked });
        }
    }

    /// The answer about `folder` was kept, or not: then the folder is read again, which may be another one by now.
    fn was_answered(&mut self, folder: &CanonicalDirectory, is_kept: bool) {
        let Some(asked) = self.question.as_mut().filter(|asked| asked.directory == *folder) else { return };
        if is_kept {
            self.question = None;
        } else {
            (asked.is_busy, asked.has_failed, self.entered) = (false, true, None);
        }
    }
}

/// The folder `project` and what it brings along; `None` when that cannot be told now. The extension of the engine
/// takes nothing of a project whose own folder is a link, nor of the home of the user.
fn read_project(project: &CanonicalDirectory) -> Option<(DirectoryIdentity, ProjectExtensions)> {
    let folder = Path::new(project.as_str());
    let identity = directory_identity(folder).ok()?;
    let nothing = |identity| Some((identity, ProjectExtensions::default()));
    let is_missing = |kind| matches!(kind, ErrorKind::NotFound | ErrorKind::NotADirectory);
    let own = folder.join(PROJECT_FOLDER);
    let is_home = user_home().is_ok_and(|home| directory_identity(&home).is_ok_and(|home| home == identity));
    match directory_identity(&own) {
        Ok(found) if found.canonical != own || is_home => return nothing(identity),
        Ok(_) => {}
        Err(error) if is_missing(error.kind()) => return nothing(identity),
        Err(_) => return None,
    }
    let settings = match read_named_file(&own.join(PROJECT_SETTINGS), SETTINGS_CAP) {
        Ok((_, content)) => parse_jsonc(&content).ok(),
        Err(PreviewReadError::NotFound) => None,
        Err(_) => return None,
    };
    let plugins = match directory_identity(&own.join(PROJECT_PLUGINS)) {
        Ok(plugins) => {
            let root = CanonicalDirectory::new(plugins.canonical.to_str()?).ok()?;
            match list_tree(&root, &BTreeSet::new()) {
                Ok(rows) => rows,
                Err(ContainmentError::Missing) => Vec::new(),
                Err(_) => return None,
            }
        }
        Err(error) if is_missing(error.kind()) => Vec::new(),
        Err(_) => return None,
    };
    if plugins.iter().any(|row| matches!(row.kind, TreeRowKind::Omitted { .. } | TreeRowKind::Unreadable)) {
        return None;
    }
    let files = plugins.into_iter().filter(|row| row.kind == TreeRowKind::File).map(|row| row.name);
    Some((identity, ProjectExtensions::read(settings.as_ref(), files)))
}

/// Tells every window that asks about `folder` what became of the answer.
fn project_answered(own: &mut Own<'_, ExtensionsScope>, folder: &CanonicalDirectory, is_kept: bool) {
    for window in own.windows() {
        if let Some(page) = own.window(window) {
            page.project.was_answered(folder, is_kept);
        }
    }
}

impl HostCore {
    /// Has every window that came into a chat of a project ask about it, if there is something to ask.
    pub(super) fn ask_about_projects(&mut self) {
        // Before the ledger was read nobody knows what the user decided.
        if self.extensions.reading() != Reading::Known {
            return;
        }
        for window in self.windows.ids() {
            let chat = self.windows.get(&window).and_then(|state| state.chat.as_ref());
            let (folder, has_begun) =
                chat.map_or((None, false), |chat| (Some(chat.directory.clone()), chat.session.is_some()));
            let mut own = self.own::<ExtensionsScope>();
            let Some(page) = own.window(window) else { continue };
            let is_over = page.project.is_in(folder.as_ref());
            let is_looked_at = page.project.entered.is_some();
            if is_over {
                self.windows.redraw(window);
            }
            if has_begun && !is_looked_at {
                self.look_at_project(window);
            }
        }
    }

    /// Reads the project of the chat of `window`. A full lane is asked again with the next turn.
    fn look_at_project(&mut self, window: WindowId) {
        let Some((project, _, directory)) = self.chat_project(window) else { return };
        let (host, language) = (Arc::clone(&self.extensions.host), language(self.kernel.locale));
        let folder = directory.clone();
        let look = Job::on(self.extensions.outside_lane(LaneName::Host), move || {
            let question = read_project(&folder).and_then(|(identity, found)| {
                let host = host.lock().unwrap_or_else(PoisonError::into_inner);
                let brings = host.project_question(&folder, found, language)?;
                let (project, directory) = (project, folder.clone());
                Some(ProjectQuestion { project, directory, identity, brings, is_busy: false, has_failed: false })
            });
            Box::new(move |own: &mut Own<'_, ExtensionsScope>, _, _: &mut Effects| {
                if let Some(page) = own.window(window) {
                    page.project.was_read(&folder, question);
                }
                None
            })
        });
        if self.submit(look.within(&[Scope::Window]).asked_in(window)).is_ok()
            && let Some(page) = self.own::<ExtensionsScope>().window(window)
        {
            page.project.entered = Some(directory);
        }
    }

    /// Keeps what the user of `window` answered about the project it asks about, for every window that asks the same.
    pub(in crate::application) fn answer_project_question(
        &mut self,
        window: WindowId,
        decision: TrustDecision,
    ) -> Result<(), HostError> {
        let mut own = self.own::<ExtensionsScope>();
        let Some(page) = own.window(window) else { return Ok(()) };
        let Some(asked) = page.project.question.as_mut().filter(|asked| !asked.is_busy) else { return Ok(()) };
        let ProjectQuestion { project, directory, identity, .. } = asked.clone();
        let (kept, lost) = (directory.clone(), directory.clone());
        let (host, now) = (Arc::clone(&self.extensions.host), self.kernel.clock.now_utc());
        let keep = Job::on(LaneName::Host, move || {
            let is_same = directory_identity(Path::new(directory.as_str())).is_ok_and(|now| now == identity);
            let (is_kept, look) = act_and_look(&host, |host| {
                is_same && host.decide_project_trust(project, directory, decision, now).is_ok()
            });
            Box::new(move |own: &mut Own<'_, ExtensionsScope>, _, effects: &mut Effects| {
                own.show(look);
                project_answered(own, &kept, is_kept);
                if is_kept && decision == TrustDecision::Trusted {
                    effects.raise(ShellEffect::Say(window, Message::ProjectTrustGranted));
                }
                None
            })
        });
        let keep = keep.asked_in(window).lost_untold().if_lost(move |own, _, effects| {
            project_answered(own, &lost, false);
            effects.look_again(ExtensionsEffect::LookAgain);
        });
        self.submit(keep)?;
        if let Some(asked) =
            self.own::<ExtensionsScope>().window(window).and_then(|page| page.project.question.as_mut())
        {
            (asked.is_busy, asked.has_failed) = (true, false);
        }
        self.windows.redraw(window);
        Ok(())
    }
}
