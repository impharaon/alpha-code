use std::sync::atomic::Ordering;

use super::*;
use crate::test_support::{Counting, Root, next_list_breaks_off, root};

/// 2026-12-24 04:05:06 UTC.
const AT: i64 = 1_798_085_106_000;

fn at(seconds: i64) -> UtcTimestamp {
    UtcTimestamp::from_epoch_millis(AT + seconds * 1000)
}

fn known(ids: &[&str]) -> EngineMigrations {
    EngineMigrations { ids: ids.iter().map(|id| (*id).to_owned()).collect() }
}

/// The database as an engine leaves it that ran `ids`: its own table (`packages/core/src/database/migration.ts`),
/// a chat, and a write-ahead log.
fn chats(name: &str, ids: &[&str]) -> (Root, ChatsDatabase, Arc<Counting>) {
    let (root, _, hardening) = root(name);
    let folder = root.0.join("opencode/data/opencode");
    fs::create_dir_all(&folder).unwrap();
    let database = ChatsDatabase::new(folder.join("opencode.db"), root.0.join("state/backups"), hardening.clone());
    let engine = Connection::open(&database.database).unwrap();
    engine.pragma_update(None, "journal_mode", "wal").unwrap();
    engine
        .execute_batch("CREATE TABLE migration (id TEXT PRIMARY KEY, time_completed INTEGER NOT NULL); CREATE TABLE session (id TEXT)")
        .unwrap();
    for id in ids {
        engine.execute("INSERT INTO migration VALUES (?1, 1)", [id]).unwrap();
    }
    engine.execute("INSERT INTO session VALUES ('ses_a')", []).unwrap();
    (root, database, hardening)
}

fn sessions(path: &Path) -> Vec<String> {
    let connection = Connection::open(path).unwrap();
    let mut rows = connection.prepare("SELECT id FROM session").unwrap();
    rows.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> =
        fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// The rules of `decidePlan` and `diffWatermarks` of the released client.
#[test]
fn a_database_is_held_against_the_migrations_the_engine_knows() {
    let (_root, database, _) = chats("chats-standing", &["1", "2"]);
    for (ids, standing) in [
        (&["1", "2"][..], ChatsStanding::Usable),
        (&["1", "2", "3"], ChatsStanding::Older),
        (&["1"], ChatsStanding::Newer),
        // Newer wins: a copy made for the older one would not help.
        (&["1", "3"], ChatsStanding::Newer),
    ] {
        assert_eq!(database.standing(Some(&known(ids))), standing, "{ids:?}");
    }
    // Without a list nothing is concluded from the migrations.
    assert_eq!(database.standing(None), ChatsStanding::Usable);
    // It was only read.
    assert_eq!(sessions(&database.database), ["ses_a"]);
}

#[test]
fn a_file_that_is_no_database_is_damaged_and_one_nobody_can_read_is_left_to_the_engine() {
    let (_root, database, _) = chats("chats-damaged", &["1"]);
    let known = known(&["1"]);
    // From before the engine kept the table: all of its migrations are due, and it can be copied.
    let write = |sql: &str| Connection::open(&database.database).unwrap().execute_batch(sql).unwrap();
    write("DROP TABLE migration");
    assert_eq!(database.standing(Some(&known)), ChatsStanding::Older);
    database.back_up(at(0)).unwrap();
    // An engine that was ended before it wrote anything left nothing to copy.
    write("DROP TABLE session");
    assert_eq!(database.standing(Some(&known)), ChatsStanding::Usable);
    fs::write(&database.database, "this is no database at all, and longer than its header is\n".repeat(20)).unwrap();
    for known in [Some(&known), None] {
        assert_eq!(database.standing(known), ChatsStanding::Damaged);
    }
    fs::remove_file(&database.database).unwrap();
    assert_eq!(database.standing(Some(&known)), ChatsStanding::Usable, "a first start");
    assert!(!database.database.exists(), "looking at it made one");
}

/// The engine has it open and wrote what is still in its log.
#[test]
fn a_copy_of_a_database_in_use_is_whole_and_the_newest_ones_stay() {
    let (_root, database, hardening) = chats("chats-backup", &["1"]);
    let engine = Connection::open(&database.database).unwrap();
    for made in 0..7 {
        engine.execute("INSERT INTO session VALUES (?1)", [format!("ses_{made}")]).unwrap();
        let copy = database.back_up(at(made)).unwrap();
        assert_eq!(sessions(&copy).last().unwrap(), &format!("ses_{made}"));
    }
    assert_eq!(hardening.restricted.load(Ordering::SeqCst), 7, "the text of the chats is the user's alone");
    let copies = names(database.backups());
    assert_eq!(copies.len(), KEEP);
    assert!(copies.iter().all(|name| name.len() == "opencode-backup-20261224-040506-7.db".len()), "{copies:?}");
    assert_eq!(sessions(&database.newest_backup().unwrap().unwrap()).len(), 8);
}

/// The clock was set back after the last copies, or the computer is in another time zone now.
#[test]
fn a_new_copy_stays_and_is_the_newest_whatever_the_clock_says() {
    let (_root, database, _) = chats("chats-clock-back", &["1"]);
    let engine = Connection::open(&database.database).unwrap();
    let back_up = |said: &str, seconds: i64| {
        engine.execute("INSERT INTO session VALUES (?1)", [said]).unwrap();
        database.back_up(at(seconds)).unwrap()
    };
    let earlier: Vec<_> = (0..KEEP).map(|made| back_up("ses_before", 1200 + made as i64 * 600)).collect();
    // One made in the same second is another one.
    for said in ["ses_new", "ses_newer"] {
        let copy = back_up(said, 600);
        assert!(copy.exists(), "it was the one that had to go");
        assert_eq!(sessions(&copy).last().unwrap(), said);
        assert_eq!(database.newest_backup(), Ok(Some(copy)));
        assert_eq!(names(database.backups()).len(), KEEP);
    }
    assert_eq!(earlier.iter().map(|copy| copy.exists()).collect::<Vec<_>>(), [false, false, true, true, true]);
    database.restore_newest(at(700)).unwrap();
    assert_eq!(sessions(&database.database).last().unwrap(), "ses_newer");
}

/// What a list of the copies does not name may be the newest one. By such a list a new copy would be called the first
/// one of all and go as the oldest, and an older one would be put back as the newest.
#[test]
fn copies_that_were_not_all_told_are_neither_counted_removed_nor_put_back() {
    for told in 0..KEEP {
        let (_root, database, _) = chats("chats-half-a-list", &["1"]);
        let engine = Connection::open(&database.database).unwrap();
        let back_up = |said: &str, seconds: i64| {
            engine.execute("INSERT INTO session VALUES (?1)", [said]).unwrap();
            database.back_up(at(seconds))
        };
        let copies: Vec<_> =
            (0..KEEP).map(|made| back_up(&format!("ses_{made}"), 1200 + made as i64 * 600).unwrap()).collect();
        let half = Err(ChatsError::Storage(StorageFailure::Other));
        // The clock was set back since.
        next_list_breaks_off(told);
        assert_eq!(back_up("ses_new", 600), half, "{told}");
        assert!(copies.iter().all(|copy| copy.exists()), "{told}");
        next_list_breaks_off(told);
        assert_eq!(database.restore_newest(at(700)), half, "{told}");
        assert_eq!(sessions(&database.database).last().unwrap(), "ses_new", "{told}");
        let copy = back_up("ses_newer", 600).unwrap();
        assert_eq!((database.newest_backup(), names(database.backups()).len()), (Ok(Some(copy)), KEEP), "{told}");
        assert!(!copies[0].exists() && copies[1].exists(), "{told}");
    }
}

#[test]
fn a_copy_that_is_not_whole_is_not_kept_and_replaces_nothing() {
    let (root, database, _) = chats("chats-not-whole", &["1"]);
    let target = root.0.join("mine.db");
    fs::write(&target, "what the user has there").unwrap();
    // A disk that lost some of it in the middle.
    let engine = Connection::open(&database.database).unwrap();
    engine.execute_batch("CREATE TABLE message (text TEXT)").unwrap();
    for _ in 0..200 {
        engine.execute("INSERT INTO message VALUES (?1)", ["x".repeat(1000)]).unwrap();
    }
    engine.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    drop(engine);
    let mut bytes = fs::read(&database.database).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle..middle + 20_000].fill(0xAB);
    fs::write(&database.database, bytes).unwrap();
    assert_eq!(database.standing(Some(&known(&["1"]))), ChatsStanding::Usable, "its beginning can be read");
    assert_eq!(database.export(&target, || Ok(true)), Err(ChatsError::NotWhole));
    assert_eq!(database.back_up(at(0)), Err(ChatsError::NotWhole));
    assert_eq!(
        (fs::read_to_string(&target).unwrap().as_str(), names(database.backups()).len()),
        ("what the user has there", 0)
    );
    assert_eq!(names(&root.0), ["mine.db", "opencode", "state"]);

    // SQLite copies this one as if nothing were wrong with it.
    let (_root, database, _) = chats("chats-not-sound", &["1"]);
    let engine = Connection::open(&database.database).unwrap();
    let unsound = "CREATE TABLE message (text TEXT); INSERT INTO message VALUES (NULL); PRAGMA writable_schema = ON;
        UPDATE sqlite_schema SET sql = 'CREATE TABLE message (text TEXT NOT NULL)' WHERE name = 'message';";
    engine.execute_batch(unsound).unwrap();
    drop(engine);
    assert_eq!(database.back_up(at(0)), Err(ChatsError::NotWhole));
    assert_eq!(names(database.backups()).len(), 0);

    let (_root, database, _) = chats("chats-export", &["1"]);
    fs::write(&target, "what the user has there").unwrap();
    database.export(&target, || Ok(true)).unwrap();
    assert_eq!(sessions(&target), ["ses_a"]);
    // Another program was faster at a place that was free, and one beside it is nothing of this copy.
    fs::write(&target, "theirs").unwrap();
    fs::write(root.0.join("mine.db.tmp"), "theirs too").unwrap();
    assert_eq!(database.export(&target, || Ok(false)), Err(ChatsError::Taken));
    let read = |name: &str| fs::read_to_string(root.0.join(name)).unwrap();
    assert_eq!((read("mine.db"), read("mine.db.tmp")), ("theirs".into(), "theirs too".into()));
    // Or it put its own in the place of what the user was asked about, while the copy was made.
    assert_eq!(database.export(&target, || Err(ChatsError::Taken)), Err(ChatsError::Taken));
    assert_eq!((read("mine.db").as_str(), names(&root.0).len()), ("theirs", 4));
    fs::remove_file(&target).unwrap();
    database.export(&target, || Ok(false)).unwrap();
    assert_eq!((sessions(&target), names(&root.0).len()), (vec![String::from("ses_a")], 4), "nothing else is left");
    fs::remove_file(&database.database).unwrap();
    assert_eq!(database.export(&target, || Ok(true)), Err(ChatsError::Nothing));
}

/// What the engine wrote after the copy stands in the log beside it and must not come back into the copy.
#[test]
fn the_newest_copy_takes_the_place_and_what_was_there_is_kept() {
    let (_root, database, _) = chats("chats-restore", &["1"]);
    assert_eq!(database.restore_newest(at(9)), Err(ChatsError::Nothing));
    assert!(database.exists(), "nothing was moved for a copy that is not there");
    database.back_up(at(0)).unwrap();
    let engine = Connection::open(&database.database).unwrap();
    engine.execute("INSERT INTO session VALUES ('ses_later')", []).unwrap();
    // It dies without a word, so its log stays.
    std::mem::forget(engine);
    let kept = database.restore_newest(at(9)).unwrap();
    assert_eq!(sessions(&database.database), ["ses_a"]);
    assert_eq!(sessions(&kept), ["ses_a", "ses_later"]);
    // Interrupted after the move, it is done again.
    fs::remove_file(&database.database).unwrap();
    fs::write(beside(&database.database, "-wal"), "left over").unwrap();
    database.restore_newest(at(20)).unwrap();
    assert_eq!(sessions(&database.database), ["ses_a"]);
}

/// The list beside a packaged engine is made from the engine's own sources, by the released client's script.
#[test]
fn the_list_of_an_engine_is_read_as_it_is_made() {
    let (root, _, _) = root("chats-list");
    fs::create_dir_all(&root.0).unwrap();
    let list = root.0.join("list.json");
    let read = |text: &str| {
        fs::write(&list, text).unwrap();
        EngineMigrations::read(&list)
    };
    assert_eq!(read(r#"{"ids":["a","b"]}"#), Some(known(&["a", "b"])));
    for unusable in [r#"{"ids":[]}"#, "{}", "no list"] {
        assert_eq!(read(unusable), None, "{unusable}");
    }
    assert_eq!(EngineMigrations::read(&root.0.join("none")), None);
}
