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

use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::models::ModelSource;
use codepuppy_contracts::session::{PromptAdmission, PromptDelivery};
use codepuppy_desktop::{Place, Surface, WindowShell};
use codepuppy_engine::{KeepCause, LastGoodState, ProjectionOutcome};
use codepuppy_settings::DocumentState;
use codepuppy_settings::runtimes::{FetchEnd, OnDisk, RuntimeFailure, RuntimeId, RuntimeState};
use codepuppy_ui::components::Component;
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
        "desktop": { "pinchZoomEnabled": false },
        "updater": { "ready": { "version": "0.3.7" } },
        "endpoints": { "platform": PLATFORM_PIN },
    });
    serde_json::to_vec_pretty(&document).unwrap()
}

fn selected_choice(page: &Node, listbox: &str) -> Option<usize> {
    match page.find(listbox)? {
        Node::Component(Component::Segmented(segments)) => segments.chosen,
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

    // The other channel is open beside it, and its user set the same two things to something else.
    let beta = TempRoot::new("beta", BuildChannel::Beta);
    let beta_composition = beta.compose();
    let beta_path = beta_composition.layout.path(LayoutKey::Settings).to_path_buf();
    let beta_document = serde_json::json!({
        "v": 1,
        "ui": { "general": { "followup": "queue" }, "appearance": { "fontSize": 18 } },
        "updater": { "ready": { "version": "0.4.0-beta.1" } },
    });
    let beta_bytes = serde_json::to_vec(&beta_document).unwrap();
    write(&beta_path, &beta_bytes);
    let beta_host = file_host(&beta_composition, None, config(Locale::ZhCn));
    let beta_window = beta_host.open_window(Surface::Settings);
    let beta_id = beta_window.window();
    let mut beta_rt = runtime(beta_window, false);
    let shows_in_beta = |rt: &mut Runtime<WindowShell>| {
        refresh(rt);
        let shown = beta_host.presented(beta_id).unwrap();
        (shown.followup, shown.font_size)
    };
    assert_eq!(shows_in_beta(&mut beta_rt), (PromptDelivery::Queue, 18));

    let host = file_host(&composition, Some(prompts), config(Locale::ZhCn));
    let w1 = host.open_window(Surface::Settings);
    let w2 = host.open_window(Surface::Settings);
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);
    // The full page shows one section at a time: window 2 edits the font on its appearance tab.
    let base = host.presented(id1).unwrap().settings.unwrap();
    assert_eq!(host.presented(id2).unwrap().settings.unwrap().revision, base.revision);
    assert_eq!((base.value.general.followup, base.value.appearance.font_size), (PromptDelivery::Queue, 14));

    // A concurrent reader reloads on another thread while both windows commit.
    let queue = host.settings_service();
    let background = thread::spawn(move || {
        for _ in 0..8u32 {
            queue.reload().unwrap();
        }
    });
    // Window 1: follow-up Queue → Steer. Window 2, still showing the old revision: font 14 → 16.
    press(&mut rt1, "settings/followup#1");
    type_font_size(&mut rt2, 16);
    settle_writes(&mut rt2);
    background.join().unwrap();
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

    // The other channel has what its user set, byte for byte, in the window that was open all the while and in a new
    // start. What is changed there now does not come here either.
    let prod_bytes = fs::read(&settings_path).unwrap();
    beta_host.settings_service().reload().unwrap();
    assert_eq!(shows_in_beta(&mut beta_rt), (PromptDelivery::Queue, 18));
    assert_eq!(fs::read(&beta_path).unwrap(), beta_bytes);
    type_font_size(&mut beta_rt, 12);
    settle_writes(&mut beta_rt);
    assert_eq!(shows_in_beta(&mut beta_rt), (PromptDelivery::Queue, 12));
    drop((beta_rt, beta_host));
    let beta_host = file_host(&beta.compose(), None, config(Locale::ZhCn));
    let beta_ui = beta_host.settings_snapshot().ui.unwrap().value;
    assert_eq!((beta_ui.general.followup, beta_ui.appearance.font_size), (PromptDelivery::Queue, 12));
    assert_eq!(read_json(&beta_path)["updater"], beta_document["updater"]);
    host.settings_service().reload().unwrap();
    let ui = host.settings_snapshot().ui.unwrap().value;
    assert_eq!((ui.general.followup, ui.appearance.font_size), (PromptDelivery::Steer, 16));
    assert_eq!(fs::read(&settings_path).unwrap(), prod_bytes);

    // One nobody set anything in starts with the defaults, and gets no document from the others.
    let dev = TempRoot::new("dev", BuildChannel::Dev);
    let dev_composition = dev.compose();
    let dev_host = file_host(&dev_composition, None, config(Locale::ZhCn));
    let dev_snapshot = dev_host.settings_snapshot();
    assert_eq!(dev_snapshot.state, DocumentState::Missing);
    let dev_ui = dev_snapshot.ui.unwrap().value;
    assert_eq!((dev_ui.general.followup, dev_ui.appearance.font_size), (PromptDelivery::Queue, 14));
    assert!(!dev_composition.layout.path(LayoutKey::Settings).exists());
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
        r#"{{"v":1,"ui":{invalid_ui},"desktop":{{}},"updater":{{"ready":{{"version":"0.3.3"}}}},"endpoints":{{"web":"https://pinned.test"}}}}"#
    );
    write(&settings_path, text.as_bytes());

    let host = file_host(&composition, None, config(Locale::ZhCn));
    assert_eq!(host.settings_snapshot().state, DocumentState::UiInvalid);
    let window = host.open_window(Surface::Settings);
    let id = window.window();
    let mut rt = runtime(window, false);
    let page = host.presented(id).unwrap().places.remove(&Place::Page).unwrap();
    assert!(matches!(page.find("settings/health"), Some(Node::Component(Component::Banner(_)))));
    assert_eq!(selected_choice(&page, "settings/followup"), Some(0), "the defaults stand in for what is not valid");
    assert!(!element(&rt, "settings/repair").unwrap().disabled);

    // Reloading or switching tabs keeps the invalid ui byte-exact and keeps repair reachable until explicit repair.
    codepuppy_settings::SettingsService::reload(&host.settings_service()).unwrap();
    let before_repair = fs::read(&settings_path).unwrap();
    assert_eq!(before_repair, text.as_bytes());
    press(&mut rt, "settings/tab-appearance");
    assert!(!element(&rt, "settings/repair").unwrap().disabled);
    press(&mut rt, "settings/tab-general");
    refresh(&mut rt);
    assert_eq!(host.settings_snapshot().state, DocumentState::UiInvalid);

    // The explicit repair backs the exact bytes up, then rebuilds a valid document.
    press(&mut rt, "settings/repair");
    let backups = composition.layout.path(LayoutKey::Backups);
    let kept: Vec<_> = fs::read_dir(backups).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].file_name().unwrap().to_string_lossy().ends_with(".corrupt-1.bak"));
    assert_eq!(fs::read(&kept[0]).unwrap(), before_repair);
    let repaired = host.settings_snapshot();
    assert_eq!(repaired.state, DocumentState::Valid);
    assert_eq!(repaired.ui.unwrap().value.appearance.font_size, 14);
    let document = read_json(&settings_path);
    assert_eq!(document["updater"]["ready"]["version"], "0.3.3");
    assert_eq!(document["endpoints"]["web"], "https://pinned.test");
    assert!(element(&rt, "settings/repair").is_none(), "there is nothing to repair");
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

/// What another program wrote is shown as soon as anybody reads the settings, also when the application only does so
/// to keep something of its own in them.
#[test]
fn every_window_says_what_the_settings_are_after_one_of_them_read_them_again() {
    let root = TempRoot::new("read-again", BuildChannel::Prod);
    let composition = root.compose();
    let path = composition.layout.path(LayoutKey::Settings).to_path_buf();
    // Nobody can read it.
    fs::create_dir_all(&path).unwrap();
    let host = file_host(&composition, None, config(Locale::ZhCn));
    let mut drawn: Vec<_> = (0..2).map(|_| runtime(host.open_window(Surface::Settings), false)).collect();
    drawn.iter_mut().for_each(refresh);
    let says =
        |rt: &Runtime<WindowShell>| ["settings/reload", "settings/repair"].map(|key| a11y_node(rt, key).is_some());
    assert_eq!([says(&drawn[0]), says(&drawn[1])], [[true, false]; 2]);

    fs::remove_dir(&path).unwrap();
    write(&path, b"{");
    press_only(&mut drawn[0], "settings/reload");
    host.flush_background();
    for rt in &mut drawn {
        rt.frame(1.0 / 60.0);
        assert_eq!(says(rt), [false, true]);
    }
}

#[test]
fn what_is_found_in_the_settings_is_shown_in_every_window() {
    let root = TempRoot::new("found", BuildChannel::Prod);
    let composition = root.compose();
    let path = composition.layout.path(LayoutKey::Settings).to_path_buf();
    write(&path, &seeded_document());
    let host = file_host(&composition, None, config(Locale::ZhCn));
    let mut drawn: Vec<_> = (0..2).map(|_| runtime(host.open_window(Surface::Settings), false)).collect();
    drawn.iter_mut().for_each(refresh);
    let mut document = read_json(&path);
    document["ui"] = serde_json::json!({ "appearance": { "fontSize": 17 } });
    write(&path, &serde_json::to_vec(&document).unwrap());
    host.settings_service().reload().unwrap();
    for rt in &mut drawn {
        rt.frame(1.0 / 60.0);
        assert_eq!(a11y_node(rt, "settings/font-size").and_then(|node| node.numeric_value()), Some(17.0));
    }
}

/// Several edits queued from one window before it saw the first land each build on the one
/// before, instead of colliding with the window's own earlier commit. A setting that is changed again while
/// its change still waits is written once, as it was left.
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
    CommitGate::watchdog(&gate, std::time::Duration::from_secs(5));
    press_only(&mut rt, "settings/font-size:more");
    gate.wait_entered();
    press_only(&mut rt, "settings/font-size:more");
    press_only(&mut rt, "settings/followup#1");
    press_only(&mut rt, "settings/font-size:more");
    assert!(!gate.rescued(), "a press waited for the commit");
    assert_eq!(host.pending_settings_writes(), 4);
    gate.open();
    settle_writes(&mut rt);
    assert_eq!(gate.entered(), 3, "what waited for the size is written at once");
    let ui = host.settings_snapshot().ui.unwrap().value;
    assert_eq!(ui.appearance.font_size, 17, "each step went on from the one before");
    assert_eq!(ui.general.followup, PromptDelivery::Steer);
    let page = host.page(id).unwrap();
    assert_eq!(refused_rows(&page), Vec::<&str>::new(), "no queued edit was refused");
}

/// The rows of the first page of the settings that say why their last change was not saved.
fn refused_rows(page: &Node) -> Vec<&'static str> {
    let rows = ["settings/followup:row", "settings/release-notes:row", "settings/font-size:row"];
    let is_refused = |key: &&str| match page.find(key) {
        Some(Node::Component(Component::SettingRow(row))) => row.error.is_some(),
        other => panic!("{key}: {other:?}"),
    };
    rows.into_iter().filter(is_refused).collect()
}

/// A refusal belongs to the edit it refused: an older edit of the same window that commits after
/// it does not take the refusal off its row.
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
    let refusal =
        |host: &codepuppy_desktop::DesktopHost| refused_rows(&host.page(id).unwrap()) == ["settings/font-size:row"];
    CommitGate::watchdog(&gate, std::time::Duration::from_secs(10));

    // One commit is stuck in storage and the writer's queue behind it is full: the next edit of the
    // same window is refused at once and its row says so.
    host.settings_action(id, SettingsAction::SetFontSize(17)).unwrap();
    gate.wait_entered();
    let mut queued = 0;
    while !refusal(&host) {
        host.settings_action(id, SettingsAction::SetFontSize(18)).unwrap();
        queued += 1;
        assert!(queued <= 1000, "the queue is bounded");
    }
    assert!(!gate.rescued(), "a refused edit never waits");

    // The older edits land. The refused one stays refused.
    gate.open();
    host.flush_settings();
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 18, "the accepted edits committed");
    assert!(refusal(&host), "an older commit does not answer for the refused edit");

    // The next accepted edit does.
    host.settings_action(id, SettingsAction::SetFontSize(15)).unwrap();
    host.flush_settings();
    assert!(!refusal(&host));
}

/// The window a user gets is no taller than its size. What the first page of the settings offers is inside it
/// at the usual font sizes, and at the largest one, where the page is taller than the window, the
/// page scrolls to it: nobody is left with a size they cannot change back.
#[test]
fn every_control_of_the_settings_is_within_reach_in_the_window_a_user_gets() {
    const LAST: &str = "settings/open-files-with";
    const DARK: &str = "settings/theme#1";
    for size in [codepuppy_desktop::WINDOW_SIZE, (1280.0, 720.0)] {
        let root = TempRoot::new("reach", BuildChannel::Dev);
        let settings = Box::new(MemorySettings::default());
        let registration = Box::new(SwitchableRegistration::ready(&[(PLATFORM, "fable")]));
        let host = host_in(&root, config(Locale::ZhCn), environment_with_settings(settings, registration, None));
        let shell = host.open_window(Surface::Settings);
        let window = shell.window();
        let mut rt = shell.headless(size, Env::new(false, 2.0));
        rt.frame(0.0);
        for font_size in [8, 14, 17] {
            type_font_size(&mut rt, font_size);
            settle_writes(&mut rt);
            assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, font_size);
            assert_eq!(out_of_view(&rt, &GENERAL_CONTROLS), Vec::<&str>::new(), "{font_size} in {size:?}");
        }

        type_font_size(&mut rt, 72);
        settle_writes(&mut rt);
        assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 72);
        assert!(out_of_view(&rt, &GENERAL_CONTROLS).contains(&LAST));
        for control in GENERAL_CONTROLS {
            scroll_to(&mut rt, control);
        }
        scroll_to(&mut rt, "settings/tab-appearance");
        press(&mut rt, "settings/tab-appearance");
        scroll_to(&mut rt, DARK);
        press(&mut rt, DARK);
        assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.color_scheme, ThemeChoice::Dark);
        assert_eq!(host.presented(window).unwrap().theme.choice, ThemeChoice::Dark);
        press(&mut rt, "settings/tab-general");
        scroll_to(&mut rt, "settings/font-size:less");
        press(&mut rt, "settings/font-size:less");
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
    let shell = host.open_window(Surface::Settings);
    let window = shell.window();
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
    assert!(!host.fetch_runtime(window, RuntimeId::Documents));
    host.look_at_runtimes().unwrap();
    waits_for([RuntimeState::Missing, RuntimeState::Missing]);

    played.hold();
    assert!(host.fetch_runtime(window, RuntimeId::Documents));
    waits_for([RuntimeState::Fetching(DOCUMENTS_BYTES / 2), RuntimeState::Missing]);
    assert!(host.stop_runtime(RuntimeId::Documents));
    waits_for([RuntimeState::Missing, RuntimeState::Missing]);
    played.go_on();
    assert!(host.fetch_runtime(window, RuntimeId::Speech));
    waits_for([RuntimeState::Missing, RuntimeState::Ready]);

    played.hold();
    assert!(host.fetch_runtime(window, RuntimeId::Documents));
    waits_for([RuntimeState::Fetching(DOCUMENTS_BYTES / 2), RuntimeState::Ready]);
    let report = host.shutdown(Duration::from_secs(5));
    assert_eq!((report.unconfirmed_work, report.work_not_begun), (0, 0));
    waits_for([RuntimeState::Missing, RuntimeState::Ready]);
}

/// The page 运行环境 as a user has it: what can be installed is, from the row. Every window shows how far it got and can
/// give it up, and the one it was asked for in says how it ended.
#[test]
fn a_part_of_this_computer_is_installed_from_its_row() {
    const INSTALL: &str = "settings/documents-install";
    const STOP: &str = "settings/documents-stop";
    let root = TempRoot::new("parts-page", BuildChannel::Dev);
    let played = PlayedRuntimes::new();
    let mut outside = environment(None);
    outside.runtimes = Some(Arc::new(played.clone()));
    let host = host_in(&root, config(Locale::ZhCn), outside);
    let mut windows = [(); 2].map(|()| {
        let mut rt = runtime(host.open_window(Surface::Settings), false);
        press(&mut rt, "settings/tab-runtimes");
        rt
    });
    let shows = |rt: &Runtime<WindowShell>, words: &str| {
        rt.elements().iter().any(|part| part.text.as_deref() == Some(words) || part.label.as_deref() == Some(words))
    };
    let until =
        |windows: &mut [Runtime<WindowShell>; 2], what: &str, done: &dyn Fn([&Runtime<WindowShell>; 2]) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                windows.iter_mut().for_each(refresh);
                if done([&windows[0], &windows[1]]) {
                    break;
                }
                assert!(Instant::now() < deadline, "{what} did not happen");
                thread::sleep(Duration::from_millis(2));
            }
        };
    until(&mut windows, "the look", &|both| both.iter().all(|rt| element(rt, INSTALL).is_some()));
    assert!(windows.iter().all(|rt| shows(rt, "命令行入口只在 macOS 上提供")));

    played.hold();
    press_only(&mut windows[0], INSTALL);
    until(&mut windows, "half of it", &|both| both.iter().all(|rt| shows(rt, "143 MB / 286 MB")));
    assert!(windows.iter().all(|rt| element(rt, STOP).is_some()));
    assert!(element(&windows[1], INSTALL).is_none(), "nobody pressed it there");
    press_only(&mut windows[1], STOP);
    until(&mut windows, "its end", &|both| both.iter().all(|rt| shows(rt, "未安装") && element(rt, STOP).is_none()));
    assert_eq!([0, 1].map(|at| shows(&windows[at], "已取消下载文档转换组件")), [true, false]);

    played.go_on();
    played.ends(FetchEnd::Failed(RuntimeFailure::Refused(503)));
    press_only(&mut windows[1], INSTALL);
    until(&mut windows, "the failure", &|both| both.iter().all(|rt| shows(rt, "下载服务返回 HTTP 503")));
    assert_eq!([0, 1].map(|at| shows(&windows[at], "没能安装文档转换组件")), [false, true]);
    assert_eq!(label_of(&windows[1], INSTALL).as_deref(), Some("重试"));
    played.ends(FetchEnd::There);
    press_only(&mut windows[1], INSTALL);
    until(&mut windows, "it is there", &|both| both.iter().all(|rt| shows(rt, "就绪")));
    assert_eq!([0, 1].map(|at| shows(&windows[at], "文档转换组件已就绪")), [false, true]);
    assert!(windows.iter().all(|rt| element(rt, INSTALL).is_none() && shows(rt, "版本 26.8.3 · 286 MB")));
    assert_eq!(played.fetched(), [RuntimeId::Documents; 3]);

    // What came or went since is seen by whoever comes back to the page.
    played.finds(RuntimeId::Documents, OnDisk::Nothing);
    press(&mut windows[0], "settings/tab-general");
    press(&mut windows[0], "settings/tab-runtimes");
    until(&mut windows, "the next look", &|both| both.iter().all(|rt| element(rt, INSTALL).is_some()));
}
