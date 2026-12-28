//! The window of a start that cannot go on by itself: the chats of this computer are damaged, a newer
//! application wrote them, or the application cannot be opened. It says what is wrong and offers what the
//! released client offers (`packages/ui-mac/src/main/recovery-adapter.ts`, its words and their order from
//! `renderer/codepuppy-ui/RecoverySurface.tsx`). Nothing is changed before the user chose something, and no
//! engine runs meanwhile. The application opens in its place once the user goes on.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use codepuppy_storage::chats::ChatsStanding;
use codepuppy_ui::components::{Button, ButtonLook, InlineNotice, Stack, Text, TextSize};
use codepuppy_ui::host::{App, AppHandle, AppSpec, Cx, El, Tx, WindowSpec, open_window};
use codepuppy_ui::theme::Tone;
use codepuppy_ui::{
    DesktopTheme, I18nCatalog, Locale, Message, Node, RenderContext, ThemeChoice, UiIntent, dress_app, name_menus,
    nodes, render_node,
};

use crate::bootstrap::LaunchError;
use crate::composition::chats::ChatsOfThisStart;
use crate::shell::WindowShell;

/// Size of the window, in points, and the smallest one: those of the released client.
pub const RECOVERY_SIZE: (f32, f32) = (720.0, 610.0);
pub const SMALLEST_RECOVERY: (f32, f32) = (420.0, 520.0);

/// Font size of a window that knows no settings.
const FONT_SIZE: u32 = 14;

/// Key of what became of the last press.
pub const STATUS_KEY: &str = "app/recovery-status";
/// Key of what the application itself said of a start that failed.
pub const REASON_KEY: &str = "app/recovery-reason";

/// Opens the application.
pub type Opens = Box<dyn FnOnce() -> Result<App<WindowShell>, LaunchError>>;

/// What keeps the application from opening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    ChatsDamaged {
        has_backup: bool,
    },
    ChatsNewer,
    /// It says why, in its own words.
    NotOpened(String),
}

/// What the window offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryAction {
    /// Puts the newest copy of the chats in their place; what was there is kept.
    Restore,
    /// Copies the chats and opens the application on them.
    BackUpAndContinue,
    /// Opens the application on what is there.
    Continue,
    Quit,
}

impl Trouble {
    /// What keeps an application from opening on chats that stand so; `None` for nothing.
    pub fn of(standing: ChatsStanding, has_backup: bool) -> Option<Self> {
        match standing {
            ChatsStanding::Usable | ChatsStanding::Older | ChatsStanding::Unknown => None,
            ChatsStanding::Newer => Some(Self::ChatsNewer),
            ChatsStanding::Damaged => Some(Self::ChatsDamaged { has_backup }),
        }
    }

    /// What is offered, the first one as the way to go.
    pub const fn offers(&self) -> &'static [RecoveryAction] {
        use RecoveryAction::{BackUpAndContinue, Continue, Quit, Restore};
        match self {
            Self::ChatsDamaged { has_backup: true } => &[Restore, Quit, Continue],
            Self::ChatsDamaged { has_backup: false } => &[Quit, Continue],
            Self::ChatsNewer => &[Quit, BackUpAndContinue, Continue],
            Self::NotOpened(_) => &[Quit],
        }
    }

    /// Its title, what it means, the name of the trouble and what can be done.
    const fn words(&self) -> [Message; 4] {
        match self {
            Self::ChatsDamaged { has_backup } => [
                Message::RecoveryDamagedTitle,
                Message::RecoveryDamagedSummary,
                Message::RecoveryDamagedCard,
                if *has_backup { Message::RecoveryDamagedBackup } else { Message::RecoveryDamagedNoBackup },
            ],
            Self::ChatsNewer => [
                Message::RecoveryNewerTitle,
                Message::RecoveryNewerSummary,
                Message::RecoveryNewerCard,
                Message::RecoveryNewerDetail,
            ],
            Self::NotOpened(_) => [
                Message::RecoveryFailedTitle,
                Message::RecoveryFailedSummary,
                Message::RecoveryFailedCard,
                Message::RecoveryFailedDetail,
            ],
        }
    }
}

impl RecoveryAction {
    /// The key of its button, which is also the command it names.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Restore => "app/recovery-restore",
            Self::BackUpAndContinue => "app/recovery-back-up",
            Self::Continue => "app/recovery-continue",
            Self::Quit => "app/recovery-quit",
        }
    }

    const fn label(self) -> Message {
        match self {
            Self::Restore => Message::RecoveryRestore,
            Self::BackUpAndContinue => Message::RecoveryBackUp,
            Self::Continue => Message::RecoveryContinue,
            Self::Quit => Message::RecoveryQuit,
        }
    }
}

/// State of the window.
pub struct RecoveryWindow {
    trouble: Trouble,
    /// `None` when the trouble is not one of the chats.
    chats: Option<Arc<ChatsOfThisStart>>,
    opens: Option<Opens>,
    /// What the user chose and what is not decided yet.
    going: Option<(RecoveryAction, Receiver<bool>)>,
    /// It failed. Doing it again would come to the same, so it is not offered again.
    failed_action: Option<RecoveryAction>,
    itself: Arc<OnceLock<AppHandle<RecoveryWindow>>>,
    over: bool,
    /// What this process ends with.
    failure: Arc<Mutex<Option<LaunchError>>>,
}

impl RecoveryWindow {
    /// The window of a start that found `trouble` with `chats`; `opens` opens the application on them.
    pub fn of_chats(trouble: Trouble, chats: Arc<ChatsOfThisStart>, opens: Opens) -> Self {
        Self { chats: Some(chats), opens: Some(opens), ..Self::with(trouble) }
    }

    /// The window of a start that ended with `error`.
    pub fn not_opened(error: &LaunchError) -> Self {
        let mut window = Self::with(Trouble::NotOpened(String::new()));
        window.fail(error);
        window
    }

    fn with(trouble: Trouble) -> Self {
        Self {
            trouble,
            chats: None,
            opens: None,
            going: None,
            failed_action: None,
            itself: Arc::default(),
            over: false,
            failure: Arc::default(),
        }
    }

    pub fn trouble(&self) -> &Trouble {
        &self.trouble
    }

    /// The user chose to leave.
    pub fn is_over(&self) -> bool {
        self.over
    }

    /// Shows the window until the user leaves or the application that opened from it has quit.
    pub(crate) fn run(self, title: &'static str) -> Result<(), LaunchError> {
        let failure = Arc::clone(&self.failure);
        self.app(title).run();
        let failure = failure.lock().unwrap_or_else(PoisonError::into_inner).take();
        failure.map_or(Ok(()), Err)
    }

    /// The window of a process that ends with what is in `failure`.
    pub(crate) fn ends_with(mut self, failure: &Arc<Mutex<Option<LaunchError>>>) -> Self {
        let own = std::mem::replace(&mut self.failure, Arc::clone(failure));
        let own = own.lock().unwrap_or_else(PoisonError::into_inner).take();
        *failure.lock().unwrap_or_else(PoisonError::into_inner) = own;
        self
    }

    /// The application did not open. Whoever started this process from a terminal reads it there at once.
    fn fail(&mut self, error: &LaunchError) {
        eprintln!("Error: {error}");
        self.trouble = Trouble::NotOpened(error.to_string());
        *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(LaunchError::NotOpened);
    }

    /// The Rune application of the window.
    pub fn app(self, title: &'static str) -> App<RecoveryWindow> {
        name_menus(Locale::default());
        let itself = Arc::clone(&self.itself);
        let mut spec = AppSpec::without_init(title, RECOVERY_SIZE, view);
        spec.min_size = Some(SMALLEST_RECOVERY);
        spec.poll = Some(poll);
        let app = dress_app(spec.with_state(self)).standard_menus().args(Vec::new());
        itself.set(app.handle()).ok();
        app
    }

    fn press(&mut self, action: RecoveryAction) {
        if self.going.is_some() || self.failed_action == Some(action) || !self.trouble.offers().contains(&action) {
            return;
        }
        let (tells, told) = mpsc::channel();
        let (chats, itself) = (self.chats.clone(), Arc::clone(&self.itself));
        // A large database takes its time, and the window goes on being drawn.
        let does = std::thread::Builder::new().name(String::from("recovery")).spawn(move || {
            let is_done = match action {
                RecoveryAction::Restore => chats.is_some_and(|chats| chats.restore()),
                RecoveryAction::BackUpAndContinue => chats.is_some_and(|chats| chats.back_up()),
                RecoveryAction::Continue | RecoveryAction::Quit => true,
            };
            tells.send(is_done).ok();
            if let Some(window) = itself.get() {
                window.wake();
            }
        });
        match does {
            Ok(_) => self.going = Some((action, told)),
            Err(_) => self.failed_action = Some(action),
        }
    }

    /// What was chosen is done, or could not be.
    fn decided(&mut self, action: RecoveryAction, is_done: bool, tx: &mut Tx) {
        if !is_done {
            self.failed_action = Some(action);
            return;
        }
        let Some(opens) = self.opens.take().filter(|_| action != RecoveryAction::Quit) else {
            self.over = true;
            return;
        };
        match opens() {
            Ok(app) => {
                open_window(WindowSpec::from_app("application", app));
                tx.close_window();
            }
            Err(error) => self.fail(&error),
        }
    }
}

fn poll(window: &mut RecoveryWindow, _seconds: f64, tx: &mut Tx) -> bool {
    let told = window.going.as_ref().map(|(action, told)| (*action, told.try_recv()));
    let has_ended = match told {
        None | Some((_, Err(TryRecvError::Empty))) => false,
        Some((action, told)) => {
            window.going = None;
            window.decided(action, told.unwrap_or(false), tx);
            true
        }
    };
    if window.over {
        tx.quit();
    }
    has_ended
}

/// What the window says.
fn page(window: &RecoveryWindow) -> Node {
    let [title, summary, card, detail] = window.trouble.words();
    let going = window.going.as_ref().map(|(action, _)| *action);
    let offers = window.trouble.offers().iter().enumerate().map(|(at, &action)| {
        let look = match action {
            _ if at == 0 => ButtonLook::Primary,
            RecoveryAction::Continue => ButtonLook::Danger,
            _ => ButtonLook::default(),
        };
        let is_open = going.is_none() && window.failed_action != Some(action);
        let button = Button::new(action.key(), action.label()).look(look).busy(going == Some(action));
        button.enabled(is_open).press(action.key()).into()
    });
    let status = match (going, window.failed_action) {
        (Some(_), _) => Some(Message::RecoveryRunning),
        (None, Some(_)) => Some(Message::RecoveryNotDone),
        (None, None) => None,
    };
    let mut told = nodes![
        Text::new("app/recovery-kicker", Message::RecoveryKicker).size(TextSize::Small).strong().muted(),
        Text::new("app/recovery-title", title).size(TextSize::Display).strong().heading(1),
        Text::new("app/recovery-summary", summary).size(TextSize::Body).secondary(),
    ];
    let mut notice = InlineNotice::new("app/recovery-card", Tone::Warning, detail).title(card);
    if let Trouble::NotOpened(reason) = &window.trouble {
        notice = notice.children(nodes![Text::new(REASON_KEY, reason.clone()).size(TextSize::Small).code()]);
    }
    told.push(notice.actions(offers.collect()).into());
    if let Some(status) = status {
        told.push(Text::new(STATUS_KEY, status).size(TextSize::Small).secondary().into());
    }
    if window.chats.is_some() {
        told.push(Text::new("app/recovery-privacy", Message::RecoveryPrivacy).size(TextSize::Caption).muted().into());
    }
    Stack::column("app/recovery").gap(16).padding([48, 32, 32, 32]).children(told).into()
}

fn view(window: &RecoveryWindow, cx: &mut Cx<RecoveryWindow>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::System, cx.env(), FONT_SIZE);
    theme.dress(cx);
    let catalog = I18nCatalog::new(Locale::default());
    let context = RenderContext { catalog: &catalog, theme: &theme };
    render_node(&page(window), context, |window: &mut RecoveryWindow, intent: UiIntent| {
        let UiIntent::Command(command) = intent else { return };
        let chosen = window.trouble.offers().iter().copied().find(|action| action.key() == command);
        if let Some(action) = chosen {
            window.press(action);
        }
        if let Some(itself) = window.itself.get() {
            itself.wake();
        }
    })
    .h_full()
    .fill(theme.palette.canvas.color())
}
