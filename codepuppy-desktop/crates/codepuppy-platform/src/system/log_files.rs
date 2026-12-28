//! The log files of this application, as the released client keeps them (`packages/ui-mac/src/main/logging.ts`):
//! a folder for every run, a file in it for every part of the application, none above 5 MB, and nothing older
//! than a week.
//!
//! What is written is gone through before it reaches the disk: a log is handed on. Whoever writes never waits
//! for a disk; lines that come faster than the disk takes them are counted and left out.
//!
//! Of most lines nobody hears whether the disk took them. Of a [`Record`] everybody can: it is saved once it survives
//! a power cut, and else it is missing, also when nobody can say.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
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

    /// The same with something that has to be there: the record says what became of it.
    fn keep(&self, part: &'static str, text: &str) -> Arc<Record>;

    /// Writes `record` once more, under the time it was given first, unless it is there by now.
    fn keep_again(&self, record: &Arc<Record>);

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

/// What the disk made of a [`Record`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    Saved,
    NotSaved,
    /// It did not say in time.
    Unknown,
}

/// Where a [`Record`] stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordStanding {
    /// `None` while it is on its way to the disk.
    pub kept: Option<Kept>,
    /// It was missing, and was given to the disk once more.
    pub is_given_again: bool,
}

impl RecordStanding {
    /// Nobody can say that it is there. Of one that was only just given that is not said yet.
    pub fn is_missing(self) -> bool {
        self.kept.map_or(self.is_given_again, |kept| kept != Kept::Saved)
    }
}

/// Something that has to be in the log, and what became of it.
pub struct Record {
    at: UtcTimestamp,
    part: &'static str,
    text: String,
    state: Mutex<RecordState>,
    answered: Condvar,
}

struct RecordState {
    standing: RecordStanding,
    /// The log has it in hand. It has it once at a time, so that it is never written twice.
    is_out: bool,
}

impl Record {
    fn state(&self) -> MutexGuard<'_, RecordState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn standing(&self) -> RecordStanding {
        self.state().standing
    }

    /// What the disk made of it, for which this waits at most `within`. A later answer still counts.
    pub fn settle(&self, within: Duration) -> Kept {
        let is_on_its_way = |state: &mut RecordState| state.standing.kept.is_none();
        let waited = self.answered.wait_timeout_while(self.state(), within, is_on_its_way);
        let (mut state, _) = waited.unwrap_or_else(PoisonError::into_inner);
        *state.standing.kept.get_or_insert(Kept::Unknown)
    }

    /// The log is done with it.
    fn answer(&self, kept: Kept) {
        let mut state = self.state();
        if std::mem::take(&mut state.is_out) {
            state.standing.kept = Some(kept);
            self.answered.notify_all();
        }
    }
}

/// A record the log has in hand. It is answered in any case: whoever drops it did not write it.
struct Handed(Arc<Record>);

impl Drop for Handed {
    fn drop(&mut self) {
        self.0.answer(Kept::NotSaved);
    }
}

enum Order {
    Line {
        at: UtcTimestamp,
        part: &'static str,
        text: String,
    },
    Keep(Handed),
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
            shared: BTreeMap::new(),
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

    fn keep(&self, part: &'static str, text: &str) -> Arc<Record> {
        let state = Mutex::new(RecordState { standing: RecordStanding::default(), is_out: true });
        let (at, text) = (self.clock.now_utc(), text.to_owned());
        let record = Arc::new(Record { at, part, text, state, answered: Condvar::new() });
        self.order(Order::Keep(Handed(Arc::clone(&record))));
        record
    }

    fn keep_again(&self, record: &Arc<Record>) {
        let is_to_be_handed = {
            let mut state = record.state();
            state.standing.is_given_again = true;
            if state.standing.kept == Some(Kept::Saved) {
                return;
            }
            state.standing.kept = None;
            !std::mem::replace(&mut state.is_out, true)
        };
        if is_to_be_handed {
            self.order(Order::Keep(Handed(Arc::clone(record))));
        }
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

/// `text` under the time it was given, gone through line by line.
fn lines_of(at: UtcTimestamp, text: &str, shared: &mut SharedText) -> String {
    let at = format_iso_utc(at);
    text.lines().map(|line| format!("[{at}] {}\n", shared.scrub(line))).collect()
}

/// The file of one part.
struct Part {
    file: File,
    size: u64,
}

/// What the thread of the log has.
struct Writer {
    root: PathBuf,
    run: PathBuf,
    begun: UtcTimestamp,
    files: BTreeMap<&'static str, Part>,
    /// A private key has several lines.
    shared: BTreeMap<&'static str, SharedText>,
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
                // Nobody asks what became of a line: the application goes on without a log.
                Order::Line { at, part, text } if !self.is_held() => {
                    self.begin();
                    let lost = std::mem::take(&mut *self.lost.lock().unwrap_or_else(PoisonError::into_inner));
                    if lost > 0 {
                        self.write(at, part, &format!("{lost} lines came too fast and are left out")).ok();
                    }
                    self.write(at, part, &text).ok();
                }
                Order::Keep(record) if !self.is_held() => {
                    self.begin();
                    if self.keep(&record.0).is_ok() {
                        record.0.answer(Kept::Saved);
                    }
                }
                Order::Line { .. } | Order::Keep(_) => {}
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
        let lines = lines_of(at, text, self.shared.entry(part).or_default());
        self.append(part, &lines, |_| Ok(()))
    }

    /// Writes `record` and returns once it survives a power cut.
    fn keep(&mut self, record: &Record) -> io::Result<()> {
        // It goes into the file that has the name now: whoever emptied the folder removed the one that is open.
        self.files.remove(record.part);
        // It is whole, and never part of a key that was begun before it.
        let lines = lines_of(record.at, &record.text, &mut SharedText::default());
        self.append(record.part, &lines, File::sync_all)
    }

    /// Puts `lines` at the end of the file of `part`, where `confirm` finds them. What does not get through whole leaves
    /// nothing behind: a part of it would run into what comes next, and it may be given again.
    fn append(
        &mut self,
        part: &'static str,
        lines: &str,
        confirm: impl FnOnce(&File) -> io::Result<()>,
    ) -> io::Result<()> {
        let path = self.path(part);
        if self.files.get(part).is_some_and(|open| open.size >= LARGEST) {
            self.files.remove(part);
            fs::rename(&path, self.run.join(format!("{part}.old.log")))?;
        }
        let open = match self.files.entry(part) {
            Entry::Occupied(open) => open.into_mut(),
            Entry::Vacant(closed) => {
                fs::create_dir_all(&self.run)?;
                restrict_directory_to_owner(&self.root)?;
                let file = OpenOptions::new().create(true).append(true).open(path)?;
                let size = file.metadata()?.len();
                closed.insert(Part { file, size })
            }
        };
        let written = open.file.write_all(lines.as_bytes()).and_then(|()| confirm(&open.file));
        if written.is_ok() {
            open.size = open.size.saturating_add(u64::try_from(lines.len()).unwrap_or(u64::MAX));
        } else if open.file.metadata().is_ok_and(|about| about.len() > open.size) {
            open.file.set_len(open.size).ok();
        }
        written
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
    use std::io::{BufRead, BufReader};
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

    /// Longer than any disk of these cases takes to answer.
    const SOON: Duration = Duration::from_secs(20);

    fn stands(record: &Record) -> (Option<Kept>, bool, bool) {
        let standing = record.standing();
        (standing.kept, standing.is_given_again, standing.is_missing())
    }

    /// What has to be there is written once, under the time it was given, whatever kept the disk from taking it before.
    #[test]
    fn a_record_is_missing_until_it_is_in_its_file_and_is_there_once() {
        let root = Root::new("record");
        let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(AT)));
        let log = LogFiles::start(&root.0, clock.clone()).unwrap();
        let file = format!("{RUN}/main.log");
        // A folder in its place, as whatever else cannot be opened.
        fs::create_dir_all(root.0.join(&file)).unwrap();
        let record = log.keep("main", "a page failed for 13800138000");
        assert_eq!((record.settle(SOON), stands(&record)), (Kept::NotSaved, (Some(Kept::NotSaved), false, true)));
        clock.advance_millis(60_000);
        log.keep_again(&record);
        assert_eq!((record.settle(SOON), stands(&record)), (Kept::NotSaved, (Some(Kept::NotSaved), true, true)));

        fs::remove_dir(root.0.join(&file)).unwrap();
        log.hold();
        log.keep_again(&record);
        assert_eq!(record.settle(SOON), Kept::NotSaved, "whoever empties the folder has it alone");
        log.go_on();
        for _ in 0..2 {
            log.keep_again(&record);
            assert_eq!((record.settle(SOON), stands(&record)), (Kept::Saved, (Some(Kept::Saved), true, false)));
        }
        let line = "[2026-12-24T04:05:06.789Z] a page failed for [REDACTED]\n";
        assert_eq!(root.read(&file), line);

        // The file that was open is nobody's any more.
        fs::remove_dir_all(root.0.join(RUN)).unwrap();
        let next = log.keep("main", "another one");
        assert_eq!((next.settle(SOON), stands(&next)), (Kept::Saved, (Some(Kept::Saved), false, false)));
        assert_eq!(root.read(&file), "[2026-12-24T04:06:06.789Z] another one\n");
    }

    /// Nobody waits longer than they said for a disk that does not answer, and no yes is made of that. What it says
    /// later still counts. A disk that takes a record and does not confirm it did not save it either.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_disk_that_does_not_answer_or_does_not_confirm_it_did_not_save_it() {
        /// Whoever opens or fills this waits for somebody who reads it. A log in a case that failed would for ever.
        struct Pipe(PathBuf);

        impl Pipe {
            fn read(&self) -> io::Result<File> {
                File::options().read(true).write(true).open(&self.0)
            }
        }

        impl Drop for Pipe {
            fn drop(&mut self) {
                let reads = self.read();
                std::thread::spawn(move || io::copy(&mut reads?, &mut io::sink()));
            }
        }

        let root = Root::new("silent");
        let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(AT)));
        let log = LogFiles::start(&root.0, clock).unwrap();
        let file = root.0.join(RUN).join("main.log");
        fs::create_dir(root.0.join(RUN)).unwrap();
        assert!(std::process::Command::new("/usr/bin/mkfifo").arg(&file).status().unwrap().success());
        let pipe = Pipe(file.clone());
        let record = log.keep("main", "a page failed");
        assert_eq!(stands(&record), (None, false, false), "nobody can say yet");
        assert_eq!((record.settle(Duration::from_millis(50)), record.standing().is_missing()), (Kept::Unknown, true));
        log.keep_again(&record);
        assert_eq!(stands(&record), (None, true, true), "it is on its way again");
        assert_eq!(record.settle(Duration::from_millis(50)), Kept::Unknown);
        for _ in 0..=WAITING {
            log.write("main", "faster than the disk");
        }
        let last = log.keep("main", "nobody takes it");
        assert_eq!(stands(&last), (Some(Kept::NotSaved), false, true), "nothing is left on its way");

        let mut reads = BufReader::new(pipe.read().unwrap());
        let until = Instant::now() + SOON;
        while record.standing().kept == Some(Kept::Unknown) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(stands(&record), (Some(Kept::Saved), true, false));
        let mut lines = [String::new(), String::new()];
        for line in &mut lines {
            reads.read_line(line).unwrap();
        }
        assert!(
            lines[0].ends_with("] a page failed\n") && !lines[1].ends_with(&lines[0]),
            "it is there once: {lines:?}"
        );

        drop(reads);
        log.hold();
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("/dev/null", &file).unwrap();
        log.go_on();
        log.keep_again(&last);
        assert_eq!(last.settle(SOON), Kept::NotSaved, "it took the line and did not confirm it");
    }

    /// A full disk takes a part of what it is given. That is taken back: half of it would run into the next line.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_full_disk_did_not_save_it_and_keeps_no_part_of_it() {
        struct Disk(Root);

        impl Drop for Disk {
            fn drop(&mut self) {
                hdiutil(&["detach", "-quiet", "-force"], &[&self.0.0.join("disk")]);
            }
        }

        fn hdiutil(words: &[&str], paths: &[&Path]) -> bool {
            let args = words.iter().map(Into::into).chain(paths.iter().map(Into::into)).collect();
            let (program, timeout) = (Path::new("/usr/bin/hdiutil"), Duration::from_secs(60));
            let run = crate::subprocess::ToolRun { program, args, stdin: Vec::new(), timeout, stdout_cap: 1024 };
            crate::subprocess::run(run).is_ok_and(|done| done.status.success())
        }

        let root = Root::new("full-disk");
        let (image, folder) = (root.0.join("disk.dmg"), root.0.join("disk"));
        assert!(hdiutil(&["create", "-quiet", "-size", "2m", "-fs", "HFS+", "-volname", "check"], &[&image]));
        assert!(hdiutil(&["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"], &[&folder, &image]));
        let disk = Disk(root);
        let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(AT)));
        let log = LogFiles::start(&folder, clock).unwrap();
        log.write("main", "before");
        log.settle(SOON);
        let filler = folder.join("filler");
        let mut fills = File::create(&filler).unwrap();
        for size in [64 * 1024, 512, 1] {
            while fills.write_all(&vec![1; size]).is_ok() {}
        }
        fills.sync_all().ok();
        // Longer than what is left of the last block of its file.
        let said = "a page failed ".repeat(600);
        let record = log.keep("main", &said);
        assert_eq!(record.settle(SOON), Kept::NotSaved);
        let file = format!("disk/{RUN}/main.log");
        let before = "[2026-12-24T04:05:06.789Z] before\n";
        assert_eq!(disk.0.read(&file), before);

        drop(fills);
        fs::remove_file(&filler).unwrap();
        log.keep_again(&record);
        assert_eq!(record.settle(SOON), Kept::Saved);
        assert_eq!(disk.0.read(&file), format!("{before}[2026-12-24T04:05:06.789Z] {said}\n"));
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
