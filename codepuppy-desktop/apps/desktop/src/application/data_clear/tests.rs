use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use codepuppy_storage::data_clear::{CLEAR_WITHIN, PassEnd};

use super::*;

impl DesktopHost {
    /// Clears `level` as `window` asks for it, with no more than `within` to end what runs, and returns how it ended.
    pub(crate) fn clear_within(&self, window: WindowId, level: ClearLevel, within: Duration) -> ClearPhase {
        let pressed = Instant::now() + within - CLEAR_WITHIN;
        let taken = self.core.borrow_mut().press_clear(window, level, pressed);
        taken.unwrap();
        self.flush_background();
        self.clear_phase()
    }

    /// A clear of `level` is under way from now on, and no step of it is taken.
    pub(crate) fn begins_to_clear(&self, window: WindowId, level: ClearLevel) {
        let mut core = self.core.borrow_mut();
        let (running, now) = (core.running(level), (core.kernel.clock.monotonic(), Instant::now()));
        core.data_clear.clear.press(window, level, running, now).map(drop).unwrap();
    }
}

/// Which parts stayed is said by the state of the clear (its cases are in `codepuppy-storage`); here every one of
/// them has a word of its own in the window.
#[test]
fn a_window_says_every_part_that_stayed_by_its_name() {
    use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message};

    for bits in 1..32_u8 {
        let is = |bit: u8| bits & (1 << bit) != 0;
        let left = ClearLeftBehind { data: is(0), credentials: is(1), connectors: is(2), wallet: is(3), wakes: is(4) };
        let told = failure_to_host(ClearFailure::Stayed(left));
        assert_eq!(told, HostError::ClearStayed(left));
        for locale in [Locale::ZhCn, Locale::EnUs] {
            let say = I18nCatalog::new(locale);
            let ChoiceLabel::Text(words) = crate::bindings::status::failure_words(&told, &say) else {
                panic!("expected named stayed parts for {left:?}");
            };
            assert!(!words.contains("{}"));
            for (stayed, message) in [
                (left.data, Message::SettingsClearPartData),
                (left.credentials, Message::SettingsClearPartCredentials),
                (left.connectors, Message::SettingsClearPartConnectors),
                (left.wallet, Message::SettingsClearPartWallet),
                (left.wakes, Message::SettingsClearPartWakes),
            ] {
                assert_eq!(words.contains(say.text(message)), stayed, "{words} left={left:?}");
            }
        }
    }
}

/// A clear that lost its thread says so, and what is left in the same breath.
#[test]
fn a_window_says_what_stayed_beside_why_the_clear_did_not_end() {
    use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message};

    let left = ClearLeftBehind { connectors: true, ..ClearLeftBehind::default() };
    let told = failure_to_host(ClearFailure::StayedAfter(Box::new(ClearFailure::Other(HostError::Interrupted)), left));
    for locale in [Locale::ZhCn, Locale::EnUs] {
        let say = I18nCatalog::new(locale);
        let ChoiceLabel::Text(words) = crate::bindings::status::failure_words(&told, &say) else {
            panic!("expected both sentences");
        };
        let stays = say.filled(Message::SettingsClearPartsStay, say.text(Message::SettingsClearPartConnectors));
        assert!(words.starts_with(say.text(Message::AppOperationUnconfirmed)) && words.ends_with(&stays), "{words}");
    }
}

#[test]
fn a_data_clear_forgets_every_page_draft_and_selection_of_a_window() {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use feature_models::{CustomProviderField, PickerAction};

    let root = std::env::temp_dir().join("cp-clear-window");
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
    let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let host = crate::desktop_host(&composition, None).unwrap();
    let window = host.open_window(Surface::Workspace).window();
    host.picker_action(window, PickerAction::AddCustomProvider).unwrap();
    host.conversation_action(window, ConversationAction::ToggleChats).unwrap();
    let mut core = host.core.borrow_mut();
    core.own::<ModelsScope>().type_in_form(window, CustomProviderField::ApiKey, String::from("sk-typed"));
    core.own::<WorkspaceScope>().type_in_workspace(window, String::from("/project"));
    core.own::<ConversationScope>().type_attachment(window, String::from("/project/a.png"));
    core.own::<ConversationScope>().type_chat_search(window, String::from("定价"));
    core.own::<ExtensionsScope>().type_import(window, String::from("/project/plugin.zip"));
    let (typed, secrets) = (String::from("TOKEN=typed"), feature_customization::OwnConnectorField::Secrets);
    core.own::<ExtensionsScope>().type_own_connector(window, secrets, typed);
    let id = codepuppy_contracts::entities::AutomationId::new("daily").unwrap();
    core.own::<AutomationScope>().select_automation(window, Some(id));
    core.own::<AutomationScope>().type_automation(
        window,
        feature_automation::TextInput::Sentence,
        String::from("summarise"),
    );
    let summary = core.windows.get(&window).unwrap().summary;

    let state = core.windows.get_mut(&window).unwrap();
    let left = state.reset_for_data_clear();

    let parts = &state.parts;
    assert!(parts.models().form().is_none() && parts.extensions().import_input().is_empty());
    assert_eq!(parts.extensions().own_text(secrets), "");
    assert_eq!((parts.workspace().typed(), parts.conversation().attachment_input()), ("", ""));
    assert!(parts.conversation().chat_search().is_none() && parts.automation().new_automation().is_none());
    assert_eq!(parts.automation().selected(), None);
    assert_eq!(state.summary, summary, "the page and theme stay");

    state.return_after_data_clear(left, false);
    let parts = &state.parts;
    assert!(parts.models().form().is_some() && !parts.extensions().import_input().is_empty());
    assert_eq!(parts.extensions().own_text(secrets), "TOKEN=typed");
    assert_eq!((parts.workspace().typed(), parts.conversation().attachment_input()), ("/project", "/project/a.png"));
    let written = parts.automation().new_automation().map(|new| new.sentence.as_str());
    assert_eq!((parts.conversation().chat_search(), written), (Some("定价"), Some("summarise")));
}

/// #5: When the window that asked for a clear closes before the clear settles, an open settings window
/// (or the next settings window opened afterwards) shows the result.
#[test]
fn closing_the_asking_window_delivers_clear_outcome_to_the_next_settings_window() {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};

    let own = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
    let stamp = own.as_str();
    let root = std::env::temp_dir().join(format!("cp-clear-closed-win-{stamp}"));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
    let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let host = crate::desktop_host(&composition, None).unwrap();
    let w1 = host.open_window(Surface::Settings).window();
    let w2 = host.open_window(Surface::Conversation).window();

    let ticket = {
        let mut core = host.core.borrow_mut();
        let now = (core.kernel.clock.monotonic(), Instant::now());
        let running = core.running(ClearLevel::Credentials);
        match core.data_clear.clear.press(w1, ClearLevel::Credentials, running, now).unwrap() {
            ClearEffect::Quiesce(step) => step.ticket,
            _ => panic!("expected quiesce"),
        }
    };
    host.close_window(w1);
    {
        let mut core = host.core.borrow_mut();
        core.clear_effect(ClearDone::Step(ClearReceipt {
            ticket,
            ended: StepEnded::Quiesced { unstopped: BTreeSet::new() },
        }))
        .unwrap();
        let end = PassEnd::Removed(ClearLeftBehind { wallet: true, ..ClearLeftBehind::default() });
        core.clear_effect(ClearDone::Step(ClearReceipt { ticket, ended: StepEnded::Passed { end, shown: None } }))
            .unwrap();
    }
    assert_eq!(host.job_error(w2), None, "conversation window does not steal unshown settings clear outcome");
    let w3 = host.open_window(Surface::Settings).window();
    let expected = HostError::ClearStayed(ClearLeftBehind { wallet: true, ..ClearLeftBehind::default() });
    assert_eq!(host.job_error(w3), Some(expected), "next settings window must show the unshown clear outcome");
}

/// #13: A log writer stuck in disk I/O must time out under the clear deadline instead of blocking forever.
#[test]
fn a_stuck_log_writer_does_not_hang_clear_beyond_its_deadline() {
    use std::sync::mpsc;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_platform::system::log_files::{LogPort, Record};

    struct StuckLog {
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl LogPort for StuckLog {
        fn write(&self, _: &'static str, _: &str) {}
        fn keep(&self, _: &'static str, said: &str) -> Arc<Record> {
            panic!("nothing fails here: {said}")
        }
        fn keep_again(&self, _: &Arc<Record>) {}
        fn begin(&self) {}
        fn settle(&self, _: Duration) {}
        fn hold(&self) {
            let _ = self.hold_within(Duration::from_secs(5));
        }
        fn hold_within(&self, within: Duration) -> bool {
            self.release.lock().unwrap().recv_timeout(within).is_ok()
        }
        fn go_on(&self) {}
    }

    let own = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
    let stamp = own.as_str();
    let root = std::env::temp_dir().join(format!("cp-clear-stuck-log-{stamp}"));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
    let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let host = crate::desktop_host(&composition, None).unwrap();
    let (_release_tx, release_rx) = mpsc::channel();
    host.runtime_diagnostics().write_to(Arc::new(StuckLog { release: Mutex::new(release_rx) }));

    let window = host.open_window(Surface::Settings).window();

    let since = Instant::now();
    let phase = host.clear_within(window, ClearLevel::Data, Duration::from_millis(150));
    let elapsed = since.elapsed();
    assert!(elapsed < Duration::from_secs(2), "stuck log writer ignored clear deadline: {elapsed:?}");
    assert!(
        !matches!(phase, ClearPhase::Completed { .. }),
        "clear must not report Completed while log writer is stuck"
    );
}
