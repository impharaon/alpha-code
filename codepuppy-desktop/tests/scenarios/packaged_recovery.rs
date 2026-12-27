//! What a user has left when the engine of the packaged application dies while something is under way: it comes back by
//! itself, says what was cut off, and nothing is done or sent twice. The engine is always ended as a crash ends it
//! (`kill -9`). `scripts/native-package/verify-scenes.ts --only recovery` runs this on a candidate; that an old card
//! allows nothing any more is `an_answer_to_the_engine_that_is_gone_allows_nothing` of `packaged_permissions.rs`.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packaged.rs"]
mod packaged;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/told.rs"]
mod told;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use candidate::*;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, RunPhase, ScheduleSpec};
use codepuppy_contracts::entities::{AutomationId, EngineGeneration, MessageId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_desktop::{NoticeClicks, Notices, Surface};
use codepuppy_engine::life::{Fact as LifeFact, Life, Need as LifeNeed, Next as LifeNext};
use codepuppy_platform::system::notifications::NotificationTarget;
use codepuppy_session::timeline::{HistorySnapshot, MessageRole, PartPayload};
use codepuppy_ui::components::{menu_item_key, queued_menu_key};
use codepuppy_ui::host::Env;
use entrypoints::*;
use feature_conversation::{COMPACT, CONTEXT_BUTTON, CUT_OFF, OUT_OF_REACH, QUEUE, READ_AGAIN, STOP};
use packaged::*;
use serde_json::{Value, json};
use support::*;
use told::Told;

/// The automatic recovery pauses and count owned by [`Life`], without hardcoding numbers here.
fn recovery_pauses() -> Vec<Duration> {
    let mut life = Life::default();
    let mut now_ns = 0u64;
    let mut generation = 1u64;
    let first = EngineGeneration::new(generation);
    life.take(LifeFact::Starts(first), MonotonicInstant::from_nanos(now_ns));
    life.take(LifeFact::Started(first), MonotonicInstant::from_nanos(now_ns));
    life.take(LifeFact::Ended(first), MonotonicInstant::from_nanos(now_ns));
    let mut pauses = Vec::new();
    while let LifeNext::BringBack(pause) = life.next(LifeNeed::Nobody, MonotonicInstant::from_nanos(now_ns)) {
        pauses.push(pause);
        now_ns += u64::try_from(pause.as_nanos()).unwrap();
        generation += 1;
        let next = EngineGeneration::new(generation);
        life.take(LifeFact::BringingBack, MonotonicInstant::from_nanos(now_ns));
        life.take(LifeFact::Starts(next), MonotonicInstant::from_nanos(now_ns));
        life.take(LifeFact::NotStarted(next), MonotonicInstant::from_nanos(now_ns));
        life.take(LifeFact::NotBroughtBack, MonotonicInstant::from_nanos(now_ns));
    }
    pauses
}

/// Every user message id in `history` whose text contains `needle`.
fn user_message_ids(history: &HistorySnapshot, needle: &str) -> Vec<MessageId> {
    history
        .messages
        .iter()
        .filter(|message| {
            message.role == MessageRole::User
                && message
                    .parts
                    .iter()
                    .any(|part| matches!(&part.payload, PartPayload::Text(text) if text.text.contains(needle)))
        })
        .map(|message| message.id.clone())
        .collect()
}

/// Has the model run `calls`, waits until `began` says that they are under way, and ends the engine.
fn cut_off(run: &mut Run, calls: &[(&str, Value)], waits: Option<&str>, began: &Path) -> u32 {
    run.types(&tools_of(&[calls]), "conversation/send");
    run.wait("the command", |_| began.exists());
    if let Some(text) = waits {
        run.queues(text);
    }
    run.chat.kills()
}

/// Step 1. What tells the engine of changed files is a program of the application: signed with it, and the very file
/// its manifest names.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn what_follows_the_files_is_the_one_the_manifest_names() {
    let app = PathBuf::from(std::env::var_os(CANDIDATE_APP).unwrap());
    let engine = app.join("Contents/Resources/runtimes/engine");
    let manifest = std::fs::read_to_string(engine.join("runtime-manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest).unwrap();
    let watcher = engine.join("assets/@parcel/watcher-darwin-arm64/watcher.node");
    let told = Command::new("/usr/bin/shasum").args(["-a", "256"]).arg(&watcher).output().unwrap();
    let digest = String::from_utf8(told.stdout).unwrap();
    assert_eq!(manifest["repaired"][0]["sha256"].as_str(), digest.split_whitespace().next());
    let signed = Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&app).output().unwrap();
    assert!(signed.status.success(), "{}", String::from_utf8_lossy(&signed.stderr));
}

/// Step 2. A long command runs and one more message waits.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_turn_that_is_cut_off_says_so_and_what_waits_goes_out_once() {
    let bench = Bench::new("cut-off");
    let mut run = Run::start(&bench);
    let (began, ended) = (bench.project().join("began"), bench.project().join("ended"));
    let long = notes(&format!("touch '{}'; sleep 45;", began.display()), &ended);
    let gone = cut_off(&mut run, std::slice::from_ref(&long), Some("and then tell me"), &began);
    run.is_back(gone);
    run.wait("that it says so", |rt| node(rt, CUT_OFF).is_some() && node(rt, STOP).is_none());
    assert_eq!(waiting(&run.rt), ["and then tell me"], "what waits is still there");

    run.types("go on", "conversation/send");
    let chat = Rc::clone(&run.chat);
    run.wait("the answer", |_| bench.told("go on") == 1 && chat.is_idle());
    assert_eq!((bench.told("and then tell me"), bench.told("sleep 45")), (1, 1), "each message once");
    assert!(node(&run.rt, CUT_OFF).is_none() && waiting(&run.rt).is_empty());
    assert_eq!(lines_of(&ended), 0, "the command is not done again");
    run.quits();
}

/// Step 3. Every engine that comes is ended at once, until the application gives up. The user has it try once more.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn an_engine_that_does_not_come_back_is_brought_back_by_hand() {
    let pauses = recovery_pauses();
    let limit = pauses.len();
    assert!(limit > 0, "life.rs must allow at least one automatic recovery");
    let bench = Bench::new("gives-up");
    let mut run = Run::start(&bench);
    run.greets();
    let mut ended = 0;
    while node(&run.rt, OUT_OF_REACH).is_none() {
        assert!(ended <= limit, "it started more than {limit} automatic recoveries after the first loss");
        let killed_at = bench.machine.world.clock.monotonic();
        let gone = run.chat.kills();
        ended += 1;
        let chat = Rc::clone(&run.chat);
        run.wait("the next engine, or that there is none", |rt| {
            bench.time_passes();
            chat.pid().is_some_and(|pid| pid != gone) || node(rt, OUT_OF_REACH).is_some()
        });
        if node(&run.rt, OUT_OF_REACH).is_none() {
            let pause = pauses[ended - 1];
            let elapsed = Duration::from_nanos(bench.machine.world.clock.monotonic().saturating_elapsed_since(killed_at));
            assert!(
                elapsed >= pause,
                "recovery #{ended} arrived after {elapsed:?}, before life.rs pause {pause:?}"
            );
        }
    }
    assert_eq!(ended, limit + 1, "expected 1 initial loss + {limit} automatic recoveries from life.rs before giving up");
    // After giving up, advancing past the longest pause must not start another engine automatically.
    let longest = pauses.last().copied().unwrap_or_default();
    bench.machine.world.clock.advance_millis(u32::try_from(longest.as_millis()).unwrap() + 1_000);
    for _ in 0..5 {
        refresh(&mut run.rt);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(node(&run.rt, OUT_OF_REACH).is_some() && run.chat.pid().is_none(), "it restarted after giving up");
    press(&mut run.rt, READ_AGAIN);
    run.is_back(0);
    run.wait("the chat", |rt| node(rt, OUT_OF_REACH).is_none());
    let file = bench.project().join("again");
    run.does(&[&[notes("", &file)]]);
    assert_eq!(lines_of(&file), 1);
    run.quits();
}

/// Step 4. No window is open. The notice is noted in place of being shown: nothing comes on the screen of anybody.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn one_notice_tells_of_a_turn_that_is_cut_off_without_a_window() {
    let bench = Bench::new("notice");
    let mut run = Run::start(&bench);
    let (told, clicks) = (Arc::<Told>::default(), Arc::<NoticeClicks>::default());
    run.chat.host.notify_by(Notices { port: told.clone(), clicks: clicks.clone() });
    go(&mut run.rt, Surface::Settings);
    press(&mut run.rt, "settings/tab-notifications");
    press(&mut run.rt, "settings/notify-errors");
    go_to_chat_alone(&mut run.rt);
    let began = bench.project().join("began");
    let long = notes(&format!("touch '{}'; sleep 45;", began.display()), &bench.project().join("ended"));
    run.types(&tools_of(&[&[long]]), "conversation/send");
    run.wait("the command", |_| began.exists());
    let session = run.chat.session().unwrap();
    let Run { chat, .. } = run;
    chat.host.close_window(chat.window);
    let gone = chat.kills();
    let end = Instant::now() + ENGINE_PATIENCE;
    while told.notices.lock().unwrap().is_empty() {
        assert!(Instant::now() < end, "nobody was told");
        bench.time_passes();
        chat.host.run_due_work();
        chat.host.flush_background();
        std::thread::sleep(Duration::from_millis(50));
    }
    // A second one would come as soon as the next engine is there.
    let end = Instant::now() + Duration::from_secs(10);
    let mut came_back = false;
    while Instant::now() < end {
        bench.time_passes();
        chat.host.run_due_work();
        chat.host.flush_background();
        came_back |= chat.pid().is_some_and(|pid| pid != gone);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(came_back, "the next engine did not come back");
    let notices = told.notices.lock().unwrap().clone();
    let [notice] = notices.as_slice() else { panic!("{notices:?}") };
    assert!(matches!(&notice.target, NotificationTarget::Chat { session: of, .. } if *of == session), "{notice:?}");
    clicks.on(&notice.target);
    // Open a headless window on another surface so consuming the queued notice click must navigate back to `session`.
    let mut reopened = opened(chat.host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
    assert!(
        comes(&mut reopened, ENGINE_PATIENCE, |rt| {
            bench.time_passes();
            host_of(rt).shows(id_of(rt), Surface::Conversation)
                && host_of(rt).chat(id_of(rt)).and_then(|c| c.session) == Some(session.clone())
                && node(rt, CUT_OFF).is_some()
        }),
        "clicking the cut-off notice did not reopen chat {session}; surface={:?}, chat={:?}",
        chat.host.window(id_of(&reopened)).map(|w| w.surface),
        chat.host.chat(id_of(&reopened)),
    );
    drop(reopened);
    let report = chat.host.shutdown(Duration::from_secs(20));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
}

/// Step 5. Nothing is under way.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn an_engine_that_dies_while_nothing_runs_comes_back_by_itself() {
    let bench = Bench::new("idle");
    let mut run = Run::start(&bench);
    let chat = Rc::clone(&run.chat);
    run.wait("the engine", |_| chat.pid().is_some());
    let gone = run.chat.kills();
    run.is_back(gone);
    let file = bench.project().join("first");
    run.does(&[&[notes("", &file)]]);
    assert_eq!(lines_of(&file), 1);
    assert!(node(&run.rt, CUT_OFF).is_none() && node(&run.rt, OUT_OF_REACH).is_none());
    run.quits();
}

/// Step 6. The watcher of the files was what an engine died of.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn many_changed_files_and_folders_that_open_and_close_end_no_engine() {
    let bench = Bench::new("changes");
    let mut run = Run::start(&bench);
    run.greets();
    let engine = run.chat.pid();
    let (project, beside) = (bench.project(), bench.beside.clone());
    for round in 0..12 {
        for folder in [&project, &beside] {
            let folder = folder.join(format!("round-{round}"));
            std::fs::create_dir_all(&folder).unwrap();
            for file in 0..200 {
                std::fs::write(folder.join(format!("{file}.txt")), "changed").unwrap();
            }
        }
        run.opens(if round % 2 == 0 { &beside } else { &project });
        std::fs::remove_dir_all(project.join(format!("round-{round}"))).unwrap();
    }
    let file = project.join("last");
    run.does(&[&[notes("", &file)]]);
    assert_eq!((run.chat.pid(), lines_of(&file)), (engine, 1));
    run.quits();
}

/// Step 7. A subagent works beside the chat.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_chat_goes_on_after_its_subagent_was_cut_off() {
    let bench = Bench::new("subagent");
    let mut run = Run::start(&bench);
    let (began, ended) = (bench.project().join("began"), bench.project().join("ended"));
    let long = notes(&format!("touch '{}'; sleep 45;", began.display()), &ended);
    let task = json!({ "agent": "general", "description": "take long", "prompt": tools_of(&[&[long]]) });
    let gone = cut_off(&mut run, &[("subagent", task)], None, &began);
    run.is_back(gone);
    run.wait("that it says so", |rt| node(rt, CUT_OFF).is_some());
    let file = bench.project().join("next");
    run.does(&[&[notes("", &file)]]);
    assert_eq!((lines_of(&file), lines_of(&ended)), (1, 0));
    run.quits();
}

/// Step 8. An automation runs a command and the engine dies. That run ends as not finished, and the next one starts.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_run_that_is_cut_off_ends_and_the_next_one_starts() {
    let bench = Bench::new("automation");
    let mut run = Run::start(&bench);
    run.greets();
    let (began, ended) = (bench.project().join("began"), bench.project().join("ended"));
    // The first run waits for a long time, and every later one finds that it began before.
    let first = format!("if [ ! -e '{0}' ]; then touch '{0}'; sleep 45; fi;", began.display());
    let task = AutomationTask {
        id: AutomationId::new("brief").unwrap(),
        name: String::from("brief"),
        prompt: tools_of(&[&[notes(&first, &ended)]]),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 5 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: bench.machine.world.clock.now_utc(),
        next_due: None,
    };
    let host = run.chat.host.clone();
    host.upsert_automation(task).unwrap();
    let phases = || {
        bench.time_passes();
        host.poll_automation_schedule();
        host.automation_snapshot().unwrap().runs.iter().map(|run| run.phase.clone()).collect::<Vec<_>>()
    };
    let has_ended =
        |phase: &RunPhase| matches!(phase, RunPhase::Failed { .. } | RunPhase::Succeeded { .. } | RunPhase::Cancelled);
    bench.machine.world.clock.advance_millis(5 * 60_000);
    run.wait("the first run", |_| !phases().is_empty() && began.exists());
    run.chat.kills();
    println!("as the engine went: {:?}", phases());
    run.wait("its end", |_| phases().iter().all(has_ended));
    assert_eq!((phases().len(), lines_of(&ended)), (1, 0), "{:?}", phases());
    let cut_off = format!("{:?}", phases());
    bench.machine.world.clock.advance_millis(5 * 60_000);
    run.wait("the next run", |_| phases().len() == 2 && phases().iter().all(has_ended));
    assert_eq!(lines_of(&ended), 1, "{:?}", phases());
    println!("the run that was cut off ended as {cut_off}");
    run.quits();
}

/// Step 10. The user picked another tier and sent nothing in it when the engine died.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_tier_that_was_only_picked_is_not_that_of_what_waited() {
    let bench = Bench::new("picked");
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::ReadOnly);
    run.greets();
    run.picks(PermissionTier::Auto);
    let (began, ended, waits) = (bench.project().join("began"), bench.project().join("ended"), run.pair());
    let long = notes(&format!("touch '{}'; sleep 45;", began.display()), &ended);
    let waited = tools_of(&[&waits.calls("shell")]);
    let gone = {
        run.types(&tools_of(&[&[long]]), "conversation/send");
        run.wait("the command", |_| began.exists());
        run.queues(&waited);
        run.picks(PermissionTier::FullUnsandboxed);
        run.chat.kills()
    };
    run.is_back(gone);
    run.wait("that it says so", |rt| node(rt, CUT_OFF).is_some() && node(rt, STOP).is_none());
    assert_eq!(waiting(&run.rt), [waited.as_str()], "what waits is still there");
    run.picks(PermissionTier::Auto);
    run.types("go on", "conversation/send");
    let asked = run.is_asked(&waited);
    assert_eq!(
        waits.effect(&asked),
        json!({ "projectWritten": true, "projectCards": 0, "outsideWritten": false, "outsideCards": 1 }),
        "without a sandbox was picked and never sent"
    );
    let session = run.chat.session().unwrap();
    // Refusing `&waited` stops that turn; `"go on"` was admitted once and waits in the queue until sent.
    run.wait("go on waiting in the queue after refusal", |rt| waiting(rt) == ["go on"]);
    let before_send = run.chat.engine().fetch_history_snapshot(&session).unwrap();
    let [queued_go_on] = before_send.inbox.as_slice() else {
        panic!("expected \"go on\" admitted once in engine inbox after refusal, got {:?}", before_send.inbox);
    };
    assert_eq!(queued_go_on.text, "go on");
    let queued_go_on_id = queued_go_on.id.clone();

    let menu = queued_menu_key(QUEUE, 0);
    press(&mut run.rt, &menu);
    press(&mut run.rt, &menu_item_key(&menu, 0));
    let chat = Rc::clone(&run.chat);
    run.wait("go on to be answered", |rt| bench.told("go on") == 1 && chat.is_idle() && waiting(rt).is_empty());
    let history = run.chat.engine().fetch_history_snapshot(&session).unwrap();
    assert!(history.inbox.is_empty(), "engine inbox is not empty: {:?}", history.inbox);
    assert!(waiting(&run.rt).is_empty(), "ui queue is not empty: {:?}", waiting(&run.rt));
    let snapshot = run.chat.host.session_snapshot();
    assert!(snapshot.outgoing.is_empty(), "outgoing queue is not empty: {:?}", snapshot.outgoing);
    let waited_ids = user_message_ids(&history, &waited);
    let go_on_ids = user_message_ids(&history, "go on");
    assert_eq!(waited_ids.len(), 1, "waited message must be admitted once: {waited_ids:?}");
    assert_eq!(go_on_ids.len(), 1, "\"go on\" must be admitted once: {go_on_ids:?}");
    assert_eq!(go_on_ids[0].as_str(), queued_go_on_id.as_str(), "\"go on\" must keep its admitted message id");
    assert_ne!(waited_ids[0], go_on_ids[0], "queued and new messages must keep distinct ids");
    let timeline = snapshot.timeline(&session).expect("timeline for session");
    assert!(timeline.message(&waited_ids[0]).is_some(), "timeline missing waited id {:?}", waited_ids[0]);
    assert!(timeline.message(&go_on_ids[0]).is_some(), "timeline missing go-on id {:?}", go_on_ids[0]);
    assert_eq!((bench.told(&waited), bench.told("go on"), bench.told("sleep 45"), lines_of(&ended)), (1, 1, 1, 0));
    run.quits();
}

/// Step 10, without a sandbox: what waits goes out while the chat is made shorter, and has the tier it was sent in.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn what_waits_keeps_its_tier_when_the_chat_is_made_shorter_after_a_crash() {
    let bench = Bench::new("shorter");
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::FullUnsandboxed);
    // How full the chat is stands beside what makes it shorter, and is known after an answer.
    bench.machine.gateway.says_next_of("good morning", 40_000);
    run.types("hello", "conversation/send");
    let chat = Rc::clone(&run.chat);
    run.wait("how full it is", |rt| node(rt, CONTEXT_BUTTON).is_some() && chat.is_idle());
    let (began, ended, waits) = (bench.project().join("began"), bench.project().join("ended"), run.pair());
    let long = notes(&format!("touch '{}'; sleep 45;", began.display()), &ended);
    let told = tools_of(&[&waits.appends()]);
    let gone = cut_off(&mut run, &[long], Some(&told), &began);
    run.is_back(gone);
    run.wait("that it says so", |rt| node(rt, CUT_OFF).is_some() && node(rt, STOP).is_none());
    assert_eq!(waiting(&run.rt), [told.as_str()], "what waits is still there");
    bench.machine.gateway.says_next("## Objective\nwhat was said so far");
    press(&mut run.rt, CONTEXT_BUTTON);
    press(&mut run.rt, COMPACT);
    let chat = Rc::clone(&run.chat);
    run.wait("what waited", |rt| waits.0.iter().all(|file| file.exists()) && chat.is_idle() && waiting(rt).is_empty());
    assert_eq!(
        (lines_of(&waits.0[0]), lines_of(&waits.0[1]), lines_of(&ended)),
        (1, 1, 0),
        "each queued append must execute exactly once"
    );
    let session = run.chat.session().unwrap();
    let history = run.chat.engine().fetch_history_snapshot(&session).unwrap();
    assert!(history.inbox.is_empty(), "engine inbox is not empty: {:?}", history.inbox);
    assert!(waiting(&run.rt).is_empty(), "ui queue is not empty: {:?}", waiting(&run.rt));
    let snapshot = run.chat.host.session_snapshot();
    assert!(snapshot.outgoing.is_empty(), "outgoing queue is not empty: {:?}", snapshot.outgoing);
    let waited_ids = user_message_ids(&history, &told);
    assert_eq!(waited_ids.len(), 1, "queued message must be admitted once by id: {waited_ids:?}");
    let timeline = snapshot.timeline(&session).expect("timeline for session");
    assert!(timeline.message(&waited_ids[0]).is_some(), "timeline missing waited id {:?}", waited_ids[0]);
    assert_eq!((bench.told(&told), bench.told("sleep 45")), (1, 1));
    run.quits();
}

/// Step 11. A command writes after a while, and the engine dies before that: nobody knows how it ended.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_command_that_was_cut_off_has_an_unknown_end_and_is_not_done_again() {
    let bench = Bench::new("half-way");
    let mut run = Run::start(&bench);
    let (began, written) = (bench.project().join("began"), bench.project().join("written"));
    let slow = notes(&format!("touch '{}'; sleep 5;", began.display()), &written);
    let gone = cut_off(&mut run, &[slow], None, &began);
    run.is_back(gone);
    run.wait("that the turn was cut off", |rt| node(rt, CUT_OFF).is_some());
    unfold_steps(&mut run.rt);
    run.wait("that it says so", |rt| {
        let says = |label: Option<String>| label.is_some_and(|label| label.ends_with("Outcome unknown"));
        let mut steps = rt
            .elements()
            .into_iter()
            .filter(|info| info.key.as_deref().is_some_and(|key| key.starts_with("conversation/item-tool:")));
        steps.any(|info| says(info.label.or(info.accessible_name)))
    });
    run.types("go on", "conversation/send");
    let chat = Rc::clone(&run.chat);
    run.wait("the answer", |_| bench.told("go on") == 1 && chat.is_idle());
    std::thread::sleep(Duration::from_secs(6));
    assert!(lines_of(&written) <= 1, "it is written once at most");
    println!("the command wrote {} times", lines_of(&written));
    run.quits();
}
