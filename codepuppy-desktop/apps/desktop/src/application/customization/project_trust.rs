//! Asks about the extensions a project brings along, once, when a window enters its first chat there
//! (`SPEC-project-engine-config-takeover` BR-04, BR-06), and then about each of its plugins that runs code
//! (`SPEC-opencode-js-runtime-plugins` AC-08). What is asked and whether is decided in
//! `codepuppy_extensions::project_extensions`; this reads the folder of the project for it and keeps the answer.

use std::io::ErrorKind;

use codepuppy_engine::jsonc::parse_jsonc;
use codepuppy_extensions::project_extensions::{
    Asks, PROJECT_FOLDER, PROJECT_PLUGINS, PROJECT_SETTINGS, ProjectExtensions,
};
use codepuppy_extensions::project_plugin::ProjectPlugin;
use codepuppy_platform::filesystem::{list_tree, read_named_file};
use codepuppy_platform::{ContainmentError, DirectoryIdentity, directory_identity, resolve_contained_file, user_home};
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
    pub asks: Asks,
    /// The answer is being kept.
    pub is_busy: bool,
    /// The last answer could not be kept.
    pub has_failed: bool,
}

/// What the user pressed below one of the two questions, and whether that is a yes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectAnswer {
    Load(bool),
    Run(bool),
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

    /// The answer about `folder` was kept, with what is asked about it `next`, or not: then the folder is read
    /// again, which may be another one by now.
    fn was_answered(&mut self, folder: &CanonicalDirectory, kept: Option<&Option<ProjectQuestion>>) {
        let Some(asked) = self.question.as_mut().filter(|asked| asked.directory == *folder) else { return };
        match kept {
            Some(next) => self.question.clone_from(next),
            None => (asked.is_busy, asked.has_failed, self.entered) = (false, true, None),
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
        Ok(folder) => read_plugins(&folder.canonical)?,
        Err(error) if is_missing(error.kind()) => Vec::new(),
        Err(_) => return None,
    };
    Some((identity, ProjectExtensions::read(settings.as_ref(), plugins)))
}

/// The files in `folder`, where a project keeps its plugins. The engine runs none that is a link.
fn read_plugins(folder: &Path) -> Option<Vec<ProjectPlugin>> {
    let root = CanonicalDirectory::new(folder.to_str()?).ok()?;
    let rows = match list_tree(&root, &BTreeSet::new()) {
        Ok(rows) => rows,
        Err(ContainmentError::Missing) => Vec::new(),
        Err(_) => return None,
    };
    if rows.iter().any(|row| matches!(row.kind, TreeRowKind::Omitted { .. } | TreeRowKind::Unreadable)) {
        return None;
    }
    let files = rows.into_iter().filter(|row| row.kind == TreeRowKind::File).filter_map(|row| {
        let place = folder.join(&row.name);
        let real = resolve_contained_file(folder, Path::new(&row.name)).ok()?;
        (real.file == place).then(|| ProjectPlugin::new(row.name, place.to_str().unwrap_or_default()))
    });
    Some(files.collect())
}

/// The project a question is about.
#[derive(Clone)]
struct AskedProject {
    project: ProjectId,
    folder: CanonicalDirectory,
    /// The language its packages are called in.
    language: &'static str,
}

impl AskedProject {
    /// What there is to ask about it now.
    fn question(&self, host: &Mutex<ExtensionsHost>) -> Option<ProjectQuestion> {
        let (identity, found) = read_project(&self.folder)?;
        let host = host.lock().unwrap_or_else(PoisonError::into_inner);
        host.project_question(&self.folder, found, self.language).map(|asks| self.asked(identity, asks))
    }

    fn asked(&self, identity: DirectoryIdentity, asks: Asks) -> ProjectQuestion {
        let (project, directory) = (self.project.clone(), self.folder.clone());
        ProjectQuestion { project, directory, identity, asks, is_busy: false, has_failed: false }
    }

    /// The question whether the plugin that is the package `id` may run; `None` when its file is not there.
    fn question_of(&self, id: &PackageId) -> Option<ProjectQuestion> {
        let (identity, found) = read_project(&self.folder)?;
        let plugin = found.plugins.into_iter().find(|plugin| plugin.package().as_ref() == Some(id))?;
        Some(self.asked(identity, Asks::ToRun(vec![plugin])))
    }
}

/// Tells every window that asks about `folder` what became of the answer: what is asked next when it was `kept`.
fn project_answered(
    own: &mut Own<'_, ExtensionsScope>,
    folder: &CanonicalDirectory,
    kept: Option<&Option<ProjectQuestion>>,
) {
    for window in own.windows() {
        if let Some(page) = own.window(window) {
            page.project.was_answered(folder, kept);
        }
    }
}

/// What the user is told once `answer` was kept and nothing more is asked.
const fn said(answer: ProjectAnswer) -> Option<Message> {
    match answer {
        ProjectAnswer::Load(true) => Some(Message::ProjectTrustGranted),
        ProjectAnswer::Load(false) => None,
        ProjectAnswer::Run(true) => Some(Message::ProjectPluginsOn),
        ProjectAnswer::Run(false) => Some(Message::ProjectPluginsOff),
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

    fn asked_project(&self, window: WindowId) -> Option<AskedProject> {
        let (project, _, folder) = self.chat_project(window)?;
        Some(AskedProject { project, folder, language: language(self.kernel.locale) })
    }

    /// Reads the project of the chat of `window`. A full lane is asked again with the next turn.
    fn look_at_project(&mut self, window: WindowId) {
        let Some(of) = self.asked_project(window) else { return };
        let (host, directory) = (Arc::clone(&self.extensions.host), of.folder.clone());
        let look = Job::on(self.extensions.outside_lane(LaneName::Host), move || {
            let question = of.question(&host);
            Box::new(move |own: &mut Own<'_, ExtensionsScope>, _, _: &mut Effects| {
                if let Some(page) = own.window(window) {
                    page.project.was_read(&of.folder, question);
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

    /// The user trusts `project` in `directory`. Its windows look at it again: its plugins are asked about next.
    pub(super) fn trust_project(
        &mut self,
        window: WindowId,
        project: ProjectId,
        directory: CanonicalDirectory,
    ) -> Result<(), HostError> {
        let (now, folder) = (self.kernel.clock.now_utc(), directory.clone());
        let trust =
            move |host: &mut ExtensionsHost| host.decide_project_trust(project, directory, TrustDecision::Trusted, now);
        let change = self.extensions.view_job(trust, move |own, result| {
            for window in own.windows() {
                if let Some(page) = own.window(window) {
                    page.project.entered.take_if(|entered| result.is_ok() && *entered == folder);
                }
            }
            result.err().map(HostError::from)
        });
        let change = change.asked_in(window);
        Ok(self.submit(change.if_lost(|_, _, effects| effects.look_again(ExtensionsEffect::LookAgain)))?)
    }

    /// Has `window` ask whether the plugin of its project that is the package `id` may run.
    pub(super) fn ask_to_run(&mut self, window: WindowId, id: PackageId) -> Result<(), HostError> {
        let of = self.asked_project(window).ok_or(HostError::NoWorkspace)?;
        let look = Job::on(self.extensions.outside_lane(LaneName::Host), move || {
            let question = of.question_of(&id);
            Box::new(move |own: &mut Own<'_, ExtensionsScope>, _, _: &mut Effects| {
                let is_there = question.is_some();
                if let Some(page) = own.window(window) {
                    page.project.question = question;
                }
                (!is_there).then(|| CustomizationError::PluginGone.into())
            })
        });
        Ok(self.submit(look.within(&[Scope::Window]).asked_in(window))?)
    }

    /// Keeps what the user of `window` answered about the project it asks about, for every window that asks the same.
    pub(in crate::application) fn answer_project_question(
        &mut self,
        window: WindowId,
        answer: ProjectAnswer,
    ) -> Result<(), HostError> {
        let language = language(self.kernel.locale);
        let mut own = self.own::<ExtensionsScope>();
        let Some(page) = own.window(window) else { return Ok(()) };
        let Some(asked) = page.project.question.as_mut().filter(|asked| !asked.is_busy) else { return Ok(()) };
        let ProjectQuestion { project, directory, identity, asks, .. } = asked.clone();
        let lost = directory.clone();
        let (host, now) = (Arc::clone(&self.extensions.host), self.kernel.clock.now_utc());
        let keep = Job::on(LaneName::Host, move || {
            let is_same = directory_identity(Path::new(directory.as_str())).is_ok_and(|now| now == identity);
            let (is_kept, look) = act_and_look(&host, |host| {
                let kept = match (&asks, answer) {
                    _ if !is_same => return false,
                    (Asks::ToLoad(_), ProjectAnswer::Load(yes)) => {
                        let decision = if yes { TrustDecision::Trusted } else { TrustDecision::Denied };
                        host.decide_project_trust(project.clone(), directory.clone(), decision, now)
                    }
                    (Asks::ToRun(plugins), ProjectAnswer::Run(yes)) => {
                        host.decide_project_plugins(&project, &directory, plugins, yes, now)
                    }
                    // It was given to the question before.
                    (Asks::ToLoad(_), ProjectAnswer::Run(_)) | (Asks::ToRun(_), ProjectAnswer::Load(_)) => {
                        return false;
                    }
                };
                kept.is_ok()
            });
            let of = AskedProject { project, folder: directory, language };
            let kept = is_kept.then(|| of.question(&host));
            Box::new(move |own: &mut Own<'_, ExtensionsScope>, _, effects: &mut Effects| {
                own.show(look);
                project_answered(own, &of.folder, kept.as_ref());
                if let (Some(None), Some(said)) = (kept, said(answer)) {
                    effects.raise(ShellEffect::Say(window, said));
                }
                None
            })
        });
        let keep = keep.asked_in(window).lost_untold().if_lost(move |own, _, effects| {
            project_answered(own, &lost, None);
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
