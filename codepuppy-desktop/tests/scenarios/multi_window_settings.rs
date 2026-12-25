//! Scenario (G1, AC-06/AC-16): on a real production data root, two windows edit different
//! preferences against the same revision while background requesters patch their own
//! sections; every edit survives in one settings document, both windows and the send binding
//! see the result, and a cold restart reads it back. An invalid `ui` survives background
//! patches until an explicit repair keeps its bytes in the backups. Channels never share a
//! document or engine storage, and the one engine keeps its last-good configuration while the
//! user's own is broken.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/runtimes.rs"]
mod runtimes;
#[path = "../support/desktop.rs"]
mod support;

use std::fs;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{MessageId, PartId, SessionId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::models::ModelSource;
use codepuppy_contracts::session::{PromptAdmission, PromptDelivery};
use codepuppy_contracts::settings::{DesktopSettingsSection, UpdaterPersistentStateV1, UpdaterReadyRecord};
use codepuppy_desktop::{DesktopHost, Place, Surface, WindowShell};
use codepuppy_engine::{KeepCause, LastGoodState, ProjectionOutcome};
use codepuppy_session::timeline::{
    EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, MessageRole, PartPayload, ReasoningPart,
    TextPart,
};
use codepuppy_settings::runtimes::{RuntimeId, RuntimeState};
use codepuppy_settings::{Command as SettingsCommand, DocumentState};
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{Locale, Node, ThemeChoice};
use feature_models::DRAFT_KEY;
use runtimes::{DOCUMENTS_BYTES, PlayedRuntimes};
use support::*;

const PLATFORM_PIN: &str = "https://platform.pinned.test";

fn seeded_document() -> Vec<u8> {
    let document = serde_json::json!({
        "v": 1,
        "ui": {},
        "desktop": {},
        "updater": {},
        "endpoints": { "platform": PLATFORM_PIN },
    });
    serde_json::to_vec_pretty(&document).unwrap()
}

fn selected_choice(page: &Node, listbox: &str) -> Option<usize> {
    match page.find(listbox)? {
        Node::Listbox { choices, .. } => choices.iter().position(|choice| choice.selected),
        _ => None,
    }
}

fn read_json(path: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn two_windows_and_background_requesters_commit_into_one_document_that_survives_a_cold_restart() {
    let prod = TempRoot::new("prod", BuildChannel::Prod);
    let composition = prod.compose();
    let settings_path = composition.layout.path(LayoutKey::Settings).to_path_buf();
    write(&settings_path, &seeded_document());
    write_engine_models(&composition, &[(PLATFORM, "fable"), (BYOK, "deepseek-chat")]);
    let transport = ScriptedTransport::new(vec![PromptAdmission::Admitted], Vec::new());
    let prompts: Arc<dyn codepuppy_session::Ports> = transport.clone();

    let host = file_host(&composition, Some(prompts), config(Locale::ZhCn));
    let w1 = host.open_window(Surface::Settings);
    let w2 = host.open_window(Surface::Settings);
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    // The full page shows one section at a time: window 2 edits the font on its appearance tab.
    press(&mut rt2, "settings/tab-appearance");
    let base = host.presented(id1).unwrap().settings.unwrap();
    assert_eq!(host.presented(id2).unwrap().settings.unwrap().revision, base.revision);
    assert_eq!((base.value.general.followup, base.value.appearance.font_size), (PromptDelivery::Queue, 14));

    // Background requesters patch their own sections on another thread meanwhile.
    let queue = host.settings_service();
    let background = thread::spawn(move || {
        for round in 0..8u32 {
            let ready = UpdaterReadyRecord { version: format!("0.3.{round}") };
            queue.patch_updater(UpdaterPersistentStateV1 { ready: Some(ready) }).unwrap();
            let desktop = DesktopSettingsSection {
                pinch_zoom_enabled: Some(round % 2 == 0),
                ..DesktopSettingsSection::default()
            };
            queue.handle(SettingsCommand::PatchDesktop(desktop)).unwrap();
        }
    });
    // Window 1: follow-up Queue → Steer. Window 2, still showing the old revision: font 14 → 16.
    press(&mut rt1, "settings/followup-steer");
    type_font_size(&mut rt2, 16);
    settle_writes(&mut rt2);
    background.join().unwrap();
    host.reload_settings().unwrap();
    press_only(&mut rt2, "settings/tab-general");

    for (rt, id) in [(&mut rt1, id1), (&mut rt2, id2)] {
        assert!(host.is_stale(id) || host.presented(id).unwrap().font_size == 16);
        refresh(rt);
        let presented = host.presented(id).unwrap();
        assert_eq!((presented.followup, presented.font_size), (PromptDelivery::Steer, 16), "window {id:?}");
        assert_eq!(selected_choice(&presented.places[&Place::Page], "settings/followup"), Some(1));
        assert!(!host.is_stale(id));
    }
    // Window 1's send binding uses the committed follow-up delivery.
    host.set_surface(id1, Surface::Models);
    refresh(&mut rt1);
    press(&mut rt1, "models/picker");
    press(&mut rt1, "models/picker-option-byok");
    assert_eq!(host.window_models(id1).selected, Some(model_key(ModelSource::Byok, BYOK, "deepseek-chat")));
    press(&mut rt1, DRAFT_KEY);
    type_text(&mut rt1, "按跟进设置发送");
    press(&mut rt1, "models/send");
    let sent = transport.submitted();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].delivery, PromptDelivery::Steer);

    // One document holds every requester's section; the pinned endpoint is untouched.
    let document = read_json(&settings_path);
    assert_eq!(document["ui"]["general"]["followup"], "steer");
    assert_eq!(document["ui"]["appearance"]["fontSize"], 16);
    assert_eq!(document["updater"]["ready"]["version"], "0.3.7");
    assert_eq!(document["desktop"]["pinchZoomEnabled"], false);
    assert_eq!(document["endpoints"]["platform"], PLATFORM_PIN);
    drop((rt1, rt2, host));

    // Cold restart on the same root.
    let restarted = prod.compose();
    let host = file_host(&restarted, None, config(Locale::ZhCn));
    let snapshot = host.settings_snapshot();
    assert_eq!(snapshot.state, DocumentState::Valid);
    let ui = snapshot.ui.unwrap().value;
    assert_eq!((ui.general.followup, ui.appearance.font_size), (PromptDelivery::Steer, 16));
    let window = host.open_window(Surface::Settings);
    let id = window.window();
    let _rt = runtime(window, false);
    assert_eq!(host.presented(id).unwrap().font_size, 16);
    let document = read_json(&settings_path);
    assert_eq!(document["updater"]["ready"]["version"], "0.3.7");
    assert_eq!(document["endpoints"]["platform"], PLATFORM_PIN);
    assert!(!prod.path.join("default.dat").exists(), "no legacy preference store is written");
    assert!(!prod.path.join("state/ui").exists(), "no second preference store is written");
    assert!(!restarted.layout.path(LayoutKey::Ui).exists());

    // Another channel on the same machine sees none of it.
    let beta = TempRoot::new("beta", BuildChannel::Beta);
    let beta_composition = beta.compose();
    let beta_host = file_host(&beta_composition, None, config(Locale::ZhCn));
    let beta_snapshot = beta_host.settings_snapshot();
    assert_eq!(beta_snapshot.state, DocumentState::Missing);
    let beta_ui = beta_snapshot.ui.unwrap().value;
    assert_eq!((beta_ui.general.followup, beta_ui.appearance.font_size), (PromptDelivery::Queue, 14));
    assert!(!beta_composition.layout.path(LayoutKey::Settings).exists());
    let (a, b) = (&restarted.engine_storage.database, &beta_composition.engine_storage.database);
    assert_ne!(a, b);
    assert!(a.starts_with(&prod.path) && b.starts_with(&beta.path));
}

#[test]
fn an_invalid_ui_survives_background_patches_until_an_explicit_repair_keeps_its_bytes() {
    let root = TempRoot::new("repair", BuildChannel::Prod);
    let composition = root.compose();
    let settings_path = composition.layout.path(LayoutKey::Settings).to_path_buf();
    let invalid_ui = r#"{ "appearance": { "fontSize": 99 } }"#;
    let text = format!(
        r#"{{"v":1,"ui":{invalid_ui},"desktop":{{}},"updater":{{}},"endpoints":{{"web":"https://pinned.test"}}}}"#
    );
    write(&settings_path, text.as_bytes());

    let host = file_host(&composition, None, config(Locale::ZhCn));
    assert_eq!(host.settings_snapshot().state, DocumentState::UiInvalid);
    let window = host.open_window(Surface::Settings);
    let id = window.window();
    let mut rt = runtime(window, false);
    let page = host.presented(id).unwrap().places.remove(&Place::Page).unwrap();
    assert!(matches!(page.find("settings/health"), Some(Node::Alert { .. })));
    assert!(page.find("settings/followup").is_none(), "no editable values without a valid ui");
    assert!(!element(&rt, "settings/repair").unwrap().disabled);

    // A background requester keeps the invalid ui byte-exact.
    let ready = UpdaterReadyRecord { version: String::from("0.3.3") };
    host.settings_service().patch_updater(UpdaterPersistentStateV1 { ready: Some(ready) }).unwrap();
    let patched = fs::read(&settings_path).unwrap();
    let patched_text = String::from_utf8(patched.clone()).unwrap();
    assert!(patched_text.contains(invalid_ui), "the invalid ui is kept verbatim: {patched_text}");
    assert_eq!(read_json(&settings_path)["updater"]["ready"]["version"], "0.3.3");
    assert_eq!(host.reload_settings().unwrap().state, DocumentState::UiInvalid);
    refresh(&mut rt);

    // The explicit repair backs the exact bytes up, then rebuilds a valid document.
    press(&mut rt, "settings/repair");
    let backups = composition.layout.path(LayoutKey::Backups);
    let kept: Vec<_> = fs::read_dir(backups).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].file_name().unwrap().to_string_lossy().ends_with(".corrupt-1.bak"));
    assert_eq!(fs::read(&kept[0]).unwrap(), patched);
    let repaired = host.settings_snapshot();
    assert_eq!(repaired.state, DocumentState::Valid);
    assert_eq!(repaired.ui.unwrap().value.appearance.font_size, 14);
    let document = read_json(&settings_path);
    assert_eq!(document["updater"]["ready"]["version"], "0.3.3");
    assert_eq!(document["endpoints"]["web"], "https://pinned.test");
    assert!(element(&rt, "settings/repair").unwrap().disabled);
    assert!(element(&rt, "settings/followup").is_some());
}

#[test]
fn the_engine_keeps_its_last_good_config_and_a_projection_never_rewrites_the_user_config() {
    let root = TempRoot::new("last-good", BuildChannel::Prod);
    let composition = root.compose();
    let config_path = composition.layout.path(LayoutKey::Config).to_path_buf();
    let last_good = composition.engine_config.last_good_path().to_path_buf();
    let kept = |state| {
        let outcome = composition.project_engine_config().outcome;
        assert!(
            matches!(&outcome, ProjectionOutcome::KeptLastGood { cause: KeepCause::UserError(_), last_good } if *last_good == state),
            "{outcome:?}"
        );
    };

    // Invalid from the start: there is no projection.
    write(&config_path, b"{ \"model\": ");
    kept(LastGoodState::Absent);
    assert!(!last_good.exists());

    // Every valid document replaces the one before, and an invalid one leaves it as it was.
    for model in ["a/first", "b/second"] {
        write(&config_path, format!("{{ \"model\": \"{model}\" }}").as_bytes());
        assert_eq!(composition.project_engine_config().outcome, ProjectionOutcome::Written);
        let projected = fs::read(&last_good).unwrap();
        assert!(String::from_utf8_lossy(&projected).contains(model));
        for broken in [&b"["[..], b"{ broken"] {
            write(&config_path, broken);
            kept(LastGoodState::Present);
            assert_eq!(fs::read(&last_good).unwrap(), projected);
            assert_eq!(fs::read(&config_path).unwrap(), broken, "a projection never rewrites the user's file");
        }
    }
    // Conversations and automation runs share the engine and its document (U-28).
    let documents = fs::read_dir(last_good.parent().unwrap()).unwrap().map(|entry| entry.unwrap().file_name());
    assert_eq!(documents.collect::<Vec<_>>(), [last_good.file_name().unwrap()]);
}

/// The reasoning preference decides what every conversation shows. It is read from the committed
/// document: an edit still on its way to the disk changes nothing, one that landed changes every open
/// window, and a restart keeps it.
#[test]
fn the_committed_reasoning_preference_shows_and_hides_summaries_in_every_conversation() {
    const SUMMARY: &str = "先读文字稿，再按议题归纳";
    const ANSWER: &str = "会议有三个议题";
    const TOGGLE: &str = "settings/show-reasoning-summaries";

    let part = |id: &str, payload| HistoryPart { id: PartId::new(id).unwrap(), payload };
    let history = || HistorySnapshot {
        generation: GENERATION,
        seq: EventSeq::new(1),
        messages: vec![HistoryMessage {
            id: MessageId::new("msg_answer").unwrap(),
            role: MessageRole::Assistant,
            turn_id: None,
            parts: vec![
                part("prt_reasoning", PartPayload::Reasoning(ReasoningPart { summary: SUMMARY.to_owned() })),
                part("prt_text", PartPayload::Text(TextPart { text: ANSWER.to_owned() })),
            ],
        }],
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    };
    let session = SessionId::new("ses_reasoning").unwrap();
    let chat = |host: &DesktopHost| {
        let shell = host.open_window(Surface::Conversation);
        // No engine is attached to read the history from; it is handed over instead.
        host.open_chat_session(shell.window(), Some(session.clone())).ok();
        host.session_history(session.clone(), history()).unwrap();
        runtime(shell, false)
    };
    // Draws a frame as it is, without waiting for what is still being written.
    let shows = |rt: &mut Runtime<WindowShell>| {
        rt.invalidate();
        rt.frame(0.0);
        let drawn = |text: &str| rt.elements().into_iter().any(|info| info.text.as_deref() == Some(text));
        assert!(drawn(ANSWER), "the answer is shown whatever the preference is");
        drawn(SUMMARY)
    };

    let stored = MemorySettings::default();
    let gate = Arc::new(CommitGate::default());
    let settings = GatedSettings { inner: stored.clone(), gate: Arc::clone(&gate) };
    let registration = SwitchableRegistration::ready(&[(PLATFORM, "fable")]);
    let root = TempRoot::new("reasoning", BuildChannel::Dev);
    let environment = environment_with_settings(Box::new(settings), Box::new(registration.clone()), None);
    let host = host_in(&root, config(Locale::ZhCn), environment);
    let (mut first, mut second) = (chat(&host), chat(&host));
    let mut editor = runtime(host.open_window(Surface::Settings), false);
    assert!(!shows(&mut first), "summaries are hidden until the user asks for them");

    CommitGate::watchdog(&gate, std::time::Duration::from_secs(5));
    press_only(&mut editor, TOGGLE);
    gate.wait_entered();
    assert!(!shows(&mut first), "an edit that has not landed is not in force");
    assert!(!gate.rescued(), "a frame waited for the commit");
    gate.open();
    settle_writes(&mut editor);
    assert!(shows(&mut first) && shows(&mut second), "every open conversation follows the commit");
    drop((first, second, editor, host));

    let environment = environment_with_settings(Box::new(stored), Box::new(registration), None);
    let host = host_in(&root, config(Locale::ZhCn), environment);
    let mut reopened = chat(&host);
    let mut editor = runtime(host.open_window(Surface::Settings), false);
    assert!(shows(&mut reopened), "the preference survives a restart");
    press(&mut editor, TOGGLE);
    assert!(!shows(&mut reopened), "turned off, the summaries are hidden again");
}

/// A settings commit stuck in storage (a slow fsync) never holds up a frame, typing in another
/// window, or a read of the published settings; the commit lands once storage returns.
#[test]
fn a_stalled_settings_commit_never_blocks_a_frame() {
    use codepuppy_ui::host::{Key, KeyEvent, Mods};

    let gate = Arc::new(CommitGate::default());
    let settings = GatedSettings { inner: MemorySettings::default(), gate: Arc::clone(&gate) };
    let registration = SwitchableRegistration::ready(&[(PLATFORM, "fable")]);
    let root = TempRoot::new("stalled", BuildChannel::Dev);
    let host = host_in(
        &root,
        config(Locale::ZhCn),
        environment_with_settings(Box::new(settings), Box::new(registration), None),
    );
    let editor = host.open_window(Surface::Settings);
    let typist = host.open_window(Surface::Models);
    let typist_id = typist.window();
    let mut rt1 = runtime(editor, false);
    let mut rt2 = runtime(typist, false);
    let before = host.settings_snapshot().ui.unwrap().value.appearance.font_size;
    assert_ne!(before, 16);
    press(&mut rt1, "settings/tab-appearance");

    CommitGate::watchdog(&gate, std::time::Duration::from_secs(5));
    type_font_size(&mut rt1, 16);
    gate.wait_entered();
    // The commit is parked inside storage. Frames, input and reads all go on.
    assert!(!gate.rescued(), "the press waited for the commit");
    assert_eq!(host.pending_settings_writes(), 1);
    rt1.invalidate();
    rt1.frame(0.0);
    press_only(&mut rt2, DRAFT_KEY);
    rt2.key(KeyEvent { key: Key::Text(String::from("仍可输入")), mods: Mods::NONE });
    rt2.frame(0.0);
    assert_eq!(host.draft(typist_id), "仍可输入");
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, before);
    assert!(!host.poll_settings(), "nothing has landed yet");
    assert!(!gate.rescued(), "a frame or a read waited for the commit");

    gate.open();
    settle_writes(&mut rt1);
    assert_eq!(host.pending_settings_writes(), 0);
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 16);
    refresh(&mut rt2);
    assert_eq!(host.presented(typist_id).unwrap().font_size, 16, "the other window shows the commit");
}

/// Several edits queued from one window before it saw the first land each build on the one
/// before, instead of colliding with the window's own earlier commit.
#[test]
fn edits_queued_before_the_first_lands_all_commit() {
    let gate = Arc::new(CommitGate::default());
    let settings = GatedSettings { inner: MemorySettings::default(), gate: Arc::clone(&gate) };
    let registration = SwitchableRegistration::ready(&[(PLATFORM, "fable")]);
    let root = TempRoot::new("queued", BuildChannel::Dev);
    let host = host_in(
        &root,
        config(Locale::ZhCn),
        environment_with_settings(Box::new(settings), Box::new(registration), None),
    );
    let editor = host.open_window(Surface::Settings);
    let id = editor.window();
    let mut rt = runtime(editor, false);
    press(&mut rt, "settings/tab-appearance");
    CommitGate::watchdog(&gate, std::time::Duration::from_secs(5));
    press_only(&mut rt, "settings/font-size-increase");
    gate.wait_entered();
    press_only(&mut rt, "settings/font-size-increase");
    press_only(&mut rt, "settings/tab-general");
    press_only(&mut rt, "settings/followup-steer");
    assert!(!gate.rescued(), "a press waited for the commit");
    assert_eq!(host.pending_settings_writes(), 3);
    gate.open();
    settle_writes(&mut rt);
    let ui = host.settings_snapshot().ui.unwrap().value;
    assert_eq!(ui.appearance.font_size, 16, "the second step went on from the first");
    assert_eq!(ui.general.followup, PromptDelivery::Steer);
    let page = host.page(id).unwrap();
    assert!(page.find("settings/error").is_none(), "no queued edit was refused");
}

/// A refusal belongs to the edit it refused: an older edit of the same window that commits after
/// it does not take the refusal off the page.
#[test]
fn an_older_commit_landing_later_keeps_the_newer_refusal_on_the_page() {
    use feature_settings::FeatureAction as SettingsAction;

    let gate = Arc::new(CommitGate::default());
    let settings = GatedSettings { inner: MemorySettings::default(), gate: Arc::clone(&gate) };
    let registration = SwitchableRegistration::ready(&[(PLATFORM, "fable")]);
    let root = TempRoot::new("refusal-order", BuildChannel::Dev);
    let host = host_in(
        &root,
        config(Locale::ZhCn),
        environment_with_settings(Box::new(settings), Box::new(registration), None),
    );
    let id = host.open_window(Surface::Settings).window();
    let refusal = |host: &codepuppy_desktop::DesktopHost| host.page(id).unwrap().find("settings/error").is_some();
    CommitGate::watchdog(&gate, std::time::Duration::from_secs(10));

    // One commit is stuck in storage and the writer's queue behind it is full: the next edit of the
    // same window is refused at once and the page says so.
    host.settings_action(id, SettingsAction::SetFontSize(17)).unwrap();
    gate.wait_entered();
    let mut queued = 0;
    while !refusal(&host) {
        host.settings_action(id, SettingsAction::SetFontSize(18)).unwrap();
        queued += 1;
        assert!(queued <= 1000, "the queue is bounded");
    }
    assert!(!gate.rescued(), "a refused edit never waits");

    // The older edits land. They are what the page shows now, and the refused one stays refused.
    gate.open();
    host.flush_settings();
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 18, "the accepted edits committed");
    assert!(refusal(&host), "an older commit does not answer for the refused edit");

    // The next accepted edit does.
    host.settings_action(id, SettingsAction::SetFontSize(15)).unwrap();
    host.flush_settings();
    assert!(!refusal(&host));
}

/// The window a user gets is no taller than its size. What the appearance page offers is inside it
/// at the usual font sizes, and at the largest one, where the page is taller than the window, the
/// page scrolls to it: nobody is left with a size they cannot change back.
#[test]
fn every_appearance_control_is_within_reach_in_the_window_a_user_gets() {
    const LAST: &str = "settings/theme-option#2";
    for size in [codepuppy_desktop::WINDOW_SIZE, (1280.0, 720.0)] {
        let root = TempRoot::new("reach", BuildChannel::Dev);
        let settings = Box::new(MemorySettings::default());
        let registration = Box::new(SwitchableRegistration::ready(&[(PLATFORM, "fable")]));
        let host = host_in(&root, config(Locale::ZhCn), environment_with_settings(settings, registration, None));
        let shell = host.open_window(Surface::Settings);
        let window = shell.window();
        let mut rt = shell.headless(size, Env::new(false, 2.0));
        rt.frame(0.0);
        press(&mut rt, "settings/tab-appearance");
        for font_size in [8, 14, 17] {
            type_font_size(&mut rt, font_size);
            settle_writes(&mut rt);
            assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, font_size);
            assert_eq!(out_of_view(&rt, &APPEARANCE_CONTROLS), Vec::<&str>::new(), "{font_size} in {size:?}");
        }

        type_font_size(&mut rt, 72);
        settle_writes(&mut rt);
        assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 72);
        assert!(out_of_view(&rt, &APPEARANCE_CONTROLS).contains(&LAST));
        for control in APPEARANCE_CONTROLS {
            scroll_to(&mut rt, control);
        }
        press(&mut rt, LAST);
        assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.color_scheme, ThemeChoice::Dark);
        assert_eq!(host.presented(window).unwrap().theme.choice, ThemeChoice::Dark);
        scroll_to(&mut rt, "settings/font-size-decrease");
        press(&mut rt, "settings/font-size-decrease");
        assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 71);
    }
}

/// What the page 运行环境 shows of the parts the application fetches: every window has the same, a look and a fetch
/// hold nobody up, and quitting gives up what is on its way.
#[test]
fn the_large_parts_are_looked_at_and_fetched_while_the_windows_go_on() {
    let root = TempRoot::new("large-parts", BuildChannel::Dev);
    let played = PlayedRuntimes::new();
    let mut outside = environment(None);
    outside.runtimes = Some(Arc::new(played.clone()));
    let host = host_in(&root, config(Locale::ZhCn), outside);
    let _window = host.open_window(Surface::Settings);
    let states = || host.runtimes().into_iter().map(|status| status.state).collect::<Vec<_>>();
    // A frame hears of what changed since the last one, and of nothing else.
    let waits_for = |wanted: [RuntimeState; 2]| {
        let until = Instant::now() + Duration::from_secs(10);
        while !(host.poll_background() && states() == wanted) {
            assert!(Instant::now() < until, "{:?} is not {wanted:?}", states());
            thread::sleep(Duration::from_millis(2));
        }
        while host.poll_background() {
            assert!(Instant::now() < until, "every frame draws again, and nothing changed");
        }
    };
    assert_eq!(states(), [], "nobody looked");
    assert!(!host.fetch_runtime(RuntimeId::Documents));
    host.look_at_runtimes().unwrap();
    waits_for([RuntimeState::Missing, RuntimeState::Missing]);

    played.hold();
    assert!(host.fetch_runtime(RuntimeId::Documents));
    waits_for([RuntimeState::Fetching(DOCUMENTS_BYTES / 2), RuntimeState::Missing]);
    assert!(host.stop_runtime(RuntimeId::Documents));
    waits_for([RuntimeState::Missing, RuntimeState::Missing]);
    played.go_on();
    assert!(host.fetch_runtime(RuntimeId::Speech));
    waits_for([RuntimeState::Missing, RuntimeState::Ready]);

    played.hold();
    assert!(host.fetch_runtime(RuntimeId::Documents));
    waits_for([RuntimeState::Fetching(DOCUMENTS_BYTES / 2), RuntimeState::Ready]);
    let report = host.shutdown(Duration::from_secs(5));
    assert_eq!((report.unconfirmed_work, report.work_not_begun), (0, 0));
    waits_for([RuntimeState::Missing, RuntimeState::Ready]);
}
