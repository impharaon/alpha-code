//! Shell: Rune events and view assembly. Every window is a [`WindowShell`] over the shared
//! [`DesktopHost`]: its view draws the frame the application projected, its poll applies finished
//! background work and its key and input-method hooks hand events to the application's input
//! routing, as it does pasted text and dropped files. Presses on a page go to that page's intent
//! handler and the host keeps how each was taken; nothing here decides anything.
//!
//! What the operating system sends a running application arrives here too: links, later launches,
//! menu entries and closed windows. The windows of a live application share one [`Screen`], and every
//! window the host has is put on it, whichever way it was opened.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{AccountEpoch, SurfaceMode, WindowId};
use codepuppy_contracts::system::SystemFailure;
use codepuppy_extensions::start::StartId;
use codepuppy_platform::{HostTarget, host_target};
use codepuppy_session::DraftKey;
use codepuppy_ui::frame::{NARROW_WINDOW, RAIL_KEY, TITLE_BAR_HEIGHT, TRAFFIC_LIGHTS};
use codepuppy_ui::host::{
    AboutPanel, App, AppHandle, AppSpec, ClipboardContent, CloseResponse, Cx, El, Env, FileDialogOptions, Ime, Key,
    KeyEvent, KeyPlatform, MenuItem, Mods, PasteContentHandler, PowerEvent, Runtime, Titlebar, Tx, WindowSpec, col,
    open_window,
};
use codepuppy_ui::system::{FailureKind, choose_files, choose_place, copy_png, open_page, power_change};
use codepuppy_ui::{
    ApprovalEscapeOutcome, Column, ColumnSlot, Command, CommandRegistry, DesktopMenu, DesktopTheme, I18nCatalog,
    IconName, Locale, Message, ModeButton, NativeSlots, Node, NoticeSlot, PageSlot, RailToggle, RenderContext,
    UiIntent, WindowFrame, WindowParts, dress_app, floating_bottom, key_in_place, name_menus, press_scope, render_node,
    render_node_in, window_frame,
};
use feature_settings::SettingsTextField;

use crate::application::background::TICK_EVERY;
use crate::application::cloud::tasks::TaskKey;
use crate::application::pages::Place;
use crate::application::system::broken::{Step, holds_a_page, unless_it_fails};
use crate::application::{DesktopHost, Frame, HostError, LinkOutcome, OpenFrame};
use crate::bindings::gone;
use crate::bootstrap::LaterLaunch;
use crate::navigation::Surface;
use crate::windows::{PageTextField, WINDOW_SIZE};

mod wallet;

pub use self::wallet::{WALLET_SIZE, WalletShell};

/// What only the window itself can have the system do. The application leaves it for its next poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SystemAsk {
    /// This text goes to the clipboard. Of what was said in a chat the window says what became of it.
    Copy { text: String, is_chat: bool },
    /// The version of this build goes to the clipboard; the menu of the account says so.
    CopyVersion(String),
    /// Why a sign-in failed goes to the clipboard; its dialog says so.
    CopyDiagnosis(String),
    /// The browser opens this address.
    OpenLink(String),
    /// What is keyed so gets the keyboard, as soon as it is shown.
    Focus(&'static str),
    /// The same for a row of a list, or a part of one, which is scrolled into view.
    FocusPart(String),
    /// The row with this key gets the keyboard, in the middle of what is seen of its list. The path leads to it.
    Centre { path: String, row: String },
    /// What is keyed so is scrolled into view.
    Reveal(String),
    /// The window goes full screen, or comes back.
    FullScreen,
    /// The picture goes on the clipboard, as the PNG it is.
    CopyPicture(Vec<u8>),
    /// The user chooses a folder, beginning in `start`.
    ChooseFolder { start: Option<PathBuf> },
    /// The user chooses the file of a skill, an agent or connectors to take over.
    ChooseImport,
    /// The user chooses the folder for what this task in the cloud makes.
    TaskFolder { task: TaskKey, title: Message },
    /// The user chooses the folder of an extension.
    ExtensionFolder,
    /// The user chooses the folder in which the connector works from now on whose start this is, instead of the one it
    /// says it works in.
    ConnectorFolder(StartId, Option<String>),
    /// The user chooses a project and then files of it, which go with this task to the cloud.
    TaskFiles { task: TaskKey },
    /// The user says where a copy of `file` goes, which is called `name` to begin with.
    SaveCopy { file: codepuppy_workspace::DraftKey, name: String },
    /// The user says where a file called `name` goes, and it holds `text`. `failed` is said when it is not there.
    SaveText { name: String, text: String, failed: Message },
    /// The user says where the picture at `address` goes, which is called `name` to begin with.
    SavePicture { name: String, file: Arc<[u8]> },
    /// The user says where `wanted` goes, beginning in `directory` and called `name` unless they say otherwise.
    Place { wanted: Placed, title: String, directory: PathBuf, name: String },
    /// The application quits.
    Quit,
}

/// What a function of the application makes a file of, once the user said where it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placed {
    Logs,
    /// A copy of the database of the chats.
    Chats,
}

/// How long quitting waits for the host's background work and the engines it started.
const QUIT_WITHIN: Duration = Duration::from_secs(10);

/// How long what waits for the first frame of a window waits at most.
const DRAWN_WITHIN: Duration = Duration::from_secs(5);

/// Title of a headless window; nothing shows it.
const HEADLESS_TITLE: &str = "Code Puppy (headless)";

/// How long macOS takes to bring a window back from its full-screen space. One that is hidden sooner
/// leaves that space behind, black and empty.
const LEAVES_FULL_SCREEN_WITHIN: Duration = Duration::from_secs(1);

/// The window of the website's pages that is on the screen.
type ShownWallet = (WindowId, AppHandle<WalletShell>);

/// The windows of a live application as the operating system has them, by the window of the host each
/// one shows. All of them share it. A headless window has none and reaches no operating system.
#[derive(Clone)]
struct Screen {
    title: &'static str,
    windows: Arc<Mutex<BTreeMap<WindowId, AppHandle<WindowShell>>>>,
    /// Closed windows that still leave full screen, and when each is hidden.
    leaving: Arc<Mutex<BTreeMap<WindowId, Instant>>>,
    /// The window of the website's pages about the account. It is beside the others: the last of them is
    /// closed as if it were not there.
    wallet: Arc<Mutex<Option<ShownWallet>>>,
    /// A window that quit has shut the host down.
    ended: Arc<AtomicBool>,
}

impl Screen {
    fn new(title: &'static str) -> Self {
        let (windows, leaving, wallet, ended) = Default::default();
        Self { title, windows, leaving, wallet, ended }
    }

    fn windows(&self) -> MutexGuard<'_, BTreeMap<WindowId, AppHandle<WindowShell>>> {
        self.windows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs the poll of every window, a hidden one's too. Any thread may call it; it waits for none.
    fn wake(&self) {
        self.windows().values().for_each(AppHandle::wake);
        if let Some((_, wallet)) = &*self.wallet() {
            wallet.wake();
        }
    }

    fn wallet(&self) -> MutexGuard<'_, Option<ShownWallet>> {
        self.wallet.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has the window of the website's pages on the screen for as long as `host` has it, and in front of the
    /// others whenever somebody asked for a page.
    fn follow_wallet(&self, host: &DesktopHost) {
        let wanted = host.wallet_window();
        let mut shown = self.wallet();
        if let Some((_, gone)) = shown.take_if(|(window, _)| Some(*window) != wanted) {
            gone.close();
        }
        let Some(window) = wanted else { return };
        let comes_forward = host.take_wallet_forward(window);
        match &*shown {
            Some((_, wallet)) if comes_forward => wallet.open(),
            Some((_, wallet)) if host.is_wallet_stale(window) => wallet.wake(),
            Some(_) => {}
            None => {
                let app = WalletShell::new(host.clone(), window).on_screen(self.clone());
                *shown = Some((window, app.handle()));
                open_window(WindowSpec::from_app(format!("wallet-{}", window.get()), app));
            }
        }
    }

    /// The user closed the window of the website's pages, or it was closed here.
    fn wallet_gone(&self, window: WindowId) {
        self.wallet().take_if(|(shown, _)| *shown == window);
    }

    fn leaving(&self) -> MutexGuard<'_, BTreeMap<WindowId, Instant>> {
        self.leaving.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows `window`, whether it was hidden, minimized or behind another application, or was about to
    /// be hidden.
    fn bring_forward(&self, window: WindowId) {
        self.keep(window);
        if let Some(handle) = self.windows().get(&window) {
            handle.open();
        }
    }

    /// Hides `window` now.
    fn hide(&self, window: WindowId) {
        self.keep(window);
        if let Some(handle) = self.windows().get(&window) {
            handle.hide();
        }
    }

    /// Hides `window` once it left full screen, unless it is brought back sooner.
    fn hide_after_full_screen(&self, window: WindowId) {
        self.leaving().insert(window, Instant::now() + LEAVES_FULL_SCREEN_WITHIN);
    }

    /// Hides `window` if it is due.
    fn hide_when_due(&self, window: WindowId) {
        if self.leaving().get(&window).is_some_and(|at| *at <= Instant::now()) {
            self.hide(window);
        }
    }

    /// Takes back that `window` is about to be hidden.
    fn keep(&self, window: WindowId) {
        self.leaving().remove(&window);
    }

    /// The window that speaks for the application: the newest one shown, or the newest.
    fn front(&self) -> Option<WindowId> {
        let windows = self.windows();
        let shown = windows.iter().rev().find(|(_, handle)| handle.is_visible());
        shown.or_else(|| windows.iter().next_back()).map(|(window, _)| *window)
    }

    /// Whether another window than `window` is shown.
    fn shows_another(&self, window: WindowId) -> bool {
        self.windows().iter().any(|(other, handle)| *other != window && handle.is_visible())
    }
}

/// The application quits. Every window of `screen` hears it; the `host` they share ends once.
fn quits(host: &DesktopHost, screen: Option<&Screen>, finished: impl FnOnce() + 'static) {
    if screen.is_none_or(|screen| !screen.ended.swap(true, Ordering::AcqRel)) {
        host.end(QUIT_WITHIN, finished);
    }
}

/// Whether closing a window on `target` only hides it. macOS keeps an application whose last window
/// closed, and its Dock icon shows that window again with everything on it (#1753); the schedule goes
/// on meanwhile. Elsewhere nothing would be left to bring it back with, so the application ends.
fn closes_by_hiding(target: HostTarget, shows_another: bool) -> bool {
    target == HostTarget::MacOs && !shows_another
}

/// A text a window edits. A draft is told apart by its chat, so nothing of one chat reaches another.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum EditedField {
    Setting(SettingsTextField),
    Search,
    Page(PageTextField),
    Draft(DraftKey),
}

/// Where an edit of a text comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditOrigin {
    /// A key or an input method, whether it wrote anything or not.
    Typed,
    /// A key that takes text away.
    Erased,
    Pasted,
}

/// What the last edit of a text did, to tell what the next one continues.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LastEdit {
    Typed,
    Erased,
    Pasted,
    /// The selected text went for what comes next.
    Replaced,
}

/// The focused element, the field it edits and the text in it.
type FocusedText = (String, EditedField, String);

/// Editing of the text field that has the focus of one window: whether all its text is selected, and
/// the steps an undo goes back. It is about that field and that text only: when another field takes
/// the focus, or the text changes by anything but an edit here, it starts over. The application's
/// input routing does the edits; this remembers them.
#[derive(Clone, Default)]
pub(crate) struct TextEditing {
    field: Option<(String, EditedField)>,
    /// The text as the last edit left it.
    text: String,
    selected: bool,
    /// The key of the field that was written in last, whatever has the focus since.
    written: Option<String>,
    /// The text before each step, oldest first.
    steps: Vec<String>,
    last: Option<LastEdit>,
}

impl TextEditing {
    pub(crate) const fn has_field(&self) -> bool {
        self.field.is_some()
    }

    /// Selects all the text; there is nothing to select in an empty field.
    pub(crate) const fn select_all(&mut self) {
        self.selected = !self.text.is_empty();
    }

    pub(crate) const fn deselect(&mut self) {
        self.selected = false;
    }

    /// The key of the field whose text is selected.
    fn selected_key(&self) -> Option<&str> {
        self.field.as_ref().filter(|_| self.selected).map(|(key, _)| key.as_str())
    }

    /// Starts over unless `now` is the field and the text of the last edit.
    pub(crate) fn follow(&mut self, now: Option<FocusedText>) {
        let (field, text) = now.map(|(key, field, text)| ((key, field), text)).unzip();
        let text = text.unwrap_or_default();
        if self.field != field || self.text != text {
            *self = Self { field, text, written: self.written.take(), ..Self::default() };
        }
    }

    /// The field to put `text` in, which is its text from now on.
    pub(crate) fn replaced_with(&mut self, text: &str) -> Option<EditedField> {
        let (_, field) = self.field.as_ref()?;
        text.clone_into(&mut self.text);
        Some(field.clone())
    }

    /// Whether text is selected, and is now to be taken away; with `replacing`, what comes next takes
    /// its place and is the same step of an undo.
    pub(crate) fn erase_selected(&mut self, replacing: bool) -> bool {
        if self.selected {
            self.remember();
            self.selected = false;
            self.last = replacing.then_some(LastEdit::Replaced);
            return true;
        }
        false
    }

    /// The text one step back, if there is one.
    pub(crate) fn undo(&mut self) -> Option<String> {
        self.selected = false;
        self.last = None;
        self.steps.pop()
    }

    /// Remembers the text as it is. A key is not kept: one that was erased is gone.
    fn remember(&mut self) {
        if matches!(self.field, Some((_, EditedField::Page(field))) if field.is_secret()) {
            return;
        }
        self.steps.push(self.text.clone());
    }

    /// Takes what an edit from `origin` left. Letters typed after one another are one step up to the
    /// next space, and so are characters erased. Several characters an input method writes at once
    /// start a step, and what was pasted is a step of its own, a single character too.
    pub(crate) fn edited(&mut self, now: Option<FocusedText>, origin: EditOrigin) {
        let (key, text) = match now {
            Some((key, field, text)) if self.field == Some((key.clone(), field.clone())) => (key, text),
            other => return self.follow(other),
        };
        if text == self.text {
            return;
        }
        self.written = Some(key);
        let edit = match text.strip_prefix(self.text.as_str()) {
            Some(added) => {
                let mut typed = added.chars();
                let letter = typed.next().is_some_and(|first| !first.is_whitespace()) && typed.next().is_none();
                let edit = if origin == EditOrigin::Pasted { LastEdit::Pasted } else { LastEdit::Typed };
                let goes_on = letter && edit == LastEdit::Typed && self.last == Some(LastEdit::Typed);
                Some((edit, goes_on || self.last == Some(LastEdit::Replaced)))
            }
            None => (origin == EditOrigin::Erased).then_some((LastEdit::Erased, self.last == Some(LastEdit::Erased))),
        };
        match edit {
            Some((edit, continued)) => {
                if !continued {
                    self.remember();
                }
                self.last = Some(edit);
                self.text = text;
            }
            // Sent, applied or emptied: not an edit of the text.
            None => *self = Self { field: self.field.take(), text, ..Self::default() },
        }
    }
}

/// What a window showed when paths were dropped on it. They are for that, whatever it shows once they
/// are told apart.
pub(crate) struct DropTarget {
    /// The draft of its chat; `None` while it had no folder open.
    pub(crate) draft: Option<DraftKey>,
    pub(crate) account_epoch: AccountEpoch,
    /// How many new chats had become sessions by then. One that has since may be the one of `draft`.
    pub(crate) started: usize,
}

/// The folders and the files among dropped paths, each in the order they were dropped.
pub(crate) struct DroppedPaths {
    pub(crate) target: DropTarget,
    pub(crate) folders: Vec<PathBuf>,
    pub(crate) files: Vec<PathBuf>,
}

/// Where the application leaves the paths dropped on a window once it told them apart; the window's
/// next poll takes them.
pub(crate) type DropInbox = Arc<Mutex<Vec<DroppedPaths>>>;

/// Rune state of one window: the shared host, this window's id and the text it edits.
#[derive(Clone)]
pub struct WindowShell {
    host: DesktopHost,
    window: WindowId,
    /// Where the window is shown; `None` headless.
    screen: Option<Screen>,
    /// The user's own shortcuts the menu shows.
    menu_keybinds: BTreeMap<String, String>,
    /// The language of the menu.
    menu_locale: Locale,
    /// Whether the window filled its display when it was last drawn.
    full_screen: Cell<bool>,
    /// Editing of the text field that has the focus.
    editing: TextEditing,
    /// Files and folders dropped on the window, once they are told apart.
    dropped: DropInbox,
    /// Where the views of the operating system go in the window.
    slots: NativeSlots,
    /// A dialog for a file or a folder is open. The system has one at a time.
    has_dialog: bool,
    /// The window was drawn.
    drawn: Cell<bool>,
    /// What runs beside it from then on, and since when it waits.
    once_drawn: Option<(Instant, Arc<dyn Fn() + Send + Sync>)>,
}

impl WindowShell {
    pub(crate) fn new(host: DesktopHost, window: WindowId) -> WindowShell {
        let slots = NativeSlots::default();
        slots.hear_paste(PasteContentHandler::new(window_paste));
        if let Some(drawings) = host.drawings(window) {
            slots.draw_with(drawings);
        }
        WindowShell {
            host,
            window,
            screen: None,
            menu_keybinds: BTreeMap::new(),
            menu_locale: Locale::default(),
            full_screen: Cell::new(false),
            editing: TextEditing::default(),
            dropped: DropInbox::default(),
            slots,
            has_dialog: false,
            drawn: Cell::new(false),
            once_drawn: None,
        }
    }

    /// Has `work` run once, beside the window, when this has drawn its first frame. One nobody sees is not drawn, and then
    /// it runs after [`DRAWN_WITHIN`].
    pub(crate) fn once_drawn(&mut self, work: impl Fn() + Send + Sync + 'static) {
        self.once_drawn = Some((Instant::now(), Arc::new(work)));
    }

    /// Waits for this host's queued settings writes; off the frame path only.
    pub fn flush_settings(&self) {
        self.host.flush_settings();
    }

    /// Waits for this host's queued background work; off the frame path only.
    pub fn flush_background(&self) {
        self.host.flush_background();
    }

    pub const fn window(&self) -> WindowId {
        self.window
    }

    pub const fn host(&self) -> &DesktopHost {
        &self.host
    }

    /// Where the views of the operating system go in this window.
    pub const fn native_slots(&self) -> &NativeSlots {
        &self.slots
    }

    /// A headless Rune runtime of this window (tests and `--headless-smoke`): the same
    /// application a real window runs, with its poll, key and input method hooks.
    pub fn headless(self, viewport: (f32, f32), env: Env) -> Runtime<WindowShell> {
        self.drawn(HEADLESS_TITLE).headless_runtime(viewport, env)
    }

    /// The real Rune application of the first window. It takes the links, later launches and menu
    /// entries the operating system sends, puts every other window the host opens on the screen, and
    /// starts what keeps the host going while no window draws.
    pub fn app(self, title: &'static str) -> App<WindowShell> {
        let screen = Screen::new(title);
        name_menus(self.locale());
        let reached = screen.clone();
        self.host.wake_on_launch(move || reached.wake());
        let worked = screen.clone();
        self.host.wake_on_news(move || worked.wake());
        let ticked = screen.clone();
        // Without the thread the schedule still runs whenever a window draws.
        self.host.start_background_schedule_ticker(TICK_EVERY, move || ticked.wake()).ok();
        self.on_screen(screen)
    }

    /// This window as one of the windows of `screen`.
    fn on_screen(mut self, screen: Screen) -> App<WindowShell> {
        self.menu_keybinds = self.host.keybinds();
        self.menu_locale = self.locale();
        self.screen = Some(screen.clone());
        let (window, menu) = (self.window, self.menu());
        let app = self
            .drawn(screen.title)
            .standard_menus()
            .on_open_url(window_link)
            .on_reopen(window_reopen)
            .on_power(window_power)
            .on_close_request(window_close_request)
            .on_close(window_closed);
        let app = menu.into_iter().fold(app, App::menu_item);
        screen.windows().insert(window, app.handle());
        app
    }

    /// What every window runs, real or headless. Rune's own flags are not read from the process
    /// arguments; the application owns its command line.
    fn drawn(self, title: &'static str) -> App<WindowShell> {
        let mut spec = AppSpec::without_init(title, WINDOW_SIZE, window_view);
        spec.poll = Some(window_poll);
        spec.on_key = Some(window_key);
        let (x, y) = TRAFFIC_LIGHTS;
        dress_app(spec.with_state(self))
            .titlebar(Titlebar::new(TITLE_BAR_HEIGHT).traffic_lights(x, y))
            .on_key_capture(typed_key)
            .on_modifiers(|shell, mods, _| shell.host.hold_modifiers(shell.window, mods))
            .on_ime(window_ime)
            .on_quit_cleanup(QUIT_WITHIN + Duration::from_secs(2), |shell, finished, _| {
                quits(&shell.host, shell.screen.as_ref(), || finished.finish());
            })
            .args(Vec::new())
    }

    /// The field the next letter belongs in once what has the focus is gone with `place`: the one that was
    /// written in last, and in a chat the message.
    fn writes_beside(&self, place: Place, places: &BTreeMap<Place, Node>) -> Option<&str> {
        let is_beside = |key: &&str| places.iter().any(|(other, node)| *other != place && node.find(key).is_some());
        self.editing.written.as_deref().into_iter().chain([feature_conversation::COMPOSER]).find(is_beside)
    }

    /// The menu entries of this window, in its language and with the user's shortcuts.
    fn menu(&self) -> Vec<MenuItem<WindowShell>> {
        let registry = CommandRegistry::from_overrides(&self.menu_keybinds);
        let catalog = I18nCatalog::new(self.menu_locale);
        DesktopMenu::items(&registry, KeyPlatform::current(), &catalog, window_menu, window_about)
    }

    /// The language of this window.
    fn locale(&self) -> Locale {
        self.host.window(self.window).map(|summary| summary.locale).unwrap_or_default()
    }

    /// The buttons of the narrow bar while the window shows `surface`.
    fn modes<'a>(&self, surface: Surface, catalog: &'a I18nCatalog) -> Vec<ModeButton<'a>> {
        let registry = CommandRegistry::from_overrides(&self.host.keybinds());
        let failed = self.host.failed_automations();
        let button =
            |(mode, page, command, icon, label): (SurfaceMode, Surface, Command, IconName, Message)| ModeButton {
                key: page.tab_key(),
                icon,
                label: catalog.text(label),
                shortcut: Some(registry.shortcut_label(command, KeyPlatform::current()))
                    .filter(|keys| !keys.is_empty()),
                attention: (mode == SurfaceMode::Automations && failed > 0)
                    .then(|| (failed, catalog.filled(Message::ShellAutomationsFailed, &failed.to_string()))),
                is_selected: surface.mode() == mode,
                is_last: mode == SurfaceMode::Settings,
            };
        MODES.into_iter().map(button).collect()
    }

    /// Shows a shortcut the user changed in the menu, and the language they picked.
    fn refresh_menu(&mut self) {
        let (keybinds, locale) = (self.host.keybinds(), self.locale());
        if self.screen.is_none() || (&keybinds, locale) == (&self.menu_keybinds, self.menu_locale) {
            return;
        }
        if locale != self.menu_locale {
            // What the system calls the entries every application has.
            name_menus(locale);
        }
        (self.menu_keybinds, self.menu_locale) = (keybinds, locale);
        let menu = self.menu();
        if let Some(handle) = self.screen.as_ref().and_then(|screen| screen.windows().get(&self.window).cloned()) {
            // A platform without menus says so here; the shortcuts work without one.
            handle.set_menu(menu).ok();
        }
    }

    /// Puts every window the host opened since on the screen.
    fn show_new_windows(&self) {
        let Some(screen) = &self.screen else { return };
        screen.follow_wallet(&self.host);
        for shell in self.host.open_windows() {
            let window = shell.window;
            if !screen.windows().contains_key(&window) {
                open_window(WindowSpec::from_app(format!("window-{}", window.get()), shell.on_screen(screen.clone())));
            }
        }
    }

    /// A link that arrived while the application runs. It lands at once, and the window it landed in
    /// comes forward: whoever opened it is looking at another application (ADR-017).
    fn take_link(&self, link: &str) {
        self.link_landed(self.host.ingest_deep_link(link));
    }

    fn link_landed(&self, landed: Result<LinkOutcome, HostError>) {
        let own = match &landed {
            Ok(
                LinkOutcome::Delivered(window)
                | LinkOutcome::Opening(window)
                | LinkOutcome::NotConnected(window)
                | LinkOutcome::Refused(window),
            ) => Some(*window),
            // A sign-in belongs to no window.
            Ok(LinkOutcome::Queued | LinkOutcome::SignedIn { .. } | LinkOutcome::SigningIn) | Err(_) => None,
        };
        let window = own.or_else(|| self.screen.as_ref().and_then(Screen::front)).unwrap_or(self.window);
        if let Err(error) = landed {
            self.host.record_intent_result(window, Err(error));
        }
        if let Some(screen) = &self.screen {
            screen.wake();
            screen.bring_forward(window);
        }
    }

    /// The application was started again: the folder that launch names opens in a window of its own,
    /// its links land, and without either the application comes forward. Whoever started it hears so then.
    fn take_launch(&self, LaterLaunch { workspace, links, is_click, receipt }: LaterLaunch) {
        let nothing_asked = workspace.is_none() && links.is_empty();
        if let Some(folder) = workspace {
            self.host.open_window_in(folder);
            self.show_new_windows();
        }
        let land = if is_click { DesktopHost::follow_notice } else { DesktopHost::ingest_deep_link };
        for link in &links {
            self.link_landed(land(&self.host, link));
        }
        if nothing_asked && let Some(screen) = &self.screen {
            screen.bring_forward(screen.front().unwrap_or(self.window));
        }
        if let Some(receipt) = receipt {
            receipt.acted();
        }
    }

    /// Lets the user choose the folder an automation works in, when the page asks for that. While a dialog is
    /// open another one is not asked for: the first press is what it answers.
    fn ask_for_project(&mut self, tx: &mut Tx) {
        let Some(automation) = self.host.take_project_question(self.window).filter(|_| !self.has_dialog) else {
            return;
        };
        let locale = self.host.window(self.window).map(|summary| summary.locale).unwrap_or_default();
        let title = I18nCatalog::new(locale).text(Message::AutomationProjectTitle).to_owned();
        self.has_dialog = true;
        let options = FileDialogOptions { title, ..FileDialogOptions::default() };
        tx.open_folder(options, move |shell: &mut Self, chosen, _| {
            shell.has_dialog = false;
            shell.host.project_chosen(shell.window, automation, chosen.map_err(|error| error.kind()));
        });
    }

    /// Runs a command picked in the menu. Picked while no window is shown, it shows the one it ran in.
    fn take_menu(&self, command: Command) {
        // The system hands it on between two frames: what was drawn last is what it was picked over.
        self.host.poll_background();
        let taken = self.host.run_command(self.window, command);
        self.host.record_intent_result(self.window, taken);
        self.show_new_windows();
        if command != Command::WindowNew
            && let Some(screen) = &self.screen
        {
            screen.bring_forward(self.window);
        }
    }
}

fn window_link(shell: &mut WindowShell, link: &str, _tx: &mut Tx) {
    shell.take_link(link);
}

fn window_menu(shell: &mut WindowShell, command: Command, _tx: &mut Tx) {
    shell.take_menu(command);
}

/// What this application is, in the panel of the operating system.
fn about_panel() -> AboutPanel {
    AboutPanel::new()
        .name("Code Puppy")
        .version(env!("CARGO_PKG_VERSION"))
        .build("")
        .copyright(crate::bindings::about::COPYRIGHT)
        .credits("Built on OpenCode (MIT) — https://github.com/anomalyco/opencode")
}

fn window_about(_: &mut WindowShell, _: &mut Tx) {
    // Only a platform that has no such panel, and there is no such entry, refuses.
    about_panel().show().ok();
}

/// The computer sleeps or wakes. Every window hears of it.
fn window_power(shell: &mut WindowShell, event: PowerEvent, _: &mut Tx) {
    if let Some(change) = power_change(event) {
        shell.host.power_changed(change);
    }
}

/// The Dock icon was clicked, or the application opened again. Rune brings the window forward itself; one
/// that is on its way out stays.
fn window_reopen(shell: &mut WindowShell, _shows_a_window: bool, _tx: &mut Tx) -> bool {
    if let Some(screen) = &shell.screen {
        screen.keep(shell.window);
    }
    false
}

/// The user closes a window.
fn window_close_request(shell: &mut WindowShell, tx: &mut Tx) -> CloseResponse {
    let Some(screen) = shell.screen.clone() else { return CloseResponse::Close };
    if !closes_by_hiding(host_target(), screen.shows_another(shell.window)) {
        return CloseResponse::Close;
    }
    if shell.full_screen.get() {
        tx.set_full_screen(false);
        screen.hide_after_full_screen(shell.window);
    } else {
        screen.hide(shell.window);
    }
    CloseResponse::Defer
}

/// A window has gone: the host lets go of what it held.
fn window_closed(shell: &mut WindowShell, _tx: &mut Tx) {
    if let Some(screen) = &shell.screen {
        screen.keep(shell.window);
        screen.windows().remove(&shell.window);
    }
    shell.host.close_window(shell.window);
}

fn ignore(_: &mut WindowShell, _: UiIntent) {}

/// The modes of the narrow bar with what leads to each: the first page of the mode, and the command whose
/// shortcut the button shows.
const MODES: [(SurfaceMode, Surface, Command, IconName, Message); 4] = [
    (
        SurfaceMode::Chat,
        Surface::Conversation,
        Command::SurfaceConversation,
        IconName::Message,
        Message::NavConversation,
    ),
    (
        SurfaceMode::Extensions,
        Surface::Customization,
        Command::SurfaceCustomization,
        IconName::Blocks,
        Message::NavCustomization,
    ),
    (
        SurfaceMode::Automations,
        Surface::Automations,
        Command::SurfaceAutomations,
        IconName::Clock,
        Message::NavAutomations,
    ),
    (SurfaceMode::Settings, Surface::Settings, Command::SurfaceSettings, IconName::Settings, Message::NavSettings),
];

/// The view function every window runs: the frame the application projected, drawn with the
/// window's own locale and theme.
pub fn window_view(shell: &WindowShell, cx: &mut Cx<WindowShell>) -> El {
    cx.zoom(shell.host.zoom());
    shell.full_screen.set(cx.is_full_screen());
    shell.drawn.set(true);
    shell.slots.redrawn(cx.unix_ms());
    // The scale of the page has its zoom in it.
    shell.slots.set_density(cx.env().scale);
    let width = cx.window_size().0;
    match shell.host.present(shell.window, cx.env(), width) {
        Frame::Closed { locale, theme } => {
            let catalog = I18nCatalog::new(locale);
            let closed = Node::Column { key: "app/closed", children: Vec::new() };
            render_node(&closed, RenderContext { catalog: &catalog, theme: &theme }, ignore)
        }
        Frame::Open(open) => {
            let OpenFrame { summary, theme, title, room, columns, places, account_epoch } = *open;
            let theme = DesktopTheme { has_keyboard: cx.window_focused(), ..theme };
            theme.dress(cx);
            let catalog = I18nCatalog::new(summary.locale);
            let context = RenderContext { catalog: &catalog, theme: &theme };
            let parts = WindowParts { selected: shell.editing.selected_key(), slots: Some(&shell.slots) };
            let surface = summary.surface;
            let in_chat = surface.mode() == SurfaceMode::Chat;
            let mut drawn: BTreeMap<Place, El> = places
                .iter()
                .map(|(place, node)| {
                    let place = *place;
                    let take = move |shell: &mut WindowShell, intent| {
                        shell.host.take(shell.window, place, surface, intent);
                    };
                    if !holds_a_page(place) {
                        return (place, render_node_in(node, context, parts, take));
                    }
                    let drawn = unless_it_fails(place, Step::Screen, || render_node_in(node, context, parts, take));
                    (
                        place,
                        drawn.unwrap_or_else(|| {
                            let instead = shell.host.page_failed(shell.window, place, surface);
                            render_node_in(&instead, context, parts, take)
                        }),
                    )
                })
                .collect();
            // What is about the account is drawn under its account epoch: a press on a frame of an earlier
            // account never reaches the controls of the account that replaced it.
            let of_account = |part: El| press_scope(format!("account-epoch-{}", account_epoch.get()), part);
            let page = drawn.remove(&Place::Page).unwrap_or_else(col);
            let page = if surface == Surface::Account { of_account(page) } else { page };
            let rail_open = columns.shows(Column::Rail, in_chat);
            let toggle = RailToggle {
                key: Surface::Workspace.tab_key(),
                label: catalog.text(if rail_open { Message::FrameRailHide } else { Message::FrameRailShow }),
                is_open: rail_open,
            };
            let mut beside = |place, column, label, edge_label| {
                let body = drawn.remove(&place).filter(|_| columns.shows(column, in_chat))?;
                let (label, edge_label) = (catalog.text(label), catalog.text(edge_label));
                let (width, most) = (columns.width(column, in_chat), columns.most(column, in_chat));
                Some(ColumnSlot {
                    body,
                    width,
                    most,
                    label,
                    edge_label,
                    focus_return: shell.writes_beside(place, &places),
                })
            };
            let sidebar = beside(Place::Sidebar, Column::Sidebar, Message::FrameSidebar, Message::FrameSidebarResize);
            let rail = beside(Place::Rail, Column::Rail, Message::FrameRail, Message::FrameRailResize);
            let is_narrow = width <= NARROW_WINDOW;
            // A narrow window has no room for it, and keeps no clock for it either.
            let status = title.status.as_ref().filter(|_| !is_narrow);
            let frame = WindowFrame {
                modes_label: catalog.text(Message::NavLabel),
                modes: &shell.modes(surface, &catalog),
                account: drawn.remove(&Place::Account).map(of_account),
                controls_end: cx.chrome_insets().leading,
                title_within: title.within.as_deref(),
                title: &title.name,
                title_status: status.map(|status| render_node_in(status, context, parts, ignore)),
                is_narrow,
                tools: drawn.remove(&Place::Tools),
                rail_toggle: in_chat.then_some(toggle),
                sidebar,
                page: PageSlot {
                    key: surface.tab_key(),
                    body: page,
                    is_subtle: surface.mode() == SurfaceMode::Settings,
                    room,
                },
                rail,
                notice: drawn.remove(&Place::Notices).map(|body| NoticeSlot {
                    body,
                    close_label: catalog.text(Message::FrameNoticeClose),
                    focus_return: shell.writes_beside(Place::Notices, &places),
                }),
                over: drawn
                    .remove(&Place::Approval)
                    .map(|card| floating_bottom("app/approval", card))
                    .into_iter()
                    .chain(
                        [Place::Dialog, Place::Palette, Place::Toasts].iter().filter_map(|place| drawn.remove(place)),
                    )
                    .collect(),
            };
            window_frame(frame, &theme, |shell: &mut WindowShell, intent| {
                shell.host.frame_intent(shell.window, intent);
            })
            // While an input method has something open, for whichever chat, Rune asks no window but only what has
            // the focus: what is typed is heard here. A key that was left has changed nothing, and is left again.
            .on_key_preview(typed_key)
            .on_paste_content(window_paste)
            .on_drop_files(|shell: &mut WindowShell, paths: &[PathBuf], _: &mut Tx| {
                shell.host.drop_paths(shell.window, paths, &shell.dropped);
            })
            .on_window_focus(|shell: &mut WindowShell, is_focused, _: &mut Tx| {
                shell.host.window_in_front(shell.window, is_focused);
                if is_focused {
                    shell.host.window_focused(shell.window);
                } else {
                    shell.host.follow_recording(shell.window, None);
                }
            })
            // Runs before what the press does: a press puts the caret back, whatever it is on.
            .on_any_press(|shell: &mut WindowShell, _, _, _| shell.editing.deselect())
        }
    }
}

impl WindowShell {
    /// Hands a key to what has the focus: a terminal, the composer or another text. It hears the key first:
    /// Rune makes a press of the space bar and Return on what has the focus.
    fn handle_key(&mut self, event: &KeyEvent, tx: &Tx) -> bool {
        let focused = tx.focused();
        // The keys of a shortcut that is recorded are nothing else, whatever they do otherwise.
        if self.host.record_key(self.window, event, focused, (tx.key_base(), key_in_place(tx))) {
            return true;
        }
        // A terminal hears every key that is not the window's own, Escape too.
        if self.host.key_in_terminal(self.window, event, focused) {
            return true;
        }
        // The list over the composer is on top of everything else a key could be for.
        if self.host.composer_key(self.window, event, focused) {
            self.host.edit_done(self.window, focused, EditOrigin::Typed, &mut self.editing);
            return true;
        }
        if self.host.edit_before_key(self.window, event, focused, &mut self.editing) {
            return true;
        }
        let taken = self.host.handle_key(self.window, event, focused);
        let origin = if event.key == Key::Backspace { EditOrigin::Erased } else { EditOrigin::Typed };
        self.host.edit_done(self.window, focused, origin, &mut self.editing);
        taken
    }

    /// Has the system do `ask` for the window. While a dialog is open another one is not asked for: the
    /// first press is what it answers.
    fn have_done(&mut self, ask: SystemAsk, tx: &mut Tx) {
        let locale = self.locale();
        match ask {
            SystemAsk::Copy { text, is_chat: false } => tx.copy(text),
            SystemAsk::Copy { text, is_chat: true } => tx.copy_then(text, |shell: &mut Self, copied, _| {
                shell.host.chat_copied(shell.window, copied.is_ok());
            }),
            SystemAsk::CopyPicture(png) => {
                let copied = |shell: &mut Self, copied: Result<(), SystemFailure>, _: &mut Tx| {
                    if let Err(failure) = copied {
                        shell.host.picture_not_copied(shell.window, failure);
                    }
                };
                if let Err(failure) = copy_png(tx, png, copied) {
                    self.host.picture_not_copied(self.window, failure);
                }
            }
            SystemAsk::CopyVersion(text) => tx.copy_then(text, |shell: &mut Self, copied, _| {
                shell.host.version_copied(shell.window, copied.is_ok());
            }),
            SystemAsk::CopyDiagnosis(text) => tx.copy_then(text, |shell: &mut Self, copied, _| {
                shell.host.diagnosis_copied(shell.window, copied.is_ok());
            }),
            SystemAsk::OpenLink(link) => {
                open_page(tx, &link);
            }
            // A terminal says by its cursor that it has the keyboard, and the page of a chat that is gone is there
            // to be read.
            SystemAsk::Focus(key) => {
                let has_ring = ![feature_workspace::TERMINAL_SCREEN_KEY, gone::NEW_KEY].contains(&key);
                tx.focus_when_shown(key, has_ring);
            }
            SystemAsk::FocusPart(key) => {
                tx.scroll_into_view(key.clone());
                tx.focus_when_shown(key, true);
            }
            SystemAsk::Centre { path, row } => {
                // At once: a glide goes only as far as the piece around lines that were not made yet.
                tx.scroll_center_in_instant(RAIL_KEY, path);
                tx.focus_when_shown(row, true);
            }
            SystemAsk::Reveal(key) => tx.scroll_into_view(key),
            SystemAsk::FullScreen => tx.toggle_full_screen(),
            // The form it is for goes on as if none was chosen.
            SystemAsk::TaskFolder { task, .. } | SystemAsk::TaskFiles { task } if self.has_dialog => {
                self.host.task_folder_chosen(self.window, task, Ok(None));
            }
            SystemAsk::TaskFolder { task, title } => {
                let title = I18nCatalog::new(locale).text(title).to_owned();
                self.has_dialog = true;
                let options = FileDialogOptions { title, ..FileDialogOptions::default() };
                tx.open_folder(options, move |shell: &mut Self, chosen, _| {
                    shell.has_dialog = false;
                    shell.host.task_folder_chosen(shell.window, task, chosen.map_err(|error| error.kind()));
                });
            }
            SystemAsk::TaskFiles { task } => {
                let catalog = I18nCatalog::new(locale);
                let [title, next] =
                    [Message::CloudReviewProject, Message::CloudFilesChoose].map(|own| catalog.text(own));
                self.has_dialog = true;
                let options = FileDialogOptions { title: title.to_owned(), ..FileDialogOptions::default() };
                tx.open_folder(options, move |shell: &mut Self, chosen, tx| {
                    let folder = match chosen {
                        Ok(Some(folder)) => folder,
                        none => {
                            shell.has_dialog = false;
                            let none = none.map_err(|error| error.kind());
                            return shell.host.task_folder_chosen(shell.window, task, none);
                        }
                    };
                    let directory = Some(folder.clone());
                    let options =
                        FileDialogOptions { title: next.to_owned(), directory, ..FileDialogOptions::default() };
                    tx.open_files(options, move |shell: &mut Self, chosen, _| {
                        shell.has_dialog = false;
                        let chosen = chosen.map_err(|error| error.kind());
                        shell.host.task_files_chosen(shell.window, task, folder, chosen);
                    });
                });
            }
            SystemAsk::Quit => tx.quit(),
            SystemAsk::ChooseFolder { .. }
            | SystemAsk::ExtensionFolder
            | SystemAsk::ConnectorFolder(..)
            | SystemAsk::ChooseImport
            | SystemAsk::SaveCopy { .. }
            | SystemAsk::SaveText { .. }
            | SystemAsk::SavePicture { .. }
            | SystemAsk::Place { .. }
                if self.has_dialog => {}
            SystemAsk::ChooseFolder { start } => {
                let title = I18nCatalog::new(locale).text(Message::WorkspaceOpenProjectTitle).to_owned();
                self.has_dialog = true;
                let options = FileDialogOptions { title, directory: start, ..FileDialogOptions::default() };
                tx.open_folder(options, |shell: &mut Self, chosen, _| {
                    shell.has_dialog = false;
                    shell.host.folder_chosen(shell.window, chosen.map_err(|error| error.kind()));
                });
            }
            SystemAsk::ExtensionFolder => {
                let title = I18nCatalog::new(locale).text(Message::CustomizationChooseFolder).to_owned();
                self.has_dialog = true;
                let options = FileDialogOptions { title, ..FileDialogOptions::default() };
                tx.open_folder(options, |shell: &mut Self, chosen, _| {
                    shell.has_dialog = false;
                    shell.host.extension_folder_chosen(shell.window, chosen.map_err(|error| error.kind()));
                });
            }
            SystemAsk::ConnectorFolder(of, from) => {
                let title = I18nCatalog::new(locale).text(Message::CustomizationStartFolder).to_owned();
                self.has_dialog = true;
                let directory = Some(PathBuf::from(&of.folder));
                let options = FileDialogOptions { title, directory, ..FileDialogOptions::default() };
                tx.open_folder(options, move |shell: &mut Self, chosen, _| {
                    shell.has_dialog = false;
                    shell.host.connector_folder_chosen(shell.window, (of, from), chosen.map_err(|error| error.kind()));
                });
            }
            SystemAsk::ChooseImport => {
                let title = I18nCatalog::new(locale).text(Message::CustomizationImportTitle).to_owned();
                self.has_dialog = true;
                choose_files(tx, title, |shell: &mut Self, chosen, _| {
                    shell.has_dialog = false;
                    shell.host.import_chosen(shell.window, chosen);
                });
            }
            SystemAsk::SaveCopy { file, name } => {
                self.has_dialog = true;
                let options = FileDialogOptions { file_name: Some(name), ..FileDialogOptions::default() };
                tx.save_file(options, move |shell: &mut Self, place, _| {
                    shell.has_dialog = false;
                    shell.host.copy_placed(shell.window, file, place.map_err(|error| error.kind()));
                });
            }
            SystemAsk::SaveText { name, text, failed } => {
                self.has_dialog = true;
                let options = FileDialogOptions { file_name: Some(name), ..FileDialogOptions::default() };
                tx.save_file(options, move |shell: &mut Self, place, _| {
                    shell.has_dialog = false;
                    match place {
                        Ok(Some(place)) => shell.host.save_text(shell.window, place, text, failed),
                        // Closed without a place.
                        Ok(None) => {}
                        Err(_) => shell.host.text_not_saved(shell.window, failed),
                    }
                });
            }
            SystemAsk::SavePicture { name, file } => {
                self.has_dialog = true;
                let options = FileDialogOptions { file_name: Some(name), ..FileDialogOptions::default() };
                tx.save_file(options, move |shell: &mut Self, place, _| {
                    shell.has_dialog = false;
                    match place {
                        Ok(Some(place)) => shell.host.save_picture(shell.window, place, file),
                        // Closed without a place.
                        Ok(None) => {}
                        Err(_) => shell.host.text_not_saved(shell.window, Message::AnswerPictureNotSaved),
                    }
                });
            }
            SystemAsk::Place { wanted, title, directory, name } => {
                self.has_dialog = true;
                choose_place(tx, title, directory, name, move |shell: &mut Self, place, _| {
                    shell.has_dialog = false;
                    shell.host.placed(shell.window, wanted, place);
                });
            }
        }
    }

    /// Shows the dialogs and the page the chat of the window wants. While a dialog is open, whichever page asked
    /// for it, another one is not asked for, as in [`Self::have_done`].
    fn show_for_chat(&mut self, tx: &mut Tx) {
        if let Some(target) = self.host.take_choosing(self.window).filter(|_| !self.has_dialog) {
            self.has_dialog = true;
            let title = self.host.choosing_title(self.window).to_owned();
            choose_files(tx, title, move |shell: &mut Self, chosen, _| {
                shell.has_dialog = false;
                shell.host.files_chosen(shell.window, target, chosen, &shell.dropped);
            });
        }
        match self.host.take_export(self.window) {
            // It goes nowhere, as when its dialog is closed without a place.
            Some((export, _)) if self.has_dialog => self.host.export_placed(self.window, export, Ok(None)),
            Some((export, title)) => {
                self.has_dialog = true;
                let (directory, name) = (export.directory.clone(), export.name.clone());
                choose_place(tx, title.to_owned(), directory, name, move |shell: &mut Self, place, _| {
                    shell.has_dialog = false;
                    shell.host.export_placed(shell.window, export, place);
                });
            }
            None => {}
        }
        if self.host.take_page(self.window).is_some_and(|address| !open_page(tx, &address)) {
            self.host.page_not_opened(self.window);
        }
    }
}

/// Redraws a window when another window, a background write or a memory read changed what it
/// shows. The automations are due whatever page is open, so every window keeps them going.
fn window_poll(shell: &mut WindowShell, _seconds: f64, tx: &mut Tx) -> bool {
    let is_due = |(since, _): &mut (Instant, _)| shell.drawn.get() || since.elapsed() > DRAWN_WITHIN;
    if let Some((since, work)) = shell.once_drawn.take_if(is_due) {
        let runs = Arc::clone(&work);
        if !shell.host.beside(move || runs()) {
            // Nobody can now: it waits for the next look.
            shell.once_drawn = Some((since, work));
        }
    }
    for launch in shell.host.later_launches() {
        shell.take_launch(launch);
    }
    let focused = tx.focused().map(str::to_owned);
    if shell.host.leave_composition(shell.window, focused.as_deref())
        && let Some(at) = focused
    {
        // Rune has the system end a composition once the keyboard moves, and has no call for it alone. Asked for,
        // the keyboard goes to the box of a text through what a screen reader finds there.
        tx.focus(at, tx.focus_visible());
    }
    shell.host.follow_terminal_focus(shell.window, tx.focused());
    shell.host.follow_recording(shell.window, tx.focused());
    shell.host.settle_composition(shell.window);
    shell.host.run_due_work();
    for ask in shell.host.take_asks(shell.window) {
        shell.have_done(ask, tx);
    }
    shell.show_for_chat(tx);
    shell.ask_for_project(tx);
    shell.host.draw_web_views(shell.window, &shell.slots);
    shell.host.take_dropped(shell.window, &shell.dropped);
    shell.show_new_windows();
    shell.refresh_menu();
    if let Some(screen) = &shell.screen {
        screen.hide_when_due(shell.window);
    }
    shell.slots.go_on(tx);
    shell.slots.is_stale() | shell.host.is_stale(shell.window)
}

/// Input method events for the text fields the window draws itself.
fn window_ime(shell: &mut WindowShell, event: &Ime, tx: &mut Tx) -> bool {
    let focused = tx.focused();
    if shell.host.composed_at(shell.window).is_some_and(|at| focused != Some(at)) {
        // The system ended it as the keyboard went, which is what it says now.
        shell.host.leave_composition(shell.window, focused);
    }
    if shell.host.ime_in_terminal(shell.window, event, focused) {
        return true;
    }
    shell.host.edit_before_ime(shell.window, event, focused, &mut shell.editing);
    let taken = shell.host.handle_ime(shell.window, event, focused);
    shell.host.edit_done(shell.window, focused, EditOrigin::Typed, &mut shell.editing);
    taken
}

/// What is pasted goes to what has the focus, on the page and in a dialog over it.
fn window_paste(shell: &mut WindowShell, content: &ClipboardContent, tx: &mut Tx) {
    if shell.host.paste_files(shell.window, content, tx.focused(), &shell.dropped) {
        return;
    }
    // Everything else hears of text only.
    let text = content.text();
    if text.is_empty() || shell.host.paste_in_terminal(shell.window, text, tx.focused()) {
        return;
    }
    shell.host.paste(shell.window, text, tx.focused(), &mut shell.editing);
}

/// The text that has the focus hears a key before anything else, on the page and in a dialog over it: Rune
/// makes a press of the space bar and Return on what has the focus.
fn typed_key(shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx) -> bool {
    shell.handle_key(event, tx)
}

/// What a key does that no focused control and no text took, or any key while nothing has the focus.
fn window_key(shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx) -> bool {
    // Escape never answers or dismisses a waiting request: it only returns focus to the composer.
    // When no approval card is on the conversation page, Escape closes a notice.
    if event.key == Key::Escape && event.mods == Mods::NONE {
        match shell.host.approval_escape(shell.window, tx.focused()) {
            Some(ApprovalEscapeOutcome::ReturnFocusToComposer) => {
                tx.focus(feature_conversation::COMPOSER, true);
                return true;
            }
            Some(ApprovalEscapeOutcome::Dismiss) => return true,
            None if shell.host.close_notice(shell.window) => return true,
            None => {}
        }
    }
    let taken = shell.host.run_key(shell.window, event);
    shell.host.edit_done(shell.window, tx.focused(), EditOrigin::Typed, &mut shell.editing);
    shell.show_new_windows();
    taken
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::bootstrap::{desktop_host, run_at};

    /// The first window of an application of its own, and what it last asked the operating system for.
    struct Live {
        rt: Runtime<WindowShell>,
        handle: AppHandle<WindowShell>,
        reopened: Option<fn(&mut WindowShell, bool, &mut Tx) -> bool>,
    }

    impl Live {
        /// Its data root is never written.
        fn start(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("cp-shell-{name}"));
            let host = desktop_host(&run_at(Some(&root)).unwrap(), None).unwrap();
            let app = host.open_window(Surface::Models).app("Code Puppy (test)");
            let (handle, reopened) = (app.handle(), app.on_reopen);
            let mut rt = app.headless_runtime(WINDOW_SIZE, Env::new(false, 2.0));
            rt.frame(0.0);
            Self { rt, handle, reopened }
        }

        /// The user closes the window while it fills its display.
        fn close_in_full_screen(&mut self) {
            self.rt.state.full_screen.set(true);
            let kept = host_target() == HostTarget::MacOs;
            assert_eq!(self.rt.request_close() == CloseResponse::Defer, kept);
            assert_eq!(self.asked(), None, "it leaves its full-screen space first");
        }

        /// The last thing the window asked for since this was asked.
        fn asked(&self) -> Option<String> {
            self.handle.shared.core.take_window().window.map(|asked| format!("{asked:?}"))
        }
    }

    /// The language is that of the menu as well, from the moment it is picked.
    #[test]
    fn the_menu_is_in_the_language_that_is_picked() {
        let mut live = Live::start("language");
        let (host, window) = (live.rt.state.host.clone(), live.rt.state.window);
        for (locale, chat) in [(Locale::EnUs, "New chat"), (Locale::ZhCn, "新建对话")] {
            host.settings_action(window, feature_settings::FeatureAction::SetLanguage(locale)).unwrap();
            live.rt.update(|shell, _| shell.refresh_menu());
            let menu = live.rt.state.menu();
            assert!(menu.iter().any(|entry| entry.title() == chat), "{locale:?}");
        }
        host.flush_background();
    }

    /// A way a window is brought back, by its name.
    type Way = (&'static str, fn(&mut Live));

    /// A window that is brought back while it still leaves full screen stays: the hide it was closed
    /// with is off.
    #[test]
    fn a_window_reopened_while_it_leaves_full_screen_is_not_hidden_afterwards() {
        const LINK: &str = "codepuppy://settings?section=memory";
        let cases: [Way; 4] = [
            ("dock", |live| {
                let Some(reopened) = live.reopened else { return };
                live.rt.update(|shell, tx| assert!(!reopened(shell, true, tx), "Rune still brings it forward"));
            }),
            ("link", |live| live.rt.update(|shell, tx| window_link(shell, LINK, tx))),
            ("launch", |live| live.rt.update(|shell, _| shell.take_launch(LaterLaunch::default()))),
            ("menu", |live| live.rt.update(|shell, tx| window_menu(shell, Command::SurfaceSettings, tx))),
        ];
        let mut left_closed = Live::start("closed");
        left_closed.close_in_full_screen();
        let mut reopened: Vec<(&str, Live)> = Vec::new();
        for (how, reopen) in cases {
            let mut live = Live::start(how);
            live.close_in_full_screen();
            reopen(&mut live);
            let asked = live.asked();
            assert!(asked.as_deref().is_none_or(|asked| asked.starts_with("Open")), "{how}: {asked:?}");
            reopened.push((how, live));
        }

        std::thread::sleep(LEAVES_FULL_SCREEN_WITHIN + Duration::from_millis(50));
        let tick = |live: &mut Live| {
            live.rt.update(|shell, tx| {
                window_poll(shell, 0.0, tx);
            });
            live.asked()
        };
        let gone: Vec<_> = reopened.iter_mut().filter_map(|(how, live)| Some((*how, tick(live)?))).collect();
        assert_eq!(gone, [], "a window that was brought back stays");
        let hidden = (host_target() == HostTarget::MacOs).then(|| String::from("Hide"));
        assert_eq!(tick(&mut left_closed), hidden, "one nobody brought back is hidden");
    }

    /// The panel says which version this is and whose work it is built on, as the released one does.
    #[test]
    fn the_about_panel_names_the_version_and_the_engine() {
        let shown = about_panel();
        assert_eq!(shown.name.as_deref(), Some("Code Puppy"));
        assert_eq!(shown.version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(shown.build.as_deref(), Some(""), "no second number beside it");
        assert!(shown.copyright.unwrap().contains("opencode (MIT)"));
        assert!(shown.credits.unwrap().contains("https://github.com/anomalyco/opencode"));
    }

    /// What waits for the first frame holds nobody up: it runs after that, once and on a thread of its own.
    #[test]
    fn what_waits_for_the_first_frame_runs_once_beside_the_window() {
        let root = std::env::temp_dir().join("cp-shell-once-drawn");
        let host = desktop_host(&run_at(Some(&root)).unwrap(), None).unwrap();
        let (runs, ran) = std::sync::mpsc::channel();
        let mut window = host.open_window(Surface::Models);
        window.once_drawn(move || runs.send(std::thread::current().id()).unwrap());
        let mut rt = window.app("Code Puppy (test)").headless_runtime(WINDOW_SIZE, Env::new(false, 2.0));
        assert!(ran.try_recv().is_err(), "before the first frame");
        for _ in 0..3 {
            rt.frame(0.1);
        }
        assert_ne!(ran.recv().unwrap(), std::thread::current().id());
        assert!(ran.recv().is_err(), "it ran twice");
    }

    /// Red where the work is gone once it was refused: what waited for the first frame would never be done.
    #[test]
    fn what_waits_for_the_first_frame_waits_on_where_nobody_can_run_it_yet() {
        let root = std::env::temp_dir().join("cp-shell-once-drawn-refused");
        let host = desktop_host(&run_at(Some(&root)).unwrap(), None).unwrap();
        let (goes_on, waits) = std::sync::mpsc::channel::<()>();
        let waits = Arc::new(Mutex::new(waits));
        let holds = || {
            let waits = Arc::clone(&waits);
            move || {
                waits.lock().unwrap_or_else(PoisonError::into_inner).recv().ok();
            }
        };
        while host.beside(holds()) {}
        let (runs, ran) = std::sync::mpsc::channel();
        let mut window = host.open_window(Surface::Models);
        window.once_drawn(move || runs.send(()).unwrap());
        let mut rt = window.app("Code Puppy (test)").headless_runtime(WINDOW_SIZE, Env::new(false, 2.0));
        for _ in 0..3 {
            rt.frame(0.1);
        }
        assert!(ran.try_recv().is_err(), "nobody can");
        drop(goes_on);
        let late = Instant::now() + Duration::from_secs(20);
        while !host.beside(|| ()) {
            assert!(Instant::now() < late, "nobody is free again");
            std::thread::yield_now();
        }
        for _ in 0..3 {
            rt.frame(0.1);
        }
        assert_eq!((ran.recv(), ran.recv().is_err()), (Ok(()), true), "it runs, and once");
    }

    /// #1753: the last window of macOS stays for the Dock, and only that one.
    #[test]
    fn only_the_last_shown_window_of_macos_closes_by_hiding() {
        assert!(closes_by_hiding(HostTarget::MacOs, false));
        assert!(!closes_by_hiding(HostTarget::MacOs, true), "another window is still there");
        for target in [HostTarget::Windows, HostTarget::Linux, HostTarget::Other] {
            assert!(!closes_by_hiding(target, false), "{target:?} has nothing to bring it back with");
        }
    }
}
