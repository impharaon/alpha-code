//! The log files of this application, as the released client keeps them (`packages/ui-mac/src/main/logging.ts`):
//! a folder for every run, a file in it for every part of the application, none above 5 MB, and nothing older
//! than a week.
//!
//! What is written is gone through before it reaches the disk: a log is handed on. Whoever writes never waits
//! for a disk; lines that come faster than the disk takes them are counted and left out.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, UNIX_EPOCH};

use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_extensions::encoding::format_iso_utc;

use crate::redaction::SharedText;
use crate::restrict_directory_to_owner;

/// How large a file gets. The one before it stays beside it, under a name of its own.
const LARGEST: u64 = 5 * 1024 * 1024;
const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How many lines wait for the disk.
const WAITING: usize = 4096;

/// Takes what the application writes down of itself.
pub trait LogPort: Send + Sync {
    /// Writes `text` into the log of `part`, soon. The caller waits for nothing.
    fn write(&self, part: &'static str, text: &str);

    /// The application is there for the user. Until then a start touches no disk for its log; what was given is
    /// written now, or when the run ends before.
    fn begin(&self);

    /// Waits until everything is written that was given before, for `within` at most.
    fn settle(&self, within: Duration);

    /// Everything is written that was given before. Nothing is written until [`Self::go_on`], and no file is
    /// open: whoever empties the folder does it meanwhile.
    fn hold(&self);

    /// Like [`Self::hold`], waiting at most `within`. Returns whether the log closed its files in time.
    fn hold_within(&self, within: Duration) -> bool;

    fn go_on(&self);
}

enum Order {
    Line {
        at: UtcTimestamp,
        part: &'static str,
        text: String,
    },
    Begin,
    /// Answered as soon as its turn comes.
    Settle(SyncSender<()>),
    /// Answered once every file is closed, unless `go_on` advanced `resume_epoch` meanwhile.
    Hold(u64, SyncSender<()>),
    GoOn,
}

/// The logs of one run.
pub struct LogFiles {
    clock: Arc<dyn ClockPort>,
    orders: Option<SyncSender<Order>>,
    lost: Arc<Mutex<u64>>,
    resume_epoch: Arc<AtomicU64>,
    writer: Option<JoinHandle<()>>,
}

impl LogFiles {
    /// The log of a run in `root`, the folder of the logs. What is there from more than a week ago goes as it
    /// begins.
    pub fn start(root: &Path, clock: Arc<dyn ClockPort>) -> io::Result<Self> {
        let begun = clock.now_utc();
        let (orders, received) = sync_channel(WAITING);
        let lost = Arc::<Mutex<u64>>::default();
        let resume_epoch = Arc::new(AtomicU64::new(0));
        let writer = Writer {
            root: root.to_path_buf(),
            run: root.join(name_of(begun)),
            begun,
            files: BTreeMap::new(),
            early: Some(Vec::new()),
            held_epoch: None,
            resume_epoch: Arc::clone(&resume_epoch),
            lost: Arc::clone(&lost),
        };
        let writer = std::thread::Builder::new().name(String::from("log")).spawn(move || writer.run(&received))?;
        Ok(Self { clock, orders: Some(orders), lost, resume_epoch, writer: Some(writer) })
    }

    fn order(&self, order: Order) {
        let Some(orders) = &self.orders else { return };
        if let Err(TrySendError::Full(Order::Line { .. })) = orders.try_send(order) {
            let mut lost = self.lost.lock().unwrap_or_else(PoisonError::into_inner);
            *lost = lost.saturating_add(1);
        }
    }
}

impl LogPort for LogFiles {
    fn write(&self, part: &'static str, text: &str) {
        self.order(Order::Line { at: self.clock.now_utc(), part, text: text.to_owned() });
    }

    fn begin(&self) {
        self.order(Order::Begin);
    }

    fn settle(&self, within: Duration) {
        let (written, waits) = sync_channel(1);
        self.order(Order::Settle(written));
        waits.recv_timeout(within).ok();
    }

    fn hold(&self) {
        let _ = self.hold_within(Duration::from_secs(20));
    }

    fn hold_within(&self, within: Duration) -> bool {
        let Some(orders) = &self.orders else { return true };
        let deadline = Instant::now() + within;
        let epoch = self.resume_epoch.load(Ordering::SeqCst);
        let (closed, waits) = sync_channel(1);
        let mut order = Order::Hold(epoch, closed);
        loop {
            match orders.try_send(order) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => return true,
                Err(TrySendError::Full(back)) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    order = back;
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
        waits.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok()
    }

    fn go_on(&self) {
        self.resume_epoch.fetch_add(1, Ordering::SeqCst);
        if let Some(orders) = &self.orders {
            orders.try_send(Order::GoOn).ok();
        }
    }
}

/// What was given is written before the process ends.
impl Drop for LogFiles {
    fn drop(&mut self) {
        self.orders = None;
        if let Some(writer) = self.writer.take() {
            writer.join().ok();
        }
    }
}

/// The name of the folder of a run that began at `begun`.
fn name_of(begun: UtcTimestamp) -> String {
    let iso = format_iso_utc(begun);
    let whole = iso.split('.').next().unwrap_or(&iso);
    whole.replace(['-', ':'], "")
}

/// The file of one part.
struct Part {
    file: File,
    size: u64,
    /// A private key has several lines.
    shared: SharedText,
}

/// What the thread of the log has.
struct Writer {
    root: PathBuf,
    run: PathBuf,
    begun: UtcTimestamp,
    files: BTreeMap<&'static str, Part>,
    /// What was given before the log began.
    early: Option<Vec<(UtcTimestamp, &'static str, String)>>,
    held_epoch: Option<u64>,
    resume_epoch: Arc<AtomicU64>,
    lost: Arc<Mutex<u64>>,
}

impl Writer {
    fn is_held(&self) -> bool {
        self.held_epoch.is_some_and(|epoch| self.resume_epoch.load(Ordering::SeqCst) == epoch)
    }

    fn run(mut self, orders: &Receiver<Order>) {
        while let Ok(order) = orders.recv() {
            match order {
                Order::Line { at, part, text } if self.early.as_ref().is_some_and(|early| early.len() < WAITING) => {
                    self.early.get_or_insert_default().push((at, part, text));
                }
                // A disk that takes nothing leaves nobody to tell: the application goes on without a log.
                Order::Line { at, part, text } if !self.is_held() => {
                    self.begin();
                    let lost = std::mem::take(&mut *self.lost.lock().unwrap_or_else(PoisonError::into_inner));
                    if lost > 0 {
                        self.write(at, part, &format!("{lost} lines came too fast and are left out")).ok();
                    }
                    self.write(at, part, &text).ok();
                }
                Order::Line { .. } => {}
                Order::Begin => self.begin(),
                Order::Settle(written) => {
                    self.begin();
                    written.send(()).ok();
                }
                Order::Hold(epoch, closed) => {
                    self.begin();
                    self.files.clear();
                    if self.resume_epoch.load(Ordering::SeqCst) == epoch {
                        self.held_epoch = Some(epoch);
                    }
                    closed.send(()).ok();
                }
                Order::GoOn => self.held_epoch = None,
            }
        }
        self.begin();
    }

    /// Writes what waited for this. The first time counts.
    fn begin(&mut self) {
        let Some(early) = self.early.take() else { return };
        remove_old(&self.root, self.begun);
        for (at, part, text) in early {
            self.write(at, part, &text).ok();
        }
    }

    fn write(&mut self, at: UtcTimestamp, part: &'static str, text: &str) -> io::Result<()> {
        if self.files.get(part).is_some_and(|open| open.size >= LARGEST) {
            self.files.remove(part);
            fs::rename(self.path(part), self.run.join(format!("{part}.old.log")))?;
        }
        if !self.files.contains_key(part) {
            fs::create_dir_all(&self.run)?;
            restrict_directory_to_owner(&self.root)?;
            let file = OpenOptions::new().create(true).append(true).open(self.path(part))?;
            let size = file.metadata()?.len();
            self.files.insert(part, Part { file, size, shared: SharedText::default() });
        }
        let Some(open) = self.files.get_mut(part) else { return Ok(()) };
        let at = format_iso_utc(at);
        let lines = text.lines().map(|line| format!("[{at}] {}\n", open.shared.scrub(line))).collect::<String>();
        open.file.write_all(lines.as_bytes())?;
        open.size = open.size.saturating_add(u64::try_from(lines.len()).unwrap_or(u64::MAX));
        Ok(())
    }

    fn path(&self, part: &str) -> PathBuf {
        self.run.join(format!("{part}.log"))
    }
}

/// Removes what lies in `root` and was written last more than a week before `now`. A link goes, and not what it
/// leads to.
fn remove_old(root: &Path, now: UtcTimestamp) {
    let now = Duration::from_millis(u64::try_from(now.epoch_millis()).unwrap_or(0));
    let since = UNIX_EPOCH + now.saturating_sub(KEPT_FOR);
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let Ok(about) = fs::symlink_metadata(entry.path()) else { continue };
        if about.modified().is_ok_and(|written| written < since) {
            let path = entry.path();
            if about.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }.ok();
        }
    }
}

/// How large the log of an engine gets before the next engine begins a new one, and how many of the former stay.
const LARGEST_OF_ENGINE: u64 = 25 * 1024 * 1024;
const ENGINE_LOGS_KEPT: usize = 3;
const ENGINE_LOG: &str = "opencode.log";

/// Puts the log an engine writes in `folder` aside when it is too large. An engine only ever appends to it, so
/// this is done before one starts. What cannot be done is left for the next time.
pub fn rotate_engine_log(folder: &Path, now: UtcTimestamp) {
    let active = folder.join(ENGINE_LOG);
    if fs::metadata(&active).is_ok_and(|about| about.len() > LARGEST_OF_ENGINE) {
        fs::rename(&active, folder.join(format!("opencode.{}.log", name_of(now)))).ok();
    }
    let is_former = |name: &str| name.starts_with("opencode.") && name.ends_with(".log") && name != ENGINE_LOG;
    let mut former = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(is_former))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect::<Vec<_>>();
    former.sort();
    for (_, path) in former.iter().rev().skip(ENGINE_LOGS_KEPT) {
        fs::remove_file(path).ok();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::time::SystemTime;

    use codepuppy_contracts::ports::ManualClock;

    use super::*;

    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("codepuppy-log-files-{name}-{}", std::process::id()));
            fs::remove_dir_all(&root).ok();
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn read(&self, file: &str) -> String {
            fs::read_to_string(self.0.join(file)).unwrap()
        }

        fn names(&self) -> Vec<String> {
            let mut names = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect::<Vec<_>>();
            names.sort();
            names
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    fn clock() -> Arc<ManualClock> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
        Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(i64::try_from(now).unwrap())))
    }

    const RUN: &str = "20261224T040506";
    /// 2026-12-24 04:05:06.789 UTC.
    const AT: i64 = 1_798_085_106_789;

    #[test]
    fn every_part_has_a_file_of_its_own_and_no_secret_in_it() {
        let root = Root::new("parts");
        let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(AT)));
        let log = LogFiles::start(&root.0, clock).unwrap();
        log.write("main", "started\napiKey=abc123 for 13800138000");
        log.write("engine", "-----BEGIN PRIVATE KEY-----\nMIIEvQ");
        log.write("engine", "AAAA\n-----END PRIVATE KEY-----\n已连接");
        drop(log);
        let at = "[2026-12-24T04:05:06.789Z]";
        assert_eq!(
            root.read(&format!("{RUN}/main.log")),
            format!("{at} started\n{at} apiKey=[REDACTED] for [REDACTED]\n")
        );
        let engine = root.read(&format!("{RUN}/engine.log"));
        assert!(!engine.contains("MIIEvQ") && !engine.contains("AAAA") && engine.ends_with("已连接\n"), "{engine}");
    }

    #[test]
    fn a_full_file_makes_way_for_a_new_one_and_what_is_a_week_old_goes() {
        let root = Root::new("full");
        let clock = clock();
        let week = SystemTime::now() - KEPT_FOR - Duration::from_secs(60);
        for (old, written) in [("20200101T000000", week), ("20200102T000000", SystemTime::now())] {
            fs::create_dir(root.0.join(old)).unwrap();
            File::open(root.0.join(old)).unwrap().set_modified(written).unwrap();
        }
        let log = LogFiles::start(&root.0, clock.clone()).unwrap();
        let line = "x".repeat(64 * 1024);
        for _ in 0..200 {
            log.write("main", &line);
        }
        drop(log);
        let run = name_of(clock.now_utc());
        assert_eq!(root.names(), ["20200102T000000", &run]);
        let sizes = ["main.log", "main.old.log"].map(|file| fs::metadata(root.0.join(&run).join(file)).unwrap().len());
        assert!(sizes.iter().all(|size| *size > 0 && *size < LARGEST + 70 * 1024), "{sizes:?}");
        assert_eq!(fs::read_dir(root.0.join(&run)).unwrap().count(), 2);
    }

    /// A start has to be quick and leaves nothing behind before there is something to see.
    #[test]
    fn nothing_is_touched_until_the_log_begins_and_then_nothing_is_missing() {
        let root = Root::new("begins");
        let clock = clock();
        let run = name_of(clock.now_utc());
        fs::create_dir(root.0.join("old")).unwrap();
        File::open(root.0.join("old")).unwrap().set_modified(UNIX_EPOCH).unwrap();
        let log = LogFiles::start(&root.0, clock).unwrap();
        log.write("main", "first");
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(root.names(), ["old"]);
        log.begin();
        log.write("main", "second");
        log.settle(Duration::from_secs(20));
        assert_eq!(root.names(), [run.as_str()]);
        let written = root.read(&format!("{run}/main.log"));
        assert!(written.lines().map(|line| line.rsplit(' ').next().unwrap()).eq(["first", "second"]), "{written}");
    }

    /// Whoever empties the folder has it alone for as long.
    #[test]
    fn nothing_is_written_while_the_log_is_held() {
        let root = Root::new("held");
        let clock = clock();
        let run = name_of(clock.now_utc());
        let log = LogFiles::start(&root.0, clock).unwrap();
        log.write("main", "before");
        log.hold();
        assert!(root.read(&format!("{run}/main.log")).ends_with("before\n"), "what was given before is written");
        fs::remove_dir_all(root.0.join(&run)).unwrap();
        log.write("main", "meanwhile");
        log.hold();
        assert_eq!(root.names(), [""; 0]);
        log.go_on();
        log.write("main", "after");
        drop(log);
        let written = root.read(&format!("{run}/main.log"));
        assert!(written.ends_with("after\n") && !written.contains("meanwhile"), "{written}");
    }

    #[test]
    fn the_log_of_an_engine_is_put_aside_once_it_is_large_and_three_of_them_stay() {
        let root = Root::new("engine");
        let now = UtcTimestamp::from_epoch_millis(AT);
        let active = root.0.join(ENGINE_LOG);
        fs::write(&active, "small").unwrap();
        for (age, name) in ["a", "b", "c", "d"].iter().enumerate() {
            let file = File::create(root.0.join(format!("opencode.{name}.log"))).unwrap();
            let written = SystemTime::now() - Duration::from_secs(100 * (age as u64 + 1));
            file.set_modified(written).unwrap();
        }
        fs::write(root.0.join("2026-12-24T040506.log"), "one of a run").unwrap();
        rotate_engine_log(&root.0, now);
        assert_eq!(fs::read_to_string(&active).unwrap(), "small");
        let rest = ["2026-12-24T040506.log", "opencode.a.log", "opencode.b.log", "opencode.c.log", "opencode.log"];
        assert_eq!(root.names(), rest);

        File::options().write(true).open(&active).unwrap().set_len(LARGEST_OF_ENGINE + 1).unwrap();
        rotate_engine_log(&root.0, now);
        let rest = ["2026-12-24T040506.log", "opencode.20261224T040506.log", "opencode.a.log", "opencode.b.log"];
        assert_eq!(root.names(), rest);
        rotate_engine_log(&root.0.join("none"), now);
    }
}
