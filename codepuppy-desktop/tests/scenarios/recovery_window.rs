//! The window of a start that cannot go on by itself, on a data root of its own. Nothing here has a
//! network, a key chain, an engine or a real window.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_desktop::bootstrap::{FirstWindow, first_window, wake};
use codepuppy_desktop::composition::chats::ChatsOfThisStart;
use codepuppy_desktop::recovery::{
    REASON_KEY, RECOVERY_SIZE, RecoveryAction, RecoveryWindow, SMALLEST_RECOVERY, Trouble,
};
use codepuppy_desktop::{HostEnvironment, LaunchError, LaunchMode, LaunchOptions, claim_data_root};
use codepuppy_platform::{InstanceClaim, claim_root, prepare_channel_root};
use codepuppy_storage::chats::ChatsStanding;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message};

/// As every text of the client.
const ZH: Locale = Locale::ZhCn;

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

impl Root {
    /// One whose database of the chats is `text`, with a copy of it when one `is_copied`.
    fn new(text: &str, is_copied: bool) -> (Self, DataRootLayout) {
        let name = HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let root = Self(std::env::temp_dir().join(format!("cp-recovery-{}", name.as_str())));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.0.clone()).unwrap() };
        prepare_channel_root(&layout).unwrap();
        fs::create_dir_all(root.chats()).unwrap();
        fs::write(root.chats().join("opencode.db"), text).unwrap();
        if is_copied {
            fs::create_dir_all(root.0.join("state/backups")).unwrap();
            fs::write(root.0.join("state/backups/opencode-backup-20261224-010203.db"), "the copy").unwrap();
        }
        (root, layout)
    }

    /// The folder of the database.
    fn chats(&self) -> PathBuf {
        self.0.join("opencode/data/opencode")
    }

    /// What the program opens on it first.
    fn opens(&self) -> FirstWindow {
        self.opens_in(None)
    }

    /// The same with `workspace` as the folder of the launch.
    fn opens_in(&self, workspace: Option<PathBuf>) -> FirstWindow {
        let options = LaunchOptions {
            mode: LaunchMode::Window,
            data_root: Some(self.0.clone()),
            workspace,
            deep_links: Vec::new(),
        };
        match claim_data_root(&options).unwrap() {
            InstanceClaim::First(instance) => first_window(&options, &[], instance),
            other => panic!("somebody has {}: {other:?}", self.0.display()),
        }
    }

    /// What the starts on it wrote down.
    fn log(&self) -> String {
        let runs = fs::read_dir(self.0.join("logs")).unwrap().map(|run| run.unwrap().path().join("main.log"));
        runs.map(|file| fs::read_to_string(file).unwrap()).collect()
    }
}

fn root_with(text: &str, is_copied: bool) -> (Root, Arc<ChatsOfThisStart>) {
    let (root, layout) = Root::new(text, is_copied);
    let ownership = claim_root(&root.0).unwrap().expect("nobody has it");
    let chats = ChatsOfThisStart::new(&layout, &EngineStorageRoots::IsolatedUnderDataRoot, &ownership).unwrap();
    (root, Arc::new(chats))
}

fn no_database() -> String {
    "this is no database at all, and longer than its header is\n".repeat(20)
}

/// How often the application was opened. It fails here: a real one is `bootstrap`'s.
type Opened = Rc<RefCell<usize>>;

struct Shown {
    rt: Runtime<RecoveryWindow>,
    opened: Opened,
}

impl Shown {
    fn new(window: RecoveryWindow, opened: Opened) -> Self {
        let mut rt = window.app("Code Puppy (test)").headless_runtime(RECOVERY_SIZE, Env::new(false, 2.0));
        rt.frame(0.0);
        Self { rt, opened }
    }

    fn of_chats(trouble: Trouble, chats: &Arc<ChatsOfThisStart>) -> Self {
        let opened = Opened::default();
        let noted = Rc::clone(&opened);
        let opens = move || {
            *noted.borrow_mut() += 1;
            Err(LaunchError::EmptyFrame)
        };
        Self::new(RecoveryWindow::of_chats(trouble, Arc::clone(chats), Box::new(opens)), opened)
    }

    /// Presses `action` and waits until it is decided.
    fn press(&mut self, action: RecoveryAction) {
        let (x, y) = self.rt.find(action.key()).unwrap_or_else(|| panic!("{action:?} is not offered"));
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.rt.frame(0.1);
        let until = Instant::now() + Duration::from_secs(20);
        while self.shows(Message::RecoveryRunning) {
            assert!(Instant::now() < until, "{action:?} was not decided");
            self.rt.frame(0.1);
            std::thread::sleep(Duration::from_millis(2));
        }
        self.rt.frame(0.1);
    }

    fn shows(&self, message: Message) -> bool {
        let text = I18nCatalog::new(Locale::default()).text(message).to_owned();
        self.rt.elements().iter().any(|element| element.text.as_deref() == Some(text.as_str()))
    }

    fn offers(&self) -> Vec<RecoveryAction> {
        let all = [
            RecoveryAction::Restore,
            RecoveryAction::BackUpAndContinue,
            RecoveryAction::Continue,
            RecoveryAction::Quit,
        ];
        all.into_iter().filter(|action| self.rt.find(action.key()).is_some()).collect()
    }
}

/// The words of `RecoverySurface.tsx` and the offers of `recovery-adapter.ts`, at commit b6228d9966.
#[test]
fn each_trouble_says_what_the_released_client_says_and_offers_what_it_offers() {
    let catalog = I18nCatalog::new(ZH);
    for (message, text) in [
        (Message::RecoveryKicker, "恢复"),
        (Message::RecoveryRunning, "正在执行恢复操作…"),
        (Message::RecoveryNotDone, "操作未完成，请选择其他安全选项。"),
        (Message::RecoveryPrivacy, "出错记录里没有文件路径和密钥。"),
        (Message::RecoveryDamagedTitle, "会话数据需要恢复"),
        (Message::RecoveryDamagedSummary, "启动时发现本机的对话记录读不出来。为了不弄坏数据，已先暂停启动。"),
        (Message::RecoveryDamagedCard, "对话记录损坏"),
        (Message::RecoveryDamagedBackup, "可以从最近一次可用备份恢复；损坏的数据会保留，不会被静默删除。"),
        (Message::RecoveryDamagedNoBackup, "没有可确认的备份。建议退出应用并处理数据；仍可明确选择继续启动。"),
        (Message::RecoveryNewerTitle, "数据版本高于当前应用"),
        (Message::RecoveryNewerSummary, "此数据由更新版本的 Code Puppy 创建。继续运行可能造成不兼容写入。"),
        (Message::RecoveryNewerCard, "版本不兼容"),
        (Message::RecoveryNewerDetail, "建议退出并升级应用。若必须继续，可以先创建已验证备份。"),
        (Message::RecoveryRestore, "从最近备份恢复"),
        (Message::RecoveryBackUp, "备份后继续"),
        (Message::RecoveryContinue, "仍要继续启动"),
        (Message::RecoveryQuit, "退出应用（推荐）"),
    ] {
        assert_eq!(catalog.text(message), text);
    }
    use RecoveryAction::{BackUpAndContinue, Continue, Quit, Restore};
    assert_eq!(Trouble::ChatsDamaged { has_backup: true }.offers(), [Restore, Quit, Continue]);
    assert_eq!(Trouble::ChatsDamaged { has_backup: false }.offers(), [Quit, Continue]);
    assert_eq!(Trouble::ChatsNewer.offers(), [Quit, BackUpAndContinue, Continue]);
    for standing in [ChatsStanding::Usable, ChatsStanding::Older, ChatsStanding::Unknown] {
        assert_eq!(Trouble::of(standing, true), None, "{standing:?}");
    }
}

#[test]
fn damaged_chats_come_back_from_the_newest_copy_and_the_application_opens() {
    let (root, chats) = root_with(&no_database(), true);
    assert_eq!(chats.standing(), ChatsStanding::Damaged);
    let trouble = Trouble::of(chats.standing(), chats.has_backup()).unwrap();
    let mut shown = Shown::of_chats(trouble, &chats);
    assert!(shown.shows(Message::RecoveryDamagedTitle) && shown.shows(Message::RecoveryDamagedBackup));
    let folder = root.chats();
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "nothing is changed before somebody chose it");
    shown.press(RecoveryAction::Restore);
    assert_eq!(*shown.opened.borrow(), 1);
    assert_eq!(fs::read_to_string(folder.join("opencode.db")).unwrap(), "the copy");
    let kept = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().path());
    let kept = kept.filter(|path| path.to_str().unwrap().contains("opencode.db.corrupt-")).collect::<Vec<_>>();
    assert_eq!(fs::read_to_string(&kept[0]).unwrap(), no_database(), "what was there is kept");
}

/// Whether there is a copy could not be told when the window opened. That is no "none": it is looked for as the user asks
/// for it.
#[test]
fn a_copy_that_could_not_be_looked_for_is_offered_and_put_back() {
    let (root, chats) = root_with(&no_database(), true);
    let (backups, aside) = (root.0.join("state/backups"), root.0.join("state/aside"));
    fs::rename(&backups, &aside).unwrap();
    fs::write(&backups, "no folder for now").unwrap();
    let mut shown = Shown::of_chats(Trouble::of(chats.standing(), chats.has_backup()).unwrap(), &chats);
    assert_eq!(shown.offers(), [RecoveryAction::Restore, RecoveryAction::Continue, RecoveryAction::Quit]);
    fs::remove_file(&backups).unwrap();
    fs::rename(&aside, &backups).unwrap();
    shown.press(RecoveryAction::Restore);
    assert_eq!(*shown.opened.borrow(), 1);
    assert_eq!(fs::read_to_string(root.chats().join("opencode.db")).unwrap(), "the copy");
}

/// What failed would fail again: it stays closed, and the other ways are open.
#[test]
fn a_copy_that_cannot_be_made_leaves_the_other_ways_open() {
    let (root, chats) = root_with(&no_database(), false);
    let mut shown = Shown::of_chats(Trouble::ChatsNewer, &chats);
    shown.press(RecoveryAction::BackUpAndContinue);
    assert!(shown.shows(Message::RecoveryNotDone));
    assert_eq!((*shown.opened.borrow(), shown.rt.state.is_over()), (0, false));
    shown.press(RecoveryAction::BackUpAndContinue);
    assert_eq!(*shown.opened.borrow(), 0);
    shown.press(RecoveryAction::Continue);
    assert_eq!(*shown.opened.borrow(), 1);
    assert_eq!(fs::read_to_string(root.chats().join("opencode.db")).unwrap(), no_database());
}

#[test]
fn leaving_opens_nothing_and_changes_nothing() {
    let (root, chats) = root_with(&no_database(), false);
    let mut shown = Shown::of_chats(Trouble::ChatsDamaged { has_backup: false }, &chats);
    assert_eq!(shown.offers(), [RecoveryAction::Continue, RecoveryAction::Quit]);
    shown.press(RecoveryAction::Quit);
    assert!(shown.rt.state.is_over());
    assert_eq!(*shown.opened.borrow(), 0);
    assert_eq!(fs::read_dir(root.chats()).unwrap().count(), 1);
}

/// An application that cannot be opened is told in the window, whether it was the start or a choice made here.
#[test]
fn a_start_that_fails_says_why_and_can_be_left() {
    let (_root, chats) = root_with(&no_database(), false);
    let mut chosen = Shown::of_chats(Trouble::ChatsDamaged { has_backup: false }, &chats);
    chosen.press(RecoveryAction::Continue);
    let started = Shown::new(RecoveryWindow::not_opened(&LaunchError::EmptyFrame), Opened::default());
    for mut shown in [chosen, started] {
        assert_eq!(*shown.rt.state.trouble(), Trouble::NotOpened(LaunchError::EmptyFrame.to_string()));
        assert!(shown.shows(Message::RecoveryFailedTitle));
        let reason = shown.rt.elements().into_iter().find(|element| element.key.as_deref() == Some(REASON_KEY));
        assert_eq!(reason.unwrap().text, Some(LaunchError::EmptyFrame.to_string()));
        assert_eq!(shown.offers(), [RecoveryAction::Quit]);
        shown.press(RecoveryAction::Quit);
        assert!(shown.rt.state.is_over());
    }
}

/// The program itself looks at the chats before it composes anything on them.
#[test]
fn a_start_on_chats_it_cannot_use_opens_this_window_and_nothing_else() {
    let (damaged, _) = Root::new(&no_database(), true);
    let Err(window) = damaged.opens() else { panic!("it opened damaged chats") };
    assert_eq!(*window.trouble(), Trouble::ChatsDamaged { has_backup: true });
    assert!(damaged.log().contains("asks before it opens the chats: ChatsDamaged"), "{}", damaged.log());

    let sql = |database: &Path, says: &str| {
        let ran = std::process::Command::new("/usr/bin/sqlite3").arg(database).arg(says).output().unwrap();
        assert!(ran.status.success(), "{ran:?}");
        String::from_utf8(ran.stdout).unwrap()
    };
    let later = "CREATE TABLE migration (id TEXT PRIMARY KEY); INSERT INTO migration VALUES ('20990101_later');";

    // The file still begins like a database, and SQLite says of what is in it that it is damaged.
    let (corrupt, _) = Root::new("", true);
    let database = corrupt.chats().join("opencode.db");
    let pages = sql(&database, &format!("{later} SELECT rootpage FROM sqlite_master; PRAGMA page_size;"));
    let mut pages: Vec<usize> = pages.lines().map(|number| number.parse().unwrap()).collect();
    let size = pages.pop().unwrap();
    let mut bytes = fs::read(&database).unwrap();
    pages.iter().for_each(|page| bytes[(page - 1) * size..page * size].fill(0xAB));
    fs::write(&database, bytes).unwrap();
    let Err(window) = corrupt.opens() else { panic!("it opened damaged chats") };
    assert_eq!(*window.trouble(), Trouble::ChatsDamaged { has_backup: true });

    let (newer, _) = Root::new("", false);
    let database = newer.chats().join("opencode.db");
    sql(&database, later);
    let engine = newer.0.join("runtimes/engine");
    fs::create_dir_all(&engine).unwrap();
    let known = r#"{"ids":["20260101_first"]}"#;
    fs::write(engine.join("migrations.json"), known).unwrap();
    let before = fs::read(&database).unwrap();
    let Err(window) = newer.opens() else { panic!("it opened the chats of a newer application") };
    assert_eq!(*window.trouble(), Trouble::ChatsNewer);
    assert_eq!(fs::read(&database).unwrap(), before);
}

/// A process the system started for what is due has nobody to ask: the chats stay as they are, and the next start asks.
#[test]
fn a_start_without_a_window_leaves_such_chats_to_the_user() {
    let (root, _) = Root::new(&no_database(), false);
    let (mode, data_root) = (LaunchMode::Wake, Some(root.0.clone()));
    let options = LaunchOptions { mode, data_root, workspace: None, deep_links: Vec::new() };
    let woken = wake(&options, |_| panic!("nothing is composed on them"));
    assert!(matches!(woken, Ok(None)));
    assert!(root.log().contains("the application asks before it opens the chats"));
    assert_eq!(fs::read_to_string(root.chats().join("opencode.db")).unwrap(), no_database());
    assert!(root.opens().is_err());
}

/// What the window says of a start that failed is in the log as well (with filesystem paths redacted per RT-15):
/// the user sees the full failure on the recovery window and can hand the scrubbed log on without leaking paths.
#[test]
fn a_start_that_fails_is_written_down() {
    let (root, _) = Root::new("", false);
    let bad = root.0.join("a/../b");
    let Err(window) = root.opens_in(Some(bad.clone())) else { panic!("it opened in no folder") };
    let Trouble::NotOpened(reason) = window.trouble().clone() else { panic!("{:?}", window.trouble()) };
    let shown = Shown::new(*window, Opened::default());
    assert!(shown.shows(Message::RecoveryFailedTitle) && shown.shows(Message::RecoveryFailedDetail));
    let drawn = shown.rt.elements().into_iter().find(|element| element.key.as_deref() == Some(REASON_KEY));
    assert_eq!(drawn.and_then(|element| element.text), Some(reason.clone()));
    let scrubbed = codepuppy_platform::redaction::SharedText::default().scrub(&reason);
    assert_eq!(scrubbed, "the --workspace directory is not a canonical absolute directory: [REDACTED]");
    let log = root.log();
    assert!(log.contains(&format!("the application did not open: {scrubbed}")), "{log}");
    assert!(!log.contains(bad.to_string_lossy().as_ref()), "{log}");
}

/// Everything fits the smallest window, in both looks.
#[test]
fn nothing_is_cut_off() {
    let (_root, chats) = root_with(&no_database(), true);
    for trouble in [Trouble::ChatsDamaged { has_backup: true }, Trouble::ChatsNewer] {
        for dark in [false, true] {
            let opens = Box::new(|| Err(LaunchError::EmptyFrame));
            let window = RecoveryWindow::of_chats(trouble.clone(), Arc::clone(&chats), opens);
            let mut rt = window.app("Code Puppy (test)").headless_runtime(SMALLEST_RECOVERY, Env::new(dark, 2.0));
            rt.frame(0.0);
            for element in rt.elements() {
                let [x, y, w, h] = element.rect;
                let fits = x >= 0.0 && y >= 0.0 && x + w <= SMALLEST_RECOVERY.0 && y + h <= SMALLEST_RECOVERY.1;
                assert!(fits, "{:?} is cut off at {:?}", element.key, element.rect);
            }
        }
    }
}
