//! Asks about the extensions a project brings along, once, when a window enters its first chat there
//! (`SPEC-project-engine-config-takeover` BR-04, BR-06), and then about each of its plugins that runs code
//! (`SPEC-opencode-js-runtime-plugins` AC-08). What is asked and whether is decided in
//! `codepuppy_extensions::project_extensions`; this reads the folder of the project for it and keeps the answer.

use std::io::ErrorKind;

use codepuppy_engine::jsonc::parse_jsonc;
use codepuppy_extensions::known::{Known, Unread};
use codepuppy_extensions::project_extensions::{
    Asks, PROJECT_FOLDER, PROJECT_PLUGINS, PROJECT_SETTINGS, ProjectExtensions,
};
use codepuppy_extensions::project_plugin::ProjectPlugin;
use codepuppy_platform::filesystem::{list_tree, read_named_file};
use codepuppy_platform::{ContainmentError, DirectoryIdentity, directory_identity, resolve_contained_file, user_home};
use codepuppy_storage::packages_db::TrustDecision;
use codepuppy_ui::DrawnFor;
use codepuppy_workspace::TreeRowKind;

use super::*;

/// The largest settings of a project that are read.
const SETTINGS_CAP: u64 = 4 * 1024 * 1024;

/// After how long a project is looked at again that could not be read.
const AGAIN_SECONDS: u32 = 5;

/// What a window knows of the project of its chat that is for the user to decide.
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

impl ProjectQuestion {
    /// The folder, and what of it: whoever answers one question answers another only where that is the same.
    pub fn is_about(&self) -> (&CanonicalDirectory, &DirectoryIdentity, &Asks) {
        (&self.directory, &self.identity, &self.asks)
    }
}

/// What the user pressed below one of the two questions, and whether that is a yes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectAnswer {
    Load(bool),
    Run(bool),
}

impl ProjectAnswer {
    /// What of the question it was pressed in it counts for.
    pub const fn depends_on(self) -> &'static [DrawnFor] {
        match self {
            Self::Load(_) | Self::Run(_) => &[DrawnFor::Project],
        }
    }
}

/// What there is to ask about a project, as far as that can be told now.
type Asked = Result<Option<ProjectQuestion>, CustomizationError>;

/// How far a window is with the project of its chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectAsked {
    /// The project that was looked at since the window came into it.
    entered: Option<CanonicalDirectory>,
    question: Known<Option<ProjectQuestion>>,
    /// When it is looked at again, which could not be read.
    again: Option<MonotonicInstant>,
    /// The user is asked: in the first chat of the window there, or because they turned a plugin of it on.
    is_asked: bool,
    /// The page of the extensions offers to trust it.
    is_offered: bool,
}

impl ProjectAsked {
    /// What the user is asked, over the page.
    pub fn question(&self) -> Option<&ProjectQuestion> {
        self.known().filter(|known| self.is_asked && known.asks.is_asked())
    }

    /// What is known of it, asked or not.
    pub const fn known(&self) -> Option<&ProjectQuestion> {
        self.question.get().as_ref()
    }

    pub const fn is_unread(&self) -> bool {
        self.question.is_unread()
    }

    /// The window is in `folder` now, if in any. Whether it asked about another one, which is over.
    fn is_in(&mut self, folder: Option<&CanonicalDirectory>) -> bool {
        let is_it = |own: &CanonicalDirectory| Some(own) == folder;
        let is_same =
            self.entered.as_ref().is_none_or(is_it) && self.known().is_none_or(|known| is_it(&known.directory));
        !is_same && std::mem::take(self).question().is_some()
    }

    /// Whether the first chat there `has_begun`, and whether the page of the extensions `offers` to trust it. Where
    /// one of them is news it is looked at anew.
    fn follow(&mut self, has_begun: bool, offers: bool) {
        if has_begun && !self.is_asked {
            *self = Self::default();
        } else if offers && !self.is_offered {
            self.entered = None;
        }
        (self.is_asked, self.is_offered) = (self.is_asked || has_begun, offers);
    }

    /// Whether it is to be looked at `now`. What is asked already the user answers first.
    fn is_due(&self, now: MonotonicInstant) -> bool {
        self.entered.is_none() || self.question().is_none() && self.again.is_some_and(|again| again <= now)
    }

    /// Returns whether the user is to hear that it cannot be read.
    fn take(&mut self, asked: Asked, now: MonotonicInstant) -> bool {
        self.again = asked.is_err().then(|| later(now, AGAIN_SECONDS));
        self.question.take(asked, || None)
    }

    /// `folder` was looked at, with what is `asked` about it. A question that is there already is asked with what the
    /// folder has now, and still says that its answer was not kept. Returns as [`Self::take`]; where it is only
    /// offered the page says so itself.
    fn was_read(&mut self, folder: &CanonicalDirectory, asked: Asked, now: MonotonicInstant) -> bool {
        let has_failed = self.known().is_some_and(|asked| asked.has_failed);
        let asked = asked.map(|asked| asked.map(|asked| ProjectQuestion { has_failed, ..asked }));
        self.entered.as_ref() == Some(folder) && self.take(asked, now) && self.is_asked
    }

    /// The answer about `folder` was kept, with what is asked about it `next`, or not: then the folder is read
    /// again, which may be another one by now.
    fn was_answered(&mut self, folder: &CanonicalDirectory, kept: Option<&Asked>, now: MonotonicInstant) {
        let Some(asked) = self.question.get_mut().as_mut().filter(|asked| asked.directory == *folder) else { return };
        match kept {
            Some(next) => {
                self.question = Known::default();
                self.take(next.clone(), now);
            }
            None => (asked.is_busy, asked.has_failed, self.entered) = (false, self.is_asked, None),
        }
    }
}

/// The folder at `path`, if there is one.
fn folder_at(path: &Path) -> Result<Option<DirectoryIdentity>, Unread> {
    match directory_identity(path) {
        Ok(folder) => Ok(Some(folder)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        Err(_) => Err(Unread),
    }
}

/// The folder `project` and what it brings along, if it is there. The extension of the engine takes nothing of a
/// project whose own folder is a link, nor of the home of the user.
fn read_project(project: &CanonicalDirectory) -> Result<Option<(DirectoryIdentity, ProjectExtensions)>, Unread> {
    let folder = Path::new(project.as_str());
    let Some(identity) = folder_at(folder)? else { return Ok(None) };
    let own = folder.join(PROJECT_FOLDER);
    let is_home = user_home().is_ok_and(|home| directory_identity(&home).is_ok_and(|home| home == identity));
    if folder_at(&own)?.is_none_or(|found| found.canonical != own || is_home) {
        return Ok(Some((identity, ProjectExtensions::default())));
    }
    let settings = match read_named_file(&own.join(PROJECT_SETTINGS), SETTINGS_CAP) {
        Ok((_, content)) => parse_jsonc(&content).ok(),
        Err(PreviewReadError::NotFound) => None,
        Err(_) => return Err(Unread),
    };
    let plugins = folder_at(&own.join(PROJECT_PLUGINS))?.map(|folder| read_plugins(&folder.canonical));
    let plugins = plugins.transpose()?.unwrap_or_default();
    Ok(Some((identity, ProjectExtensions::read(settings.as_ref(), plugins))))
}

/// The files in `folder`, where a project keeps its plugins. The engine runs none that is a link.
fn read_plugins(folder: &Path) -> Result<Vec<ProjectPlugin>, Unread> {
    let root = folder.to_str().and_then(|folder| CanonicalDirectory::new(folder).ok()).ok_or(Unread)?;
    let rows = match list_tree(&root, &BTreeSet::new()) {
        Ok(rows) => rows,
        Err(ContainmentError::Missing) => Vec::new(),
        Err(_) => return Err(Unread),
    };
    if rows.iter().any(|row| matches!(row.kind, TreeRowKind::Omitted { .. } | TreeRowKind::Unreadable)) {
        return Err(Unread);
    }
    let files = rows.into_iter().filter(|row| row.kind == TreeRowKind::File).filter_map(|row| {
        let place = folder.join(&row.name);
        match resolve_contained_file(folder, Path::new(&row.name)) {
            Ok(real) if real.file == place => {
                Some(Ok(ProjectPlugin::new(row.name, place.to_str().unwrap_or_default())))
            }
            Ok(_) | Err(ContainmentError::Missing | ContainmentError::Outside | ContainmentError::NotAFile) => None,
            Err(ContainmentError::Io(_)) => Some(Err(Unread)),
        }
    });
    files.collect()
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
    fn question(&self, host: &Mutex<ExtensionsHost>) -> Asked {
        let (identity, found) = match read_project(&self.folder).map(Option::unzip) {
            Ok((identity, found)) => (identity, Ok(found.unwrap_or_default())),
            Err(unread) => (None, Err(unread)),
        };
        let host = host.lock().unwrap_or_else(PoisonError::into_inner);
        let asks = host.project_question(&self.folder, found, self.language)?;
        Ok(identity.zip(asks).map(|(identity, asks)| self.asked(identity, asks)))
    }

    fn asked(&self, identity: DirectoryIdentity, asks: Asks) -> ProjectQuestion {
        let (project, directory) = (self.project.clone(), self.folder.clone());
        ProjectQuestion { project, directory, identity, asks, is_busy: false, has_failed: false }
    }

    /// The question whether the plugin that is the package `id` may run.
    fn question_of(&self, id: &PackageId) -> Result<ProjectQuestion, CustomizationError> {
        let read = read_project(&self.folder).map_err(|Unread| CustomizationError::ProjectUnread)?;
        let asked = read.and_then(|(identity, found)| {
            let plugin = found.plugins.into_iter().find(|plugin| plugin.package().as_ref() == Some(id))?;
            Some(self.asked(identity, Asks::ToRun(vec![plugin])))
        });
        asked.ok_or(CustomizationError::PluginGone)
    }
}

/// Tells every window that asks about `folder` what became of the answer: what is asked next when it was `kept`.
fn project_answered(own: &mut Own<'_, ExtensionsScope>, folder: &CanonicalDirectory, kept: Option<&Asked>) {
    let now = own.clock.monotonic();
    for window in own.windows() {
        if let Some(page) = own.window(window) {
            page.project.was_answered(folder, kept, now);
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
        if self.extensions.ledger() != ReadingState::Known {
            return;
        }
        let now = self.kernel.clock.monotonic();
        for window in self.windows.ids() {
            let chat = self.windows.get(&window).and_then(|state| state.chat.as_ref());
            let (folder, has_begun) =
                chat.map_or((None, false), |chat| (Some(chat.directory.clone()), chat.session.is_some()));
            let offers = self.windows.get(&window).is_some_and(|state| state.shows(Surface::Customization))
                && self.chat_project(window).is_some_and(|(id, ..)| self.extensions.view.awaits_trust(&id));
            let mut own = self.own::<ExtensionsScope>();
            let Some(page) = own.window(window) else { continue };
            let is_over = page.project.is_in(folder.as_ref());
            page.project.follow(has_begun, offers);
            let is_due = (has_begun || offers) && page.project.is_due(now);
            if is_over {
                self.windows.redraw(window);
            }
            if is_due {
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
            let asked = of.question(&host);
            Box::new(move |own: &mut Own<'_, ExtensionsScope>, _, _: &mut Effects| {
                let (now, unread) = (own.clock.monotonic(), asked.as_ref().err().cloned());
                let is_news = own.window(window).is_some_and(|page| page.project.was_read(&of.folder, asked, now));
                unread.filter(|_| is_news).map(HostError::from)
            })
        });
        if self.submit(look.within(&[Scope::Window]).asked_in(window)).is_ok()
            && let Some(page) = self.own::<ExtensionsScope>().window(window)
        {
            (page.project.entered, page.project.again) = (Some(directory), None);
        }
    }

    /// Has `window` ask whether the plugin of its project that is the package `id` may run.
    pub(super) fn ask_to_run(&mut self, window: WindowId, id: PackageId) -> Result<(), HostError> {
        let of = self.asked_project(window).ok_or(HostError::NoWorkspace)?;
        let look = Job::on(self.extensions.outside_lane(LaneName::Host), move || {
            let asked = of.question_of(&id);
            Box::new(move |own: &mut Own<'_, ExtensionsScope>, _, _: &mut Effects| {
                match (asked, own.window(window)) {
                    (Ok(asked), Some(page)) => {
                        (page.project.question, page.project.is_asked) = (Some(asked).into(), true);
                    }
                    (Ok(_), None) => {}
                    (Err(error), _) => return Some(error.into()),
                }
                None
            })
        });
        Ok(self.submit(look.within(&[Scope::Window]).asked_in(window))?)
    }

    /// Keeps what the user of `window` decided about the project of its chat, for every window that is in it. The
    /// folder and what it brings along are read again before it is trusted: where that is not what was drawn nothing is
    /// kept, and what is there now is shown.
    pub(in crate::application) fn answer_project_question(
        &mut self,
        window: WindowId,
        answer: ProjectAnswer,
    ) -> Result<(), HostError> {
        let language = language(self.kernel.locale);
        self.windows.redraw(window);
        let Some(page) = self.windows.get(&window).map(|state| state.parts.extensions()) else { return Ok(()) };
        let Some(asked) = page.project.known().filter(|asked| !asked.is_busy) else { return Ok(()) };
        // What the page of the extensions offers has no place of its own to say that it went wrong.
        let (asked, is_asked) = (asked.clone(), page.project_question().is_some());
        let of = AskedProject { project: asked.project.clone(), folder: asked.directory.clone(), language };
        let lost = of.folder.clone();
        let (host, now) = (Arc::clone(&self.extensions.host), self.kernel.clock.now_utc());
        let keep = Job::on(LaneName::Host, move || {
            let is_same = match answer {
                ProjectAnswer::Load(true) => {
                    let found = of.question(&host);
                    found.is_ok_and(|found| found.is_some_and(|found| found.is_about() == asked.is_about()))
                }
                _ => directory_identity(Path::new(of.folder.as_str())).is_ok_and(|now| now == asked.identity),
            };
            let (project, directory) = (of.project.clone(), of.folder.clone());
            let (kept, look) = act_and_look(&host, |host| {
                match (&asked.asks, answer) {
                    _ if !is_same => Ok(false),
                    (Asks::ToLoad(_), ProjectAnswer::Load(yes)) => {
                        let decision = if yes { TrustDecision::Trusted } else { TrustDecision::Denied };
                        host.decide_project_trust(project, directory, decision, now).map(|()| true)
                    }
                    (Asks::ToRun(plugins), ProjectAnswer::Run(yes)) => {
                        host.decide_project_plugins(&project, &directory, plugins, yes, now).map(|_| true)
                    }
                    // It was given to the question before.
                    (Asks::ToLoad(_), ProjectAnswer::Run(_)) | (Asks::ToRun(_), ProjectAnswer::Load(_)) => Ok(false),
                }
            });
            let (is_kept, failed) = kept.map_or_else(|failed| (false, Some(failed)), |is_kept| (is_kept, None));
            let kept = is_kept.then(|| of.question(&host));
            Box::new(move |own: &mut Own<'_, ExtensionsScope>, _, effects: &mut Effects| {
                own.changed(look, effects);
                project_answered(own, &of.folder, kept.as_ref());
                match (kept, said(answer).filter(|_| is_asked)) {
                    (Some(Ok(None)), Some(said)) => effects.raise(ShellEffect::Say(window, said)),
                    // The answer counts, and nobody knows whether there is more to ask.
                    (Some(Err(unread)), _) => return Some(unread.into()),
                    _ => {}
                }
                failed.filter(|_| !is_asked).map(HostError::from)
            })
        });
        let keep = keep.asked_in(window).within(&[Scope::Window]).lost_untold().if_lost(move |own, _, effects| {
            project_answered(own, &lost, None);
            effects.look_again(ExtensionsEffect::LookAgain);
        });
        self.submit(keep)?;
        if let Some(asked) =
            self.own::<ExtensionsScope>().window(window).and_then(|page| page.project.question.get_mut().as_mut())
        {
            (asked.is_busy, asked.has_failed) = (true, false);
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "../../../../../tests/unit/project_reads.rs"]
mod tests;
