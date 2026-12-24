//! Scenario (G2/G3, AC-05/07/08/20): the full models-and-settings journey in two headless Rune
//! windows over one host, in Chinese and English and in light and dark: per-window drafts, a
//! kept BYOK selection the engine has not registered, a preflight-blocked send that never
//! reaches the transport, surface and theme switches that keep every draft, an ambiguous send
//! that is checked read-only and never resent automatically, a manual retry that reuses the
//! pre-minted message id, and a second read-only consumer of both projections.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

use std::sync::Arc;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::models::{ModelSource, PreflightBlockReason, SelectedInvalidReason, SendBlockReason};
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{PromptAdmission, PromptDelivery};
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_desktop::{DesktopHost, Surface};
use codepuppy_session::ReconcileOutcome;
use codepuppy_ui::host::{Ime, Key, Mods};
use codepuppy_ui::{I18nCatalog, Locale, Message, Node, ThemeChoice};
use feature_models::DRAFT_KEY;
use support::*;

const WINDOW1_DRAFT: &str = "请帮我验证五层原生架构与唯一决定权边界";
const WINDOW2_DRAFT: &str = "第二窗口独立草稿";

fn has_key(node: &Node, key: &str) -> bool {
    node.find(key).is_some()
}

fn alert_message(node: &Node, key: &str) -> Option<&'static str> {
    match node.find(key)? {
        Node::Alert { message, .. } | Node::Notice { message, .. } => Some(message),
        _ => None,
    }
}

fn journey(locale: Locale, system_dark: bool) {
    let catalog = I18nCatalog::new(locale);
    let registration = SwitchableRegistration::ready(&[(PLATFORM, "fable")]);
    let transport = ScriptedTransport::new(
        vec![ambiguous(AmbiguousCause::Timeout), PromptAdmission::Admitted],
        vec![ReconcileOutcome::StillUnknown],
    );
    let prompts: Arc<dyn codepuppy_session::Ports> = transport.clone();
    let settings = MemorySettings::default();
    let root = TempRoot::new("journey", BuildChannel::Dev);
    let host =
        host_in(&root, config(locale), memory_environment(settings, Box::new(registration.clone()), Some(prompts)));
    let w1 = host.open_window_with(Surface::Models, locale, None);
    let w2 = host.open_window_with(Surface::Models, locale, None);
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, system_dark);
    let mut rt2 = runtime(w2, system_dark);
    assert_accessible(&rt1);

    // Each window keeps its own draft for the same workspace. Chinese arrives through the input
    // method: the open composition shows in the draft but is not part of it until committed.
    press(&mut rt1, DRAFT_KEY);
    assert_eq!(focused(&rt1).as_deref(), Some(DRAFT_KEY), "a press focuses the draft");
    ime(&mut rt1, Ime::Preedit(String::from("qing bang wo"), Some((12, 12)), Vec::new()));
    assert_eq!(text_of(&rt1, "models/draft:preedit").as_deref(), Some("qing bang wo"));
    assert_eq!(host.draft(id1), "", "a composition is not part of the draft");
    let composer = a11y_node(&rt1, DRAFT_KEY).expect("the draft is in the accessibility tree");
    assert_eq!(composer.label(), Some(catalog.text(Message::ConversationComposerLabel)));
    assert_eq!(composer.value().unwrap_or_default(), "", "assistive technology reads committed text only");
    assert!(!composer.is_read_only(), "the composer is editable");
    ime(&mut rt1, Ime::Commit(String::from(WINDOW1_DRAFT)));
    assert!(element(&rt1, "models/draft:preedit").is_none(), "the commit ends the composition");
    assert_eq!(a11y_node(&rt1, DRAFT_KEY).unwrap().value(), Some(WINDOW1_DRAFT));
    press(&mut rt2, DRAFT_KEY);
    ime(&mut rt2, Ime::Commit(format!("{WINDOW2_DRAFT}！")));
    // Backspace removes one whole character, never part of a multi-byte one.
    key(&mut rt2, Key::Backspace, Mods::NONE);
    assert_eq!(host.draft(id2), WINDOW2_DRAFT);
    key(&mut rt2, Key::Text(String::from("!")), Mods::SHIFT);
    key(&mut rt2, Key::Backspace, Mods::NONE);
    key(&mut rt2, Key::Backspace, Mods::NONE);
    assert_eq!(host.draft(id2), WINDOW2_DRAFT.strip_suffix('稿').unwrap());
    ime(&mut rt2, Ime::Commit(String::from("稿")));
    assert_eq!(host.draft(id1), WINDOW1_DRAFT);
    assert_eq!(host.draft(id2), WINDOW2_DRAFT);
    assert_eq!(text_of(&rt1, "models/draft:text").as_deref(), Some(WINDOW1_DRAFT));
    assert_ne!(host.draft_key(id1), host.draft_key(id2));

    // The engine has not registered `deepseek-byok`; its local key keeps the selection (#595).
    press(&mut rt1, "models/picker");
    assert!(host.window(id1).unwrap().picker_open);
    press(&mut rt1, "models/picker-option-byok");
    let byok = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
    let models = host.window_models(id1);
    assert_eq!(models.selected.as_ref(), Some(&byok));
    assert_eq!(models.selected_invalid, None);
    assert_eq!(models.preflight, Some(PreflightBlockReason::ByokNotRegistered));
    assert!(!host.window(id1).unwrap().picker_open);

    // The status bar reads both projections as they are.
    assert_eq!(status_of(&host, id1), Message::preflight(PreflightBlockReason::ByokNotRegistered).key());
    assert_eq!(host.status().followup, PromptDelivery::Queue);

    // mod+enter sends with the follow-up preference; the preflight stops it before the transport.
    key(&mut rt1, Key::Enter, Mods::CMD);
    assert!(transport.submitted().is_empty(), "a blocked send never reaches the transport");
    let page = host.page(id1).unwrap();
    assert_eq!(
        alert_message(&page, "models/send-blocked"),
        Some(Message::preflight(PreflightBlockReason::ByokNotRegistered).key())
    );
    let blocked = catalog.text(Message::preflight(PreflightBlockReason::ByokNotRegistered));
    let drawn = rt1.elements().into_iter().any(|info| info.text.as_deref() == Some(blocked));
    assert!(drawn, "the localized block reason is drawn");
    assert_eq!(host.draft(id1), WINDOW1_DRAFT);
    assert_eq!(host.window_models(id1).selected.as_ref(), Some(&byok));

    // Switching surfaces, the theme and the font keeps both drafts and the selection.
    press(&mut rt1, Surface::Settings.tab_key());
    assert_eq!(host.window(id1).unwrap().surface, Surface::Settings);
    assert_accessible(&rt1);
    press(&mut rt1, "settings/tab-appearance");
    let dark_choice = if system_dark { "settings/theme-option#1" } else { "settings/theme-option#2" };
    press(&mut rt1, dark_choice);
    settle_writes(&mut rt1);
    let saved = host.settings_snapshot().ui.unwrap().value.appearance.color_scheme;
    assert_ne!(saved, ThemeChoice::System);
    assert_eq!(host.presented(id1).unwrap().theme.choice, saved);
    type_font_size(&mut rt1, 16);
    settle_writes(&mut rt1);
    assert_eq!(host.settings_snapshot().ui.unwrap().value.appearance.font_size, 16);
    key(&mut rt1, Key::Command('2'), Mods::CMD);
    assert_eq!(host.window(id1).unwrap().surface, Surface::Models);
    key(&mut rt1, Key::Command('L'), Mods::CMD | Mods::SHIFT);
    let toggled = host.window(id1).unwrap().theme;
    assert!(toggled.is_some_and(|theme| theme != saved), "the theme shortcut toggles the window's theme");
    assert_eq!(host.draft(id1), WINDOW1_DRAFT);
    assert_eq!(host.draft(id2), WINDOW2_DRAFT);
    assert_eq!(host.window_models(id1).selected.as_ref(), Some(&byok));
    let window2 = host.window(id2).unwrap();
    assert_eq!((window2.surface, window2.theme), (Surface::Models, None));
    refresh(&mut rt2);
    let other = host.presented(id2).unwrap();
    assert_eq!((other.font_size, other.theme.choice), (16, saved), "the other window shows what was committed");
    assert_eq!(text_of(&rt2, "models/draft:text").as_deref(), Some(WINDOW2_DRAFT));

    // Keyboard users reach the composer controls with Tab.
    tab_to(&mut rt1, Surface::Settings.tab_key());
    let visited = tab_to(&mut rt1, "models/send");
    let picker = visited.iter().position(|key| key == "models/picker");
    let draft = visited.iter().position(|key| key == DRAFT_KEY);
    assert!(picker.is_some() && picker < draft, "Tab follows the page order: {visited:?}");

    // Once the engine registers the model the preflight clears and the blocked notice goes.
    registration.set_ready(&[(PLATFORM, "fable"), (BYOK, "deepseek-chat")]);
    host.refresh_models().unwrap();
    refresh(&mut rt1);
    assert_eq!(host.window_models(id1).preflight, None);
    assert!(!has_key(&host.page(id1).unwrap(), "models/send-blocked"));
    assert!(element(&rt1, "models/send-blocked").is_none());
    assert_eq!(status_of(&host, id1), Message::StatusReady.key());

    // First send: unknown outcome. Sent once, checked read-only once, nothing resent.
    press(&mut rt1, "models/send");
    let sent = transport.submitted();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].text, WINDOW1_DRAFT);
    assert_eq!(sent[0].delivery, PromptDelivery::Queue);
    assert_eq!(sent[0].model, Some(model_ref(BYOK, "deepseek-chat")));
    assert_eq!(transport.probe_count(), 1);
    let key1 = host.draft_key(id1).unwrap();
    let message_id = host.session_snapshot().latest.get(&key1).cloned().unwrap();
    assert_eq!(sent[0].message_id, message_id);
    assert_eq!(host.draft(id1), WINDOW1_DRAFT, "an unconfirmed send keeps the draft");
    let page = host.page(id1).unwrap();
    assert_eq!(
        alert_message(&page, "models/send-unconfirmed"),
        Some(Message::reconciling(AmbiguousCause::Timeout).key())
    );
    assert!(element(&rt1, "models/reconcile").is_some());

    // The explicit check is read-only too.
    press(&mut rt1, "models/reconcile");
    assert_eq!(transport.submitted().len(), 1, "checking never resends");
    assert_eq!(transport.probe_count(), 2);
    assert_eq!(host.draft(id1), WINDOW1_DRAFT);

    // A manual retry of the unchanged draft reuses the same message id; admission clears only
    // this window's draft.
    press(&mut rt1, "models/send");
    let sent = transport.submitted();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].message_id, message_id, "the retry reuses the pre-minted message id");
    assert_eq!(sent[1].session_id, sent[0].session_id);
    assert_eq!(host.draft(id1), "");
    assert_eq!(host.draft(id2), WINDOW2_DRAFT);
    let session = host.session_snapshot();
    assert!(session.is_admitted(&message_id));
    assert_eq!(session.admitted.values().flatten().filter(|id| **id == message_id).count(), 1);
    assert!(element(&rt1, "models/send-unconfirmed").is_none());
    refresh(&mut rt2);
    assert_eq!(text_of(&rt2, "models/draft:text").as_deref(), Some(WINDOW2_DRAFT));

    // Both windows render the same status tree from the same projections.
    refresh(&mut rt1);
    assert_eq!(host.presented(id1).unwrap().status, host.presented(id2).unwrap().status);
    let timeline = host.timeline();
    for milestone in [
        StartupMilestone::ProcessEntry,
        StartupMilestone::FirstFrame,
        StartupMilestone::InputReady,
        StartupMilestone::FirstMessageAdmitted,
    ] {
        assert!(timeline.elapsed_nanos(milestone).is_some(), "{milestone:?} recorded");
    }
}

#[test]
fn chinese_light_journey() {
    journey(Locale::ZhCn, false);
}

#[test]
fn english_dark_journey() {
    journey(Locale::EnUs, true);
}

#[test]
fn without_an_engine_a_send_says_nothing_was_sent_and_keeps_the_draft() {
    let registration = SwitchableRegistration::ready(&[(PLATFORM, "fable")]);
    let root = TempRoot::new("offline", BuildChannel::Dev);
    let host = host_in(
        &root,
        config(Locale::ZhCn),
        memory_environment(MemorySettings::default(), Box::new(registration), None),
    );
    let shell = host.open_window(Surface::Models);
    let id = shell.window();
    let mut rt = runtime(shell, false);
    press(&mut rt, DRAFT_KEY);
    type_text(&mut rt, WINDOW1_DRAFT);
    press(&mut rt, "models/send");
    assert_eq!(
        alert_message(&host.page(id).unwrap(), "models/send-blocked"),
        Some(Message::ConversationEngineOffline.key())
    );
    assert_eq!(host.draft(id), WINDOW1_DRAFT);
    assert!(host.session_snapshot().latest.is_empty(), "nothing reached the session domain");
}

/// One window over a host whose engine registered `models`, with an admitting transport.
/// The data root it lives in is returned too: it must outlive the host.
/// What the status bar of `window` said of its model in the last frame.
fn status_of(host: &DesktopHost, window: WindowId) -> &'static str {
    match host.presented(window).unwrap().status.find("app/status-models") {
        Some(Node::Notice { message, .. }) => message,
        other => panic!("{other:?}"),
    }
}

fn blocked_send_host(
    models: &[(&str, &str)],
) -> (DesktopHost, SwitchableRegistration, Arc<ScriptedTransport>, TempRoot) {
    let registration = SwitchableRegistration::ready(models);
    let transport = ScriptedTransport::new(Vec::new(), Vec::new());
    let prompts: Arc<dyn codepuppy_session::Ports> = transport.clone();
    let environment = memory_environment(MemorySettings::default(), Box::new(registration.clone()), Some(prompts));
    let root = TempRoot::new("blocked", BuildChannel::Dev);
    (host_in(&root, config(Locale::ZhCn), environment), registration, transport, root)
}

#[test]
fn a_directory_refresh_that_removes_the_provider_blocks_the_send_and_keeps_the_selection() {
    let (host, registration, transport, _root) = blocked_send_host(&[(PLATFORM, "fable"), ("lab", "qwen")]);
    let shell = host.open_window(Surface::Models);
    let id = shell.window();
    let mut rt = runtime(shell, false);
    press(&mut rt, "models/picker");
    press(&mut rt, "models/picker-option-custom");
    let custom = model_key(ModelSource::Custom, "lab", "qwen");
    assert_eq!(host.window_models(id).executable_target.as_ref(), Some(&custom));

    // The refreshed directory no longer has the endpoint. The preflight alone would let a send
    // through; the domain's send verdict must not.
    registration.set_ready(&[(PLATFORM, "fable")]);
    host.refresh_models().unwrap();
    let models = host.window_models(id);
    assert_eq!(models.preflight, None);
    assert_eq!(models.executable_target, None);
    assert_eq!(models.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::ProviderGone)));

    press(&mut rt, DRAFT_KEY);
    type_text(&mut rt, WINDOW1_DRAFT);
    press(&mut rt, "models/send");
    key(&mut rt, Key::Enter, Mods::CMD);
    assert!(transport.submitted().is_empty(), "a send without an executable target never reaches the transport");
    assert!(host.session_snapshot().latest.is_empty(), "nothing reached the session domain");
    assert_eq!(
        alert_message(&host.page(id).unwrap(), "models/send-blocked"),
        Some(Message::selected_invalid(SelectedInvalidReason::ProviderGone).key())
    );
    assert_eq!(status_of(&host, id), Message::selected_invalid(SelectedInvalidReason::ProviderGone).key());
    // The selection stays, and stays on screen with its explanation.
    assert_eq!(host.window_models(id).selected.as_ref(), Some(&custom));
    assert_eq!(text_of(&rt, "models/selected").as_deref(), Some("lab/qwen"));
    assert!(element(&rt, "models/selected-invalid").is_some());
    assert_eq!(host.draft(id), WINDOW1_DRAFT);
}

#[test]
fn an_account_change_that_loses_credit_blocks_the_send_and_keeps_the_selection() {
    let (host, _registration, transport, _root) = blocked_send_host(&[(PLATFORM, "fable")]);
    let shell = host.open_window(Surface::Models);
    let id = shell.window();
    let mut rt = runtime(shell, false);
    press(&mut rt, "models/picker");
    press(&mut rt, "models/picker-option-platform");
    let platform = model_key(ModelSource::Platform, PLATFORM, "fable");
    assert_eq!(host.window_models(id).executable_target.as_ref(), Some(&platform));

    // The account domain reports that the membership and wallet ran out.
    let broke = codepuppy_models::AccountFacts { account_usable: false, ..signed_in() };
    host.account_facts_arrived(broke).unwrap();
    let models = host.window_models(id);
    assert_eq!(models.preflight, None);
    assert_eq!(models.executable_target, None);
    assert_eq!(models.send_block, Some(SendBlockReason::Selected(SelectedInvalidReason::NeedsCredit)));

    refresh(&mut rt);
    press(&mut rt, DRAFT_KEY);
    type_text(&mut rt, WINDOW1_DRAFT);
    key(&mut rt, Key::Enter, Mods::CMD);
    assert!(transport.submitted().is_empty(), "a send without an executable target never reaches the transport");
    assert_eq!(
        alert_message(&host.page(id).unwrap(), "models/send-blocked"),
        Some(Message::selected_invalid(SelectedInvalidReason::NeedsCredit).key())
    );
    assert_eq!(host.window_models(id).selected.as_ref(), Some(&platform));
    assert_eq!(text_of(&rt, "models/selected").as_deref(), Some("Fable"));
    assert!(element(&rt, "models/selected-invalid").is_some());
    assert_eq!(host.draft(id), WINDOW1_DRAFT);

    // Credit is back: the notice goes and the send runs on exactly the published target.
    host.account_facts_arrived(signed_in()).unwrap();
    refresh(&mut rt);
    assert!(element(&rt, "models/send-blocked").is_none());
    press(&mut rt, "models/send");
    let sent = transport.submitted();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].model, Some(platform.engine_ref()));
    assert_eq!(host.draft(id), "");
}
