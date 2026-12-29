//! The search over everything a window can open, above its page. What is on this computer is there at once; the
//! files of the folder come from the engine, one search at a time.

use codepuppy_ui::components::{PaletteState, moved, palette_row_key, ranked};
use codepuppy_ui::host::KeyPlatform;
use codepuppy_ui::{Column, CommandRegistry, I18nCatalog};
use feature_customization::Shown;
use feature_workspace::FeatureAction as WorkspaceAction;

use super::*;
use crate::bindings::palette::{
    self as palette_binding, PALETTE, PaletteEntry, PalettePress, PaletteRows, PaletteTarget,
};
use crate::composition::engine::EngineDemand;
use crate::shell::SystemAsk;

/// The search keeps nothing beside what each window has open.
#[derive(Default)]
pub(super) struct PaletteScope {}

#[derive(Default)]
pub(crate) struct PaletteWindow {
    open: Option<OpenPalette>,
}

impl WindowPart for PaletteWindow {
    /// The files are searched for once more: what was on its way was for nobody.
    fn take_back(&mut self, left: Self, _: bool) {
        let left = left.open.map(|open| OpenPalette { files: FileSearch::default(), ..open });
        self.open = self.open.take().or(left);
    }
}

/// The search one window has open.
#[derive(Default)]
struct OpenPalette {
    query: String,
    /// What is shown, in this order, and which of it Return opens.
    rows: Vec<PaletteEntry>,
    active: usize,
    files: FileSearch,
    /// The state of the host it was last filled from.
    filled_at: u64,
}

/// The search for files. While the next one runs, what the last one found stays.
#[derive(Default)]
struct FileSearch {
    /// Where was looked, and what for.
    of: Option<(CanonicalDirectory, String)>,
    found: Vec<String>,
    has_failed: bool,
    is_running: bool,
}

impl PaletteWindow {
    /// What is typed in the search, while it is open.
    pub(crate) fn query(&self) -> Option<&str> {
        self.open.as_ref().map(|open| open.query.as_str())
    }

    /// Where its rows lead now.
    pub(crate) fn rows(&self) -> Option<PaletteRows> {
        let OpenPalette { query, rows, active, .. } = self.open.as_ref()?;
        let targets = rows.iter().map(|(_, target)| target.clone()).collect();
        Some(PaletteRows { query: query.clone(), targets, active: *active })
    }

    pub(super) fn view(&self) -> Option<Node> {
        let open = self.open.as_ref()?;
        let state = match &open.files {
            _ if open.query.trim().is_empty() => PaletteState::Start,
            files if files.has_failed => PaletteState::Failed { is_busy: files.is_running },
            files if files.is_running => PaletteState::Searching,
            _ => PaletteState::Nothing,
        };
        Some(palette_binding::view(&open.query, &open.rows, open.active, state))
    }
}

/// What came of something the search asked for.
pub(super) enum PaletteEffect {
    /// The engine answered: the list changed, and what was typed meanwhile is looked for.
    FilesLooked(WindowId),
}

impl HostCore {
    pub(super) fn palette_effect(&mut self, effect: PaletteEffect) -> Result<(), HostError> {
        let PaletteEffect::FilesLooked(window) = effect;
        self.look_for_palette_files(window);
        self.fill_palette(window);
        Ok(())
    }

    /// Opens the search of `window`, empty. One that is open stays as it is.
    pub(super) fn open_palette(&mut self, window: WindowId) -> Result<(), HostError> {
        let mut own = self.own::<PaletteScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        if part.open.is_none() {
            part.open = Some(OpenPalette::default());
            self.fill_palette(window);
        }
        Ok(())
    }

    fn close_palette(&mut self, window: WindowId) {
        if let Some(part) = self.own::<PaletteScope>().window(window) {
            part.open = None;
        }
        self.windows.redraw(window);
    }

    pub(super) fn type_palette(&mut self, window: WindowId, query: String) {
        let mut own = self.own::<PaletteScope>();
        let Some(open) = own.window(window).and_then(|part| part.open.as_mut()) else { return };
        if open.query.trim() != query.trim() {
            (open.files.has_failed, open.active) = (false, 0);
        }
        open.query = query;
        self.look_for_palette_files(window);
        self.fill_palette(window);
    }

    /// Shows what fits what is typed in `window`. When that is something else than before, the first is active,
    /// unless the user chose another one that is still there.
    fn fill_palette(&mut self, window: WindowId) {
        let Some(state) = self.windows.get(&window) else { return };
        let Some(open) = &state.parts.palette().open else { return };
        let catalog = I18nCatalog::new(state.summary.locale);
        let mut all = self.palette_entries(window, state, &catalog);
        if !open.query.trim().is_empty() {
            all.extend(palette_binding::files(&open.files.found, &catalog));
        }
        let (items, targets): (Vec<_>, Vec<_>) = all.into_iter().unzip();
        let shown = ranked(&open.query, &items);
        let mut all: Vec<Option<PaletteEntry>> = items.into_iter().zip(targets).map(Some).collect();
        let rows: Vec<PaletteEntry> = shown.into_iter().filter_map(|at| all.get_mut(at)?.take()).collect();
        let filled_at = self.kernel.generation;
        if let Some(open) = self.own::<PaletteScope>().window(window).and_then(|part| part.open.as_mut()) {
            open.filled_at = filled_at;
            if open.rows != rows {
                let chosen = open.rows.get(open.active).filter(|_| open.active > 0);
                let still = chosen.and_then(|chosen| rows.iter().position(|row| row.1 == chosen.1));
                (open.rows, open.active) = (rows, still.unwrap_or_default());
            }
        }
        self.windows.redraw(window);
    }

    /// Everything on this computer the search of `window` finds.
    fn palette_entries(&self, window: WindowId, state: &WindowState, catalog: &I18nCatalog) -> Vec<PaletteEntry> {
        let chats = self.conversation.snapshot();
        let projects = chats.projects(&self.shell.layout().archived_projects, |_| usize::MAX);
        let now = self.kernel.clock.now_utc();
        let offset = self.shell.offset_at(now);
        let can_run = |command| match command {
            Command::RailToggle => state.is_in_chat(),
            Command::ConversationStop => self.has_to_stop(window),
            _ => true,
        };
        let settings = self.settings.shared_snapshot();
        let keybinds = settings.ui.as_ref().map(|ui| ui.value.keybinds.clone()).unwrap_or_default();
        let registry = CommandRegistry::from_overrides(&keybinds);
        let shortcut = |command| registry.shortcut_label(command, KeyPlatform::current());
        let installed = self.extensions.view().packages.iter().map(|row| &row.package);
        let mut all = palette_binding::settings(catalog);
        all.extend(palette_binding::chats(&projects, now, offset, catalog));
        all.extend(palette_binding::extensions(installed, customization::language(catalog.locale()), catalog));
        all.extend(palette_binding::problems(self.problem_views(state), catalog));
        all.extend(palette_binding::commands(can_run, shortcut, catalog));
        all
    }

    /// Has the engine look for the files `window` searches for now, unless it looks already.
    fn look_for_palette_files(&mut self, window: WindowId) {
        let folder = self.windows.get(&window).and_then(|state| state.chat.as_ref()).map(|chat| chat.directory.clone());
        let engine = self.server.engine().cloned();
        let mut own = self.own::<PaletteScope>();
        let Some(open) = own.window(window).and_then(|part| part.open.as_mut()) else { return };
        let query = open.query.trim().to_owned();
        let (Some(folder), Some(engine), false) = (folder, engine, query.is_empty()) else {
            open.files = FileSearch::default();
            return;
        };
        let of = (folder, query);
        if open.files.is_running || open.files.of.as_ref() == Some(&of) {
            return;
        }
        (open.files.of, open.files.is_running) = (Some(of.clone()), true);
        let look = move || -> Settle<PaletteScope> {
            let (folder, query) = &of;
            let demand = EngineDemand::user("palette.files");
            let found = engine.on_connection(demand, |connection| connection.files_named(folder, query).ok()).flatten();
            Box::new(move |own, _, effects| {
                // Another search was opened since, or nothing is searched for any more.
                if let Some(files) = own.files(window).filter(|files| files.of.as_ref() == Some(&of)) {
                    files.has_failed = found.is_none();
                    files.found = found.unwrap_or_default();
                    files.is_running = false;
                    effects.raise(PaletteEffect::FilesLooked(window));
                }
                None
            })
        };
        let look = Job::on(LaneName::Engine, look).asked_in(window).lost_untold().if_lost(move |own, _, _| {
            if let Some(files) = own.files(window) {
                (files.has_failed, files.is_running) = (true, false);
            }
        });
        if self.submit(look).is_err()
            && let Some(files) = self.own::<PaletteScope>().files(window)
        {
            (files.has_failed, files.is_running) = (true, false);
        }
    }

    /// What an open search finds changed: a chat was deleted or got another name, an extension was removed.
    pub(super) fn follow_palette(&mut self) {
        for window in self.windows.ids() {
            let open = self.windows.get(&window).and_then(|state| state.parts.palette().open.as_ref());
            if open.is_some_and(|open| open.filled_at != self.kernel.generation) {
                self.look_for_palette_files(window);
                self.fill_palette(window);
            }
        }
    }
}

impl Own<'_, PaletteScope> {
    fn files(&mut self, window: WindowId) -> Option<&mut FileSearch> {
        Some(&mut self.window(window)?.open.as_mut()?.files)
    }
}

impl DesktopHost {
    /// Takes a press or a key in the search of `window`.
    pub(super) fn palette_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let Some(press) = palette_binding::press(intent) else { return Ok(()) };
        let target = {
            let mut core = self.core.borrow_mut();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let (rows, drawn) = (state.parts.palette().rows(), state.pressed(|drawn| drawn.palette.as_ref()).cloned());
            let mut own = core.own::<PaletteScope>();
            let Some(open) = own.window(window).and_then(|part| part.open.as_mut()) else { return Ok(()) };
            match press {
                PalettePress::Open(at) => {
                    let target = rows.and_then(|rows| rows.pressed(drawn.as_ref(), at).cloned());
                    if target.is_some() {
                        core.close_palette(window);
                    }
                    target
                }
                PalettePress::Move(step) => {
                    open.active = moved(open.active, step, open.rows.len());
                    let row = palette_row_key(PALETTE, open.active);
                    core.windows.ask_system(window, SystemAsk::Reveal(row));
                    None
                }
                PalettePress::Point(at) => {
                    open.active = at.min(open.rows.len().saturating_sub(1));
                    None
                }
                PalettePress::Retry => {
                    open.files.of = None;
                    core.look_for_palette_files(window);
                    None
                }
                PalettePress::Close => {
                    core.close_palette(window);
                    None
                }
            }
        };
        self.core.borrow_mut().windows.redraw(window);
        target.map_or(Ok(()), |target| self.open_found(window, target))
    }

    /// Goes where an entry of the search leads.
    fn open_found(&self, window: WindowId, target: PaletteTarget) -> Result<(), HostError> {
        match target {
            PaletteTarget::Place(target) => {
                let is_chat = matches!(target, SidebarTarget::Chat(_));
                self.go_to_target(window, target)?;
                if is_chat {
                    let mut core = self.core.borrow_mut();
                    core.windows.ask_system(window, SystemAsk::Focus(feature_conversation::COMPOSER));
                }
            }
            PaletteTarget::File(path) => {
                self.set_surface(window, Surface::Conversation);
                self.show_column(window, Column::Rail, true);
                self.workspace_action(window, WorkspaceAction::OpenFile { path })?;
            }
            PaletteTarget::Extension(channel, item) => {
                self.set_surface(window, Surface::Customization);
                self.customization_action(window, CustomizationAction::SelectChannel(channel))?;
                self.customization_action(window, CustomizationAction::Show(Shown::Package(item)))?;
            }
            PaletteTarget::Problem(problem) => self.solve_problem(window, &problem, false)?,
            PaletteTarget::Command(command) => self.run_command(window, command)?,
        }
        Ok(())
    }
}
