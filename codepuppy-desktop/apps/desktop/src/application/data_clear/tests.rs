use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use codepuppy_automation::AutomationStoragePort;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_workspace::ClearAbortReason;

use super::*;

const PRESSED_IN: WindowId = WindowId::new(1);

struct NoLedger;

impl AutomationStoragePort for NoLedger {
    fn read(&self) -> Result<RawReadOutcome, StorageFailure> {
        Ok(RawReadOutcome::Missing)
    }

    fn write(&self, _: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        Ok(())
    }
}

/// A clear and what the host around it does meanwhile, without a host.
struct Clearing {
    clear: DesktopClearState,
    around: Around,
}

impl Clearing {
    fn new() -> Self {
        let around = Around {
            host_unstopped: BTreeSet::new(),
            terminals: false,
            submitted: 0,
            now: MonotonicInstant::from_nanos(0),
            at: Instant::now(),
        };
        Self { clear: DesktopClearState::new(), around }
    }

    fn press(&mut self) -> ClearTicket {
        self.press_for(ClearLevel::Data)
    }

    fn press_for(&mut self, level: ClearLevel) -> ClearTicket {
        let now = (self.around.now, self.around.at);
        match self.clear.press(PRESSED_IN, level, Running::default(), now).unwrap() {
            ClearEffect::Quiesce(step) => step.ticket,
            _ => panic!("what runs is ended first"),
        }
    }

    fn settle(
        &mut self,
        ticket: ClearTicket,
        ended: StepEnded<Box<ClearedDomains>, Box<ExtensionsLook>, HostError>,
    ) -> Vec<DesktopClearEffect> {
        let mut effects = Vec::new();
        self.clear.settle(ClearReceipt { ticket, ended }, &self.around, &mut effects);
        effects
    }

    fn begin_wipe(&mut self, ticket: ClearTicket) {
        let effects = self.settle(ticket, StepEnded::Quiesced { unstopped: BTreeSet::new() });
        assert!(
            matches!(&effects[..], [ClearEffect::Leave { again: false }, ClearEffect::Wipe(step)] if step.pause.is_zero())
        );
        self.queue_wipe(ticket);
    }

    fn queue_wipe(&mut self, ticket: ClearTicket) {
        self.around.submitted += 1;
        self.clear.wipe_queued(ticket, Some(self.around.submitted));
    }

    fn pass(&mut self, time: Duration) {
        self.around.at += time;
        self.around.now = MonotonicInstant::from_nanos(self.around.now.nanos() + time.as_nanos() as u64);
    }

    fn aborted(&self) -> Option<&ClearAbortReason> {
        match self.clear.phase() {
            ClearPhase::Aborted { reason, .. } => Some(reason),
            _ => None,
        }
    }

    fn take_told(&mut self, effects: &[DesktopClearEffect]) -> Option<HostError> {
        assert!(matches!(effects.last(), Some(ClearEffect::DeliverOutcome { asked_window: PRESSED_IN })));
        self.clear.take_unshown().map(failure_to_host)
    }
}

fn first_run() -> Box<ClearedDomains> {
    let fence = EpochFence {
        account_epoch: AccountEpoch::new(1),
        engine_generation: EngineGeneration::new(1),
        workspace_id: None,
    };
    Box::new(ClearedDomains {
        engine: Err(CatalogError::Unavailable),
        custom: Ok(None),
        approvals: ApprovalDesk::new(fence, None),
        extensions: ExtensionsLook::default(),
        automation: AutomationHost::unread(Box::new(NoLedger), None, None).view(),
    })
}

fn wiped() -> StepEnded<Box<ClearedDomains>, Box<ExtensionsLook>, HostError> {
    StepEnded::Wiped {
        credentials_gone: true,
        emptied: EmptiedOutcome {
            foreign_root: false,
            data_gone: true,
            connectors_gone: true,
            wallets_gone: true,
            wakes_gone: true,
            domains: Some(first_run()),
        },
    }
}

#[test]
fn a_save_on_its_way_is_waited_for_and_one_beside_the_wipe_is_wiped_too() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.around.host_unstopped = BTreeSet::from([ClearWriterKind::Storage]);
    for _ in 0..3 {
        let effects = clearing.settle(ticket, StepEnded::Quiesced { unstopped: BTreeSet::new() });
        assert!(matches!(&effects[..], [ClearEffect::Quiesce(step)] if step.pause == CLEAR_RECHECK));
    }
    clearing.around.host_unstopped.clear();
    clearing.begin_wipe(ticket);

    type Beside = fn(&mut Around);
    let beside: [Beside; 3] = [
        |around| {
            around.host_unstopped.insert(ClearWriterKind::Storage);
        },
        |around| around.submitted += 1,
        |around| around.terminals = true,
    ];
    for beside in beside {
        beside(&mut clearing.around);
        let effects = clearing.settle(ticket, wiped());
        assert!(
            matches!(&effects[..], [ClearEffect::Leave { again: true }, ClearEffect::Wipe(step)] if step.pause == CLEAR_RECHECK)
        );
        assert!(matches!(clearing.clear.phase(), ClearPhase::Wiping { .. }));
        clearing.around.host_unstopped.clear();
        clearing.around.terminals = false;
        clearing.queue_wipe(ticket);
    }
    let effects = clearing.settle(ticket, wiped());
    assert!(matches!(&effects[..], [ClearEffect::Show { domains: Some(_), .. }]));
    assert!(matches!(clearing.clear.phase(), ClearPhase::Completed { .. }));
}

#[test]
fn a_receipt_of_a_clear_that_is_over_does_nothing_to_the_next_one() {
    let mut clearing = Clearing::new();
    let earlier = clearing.press();
    clearing.settle(earlier, StepEnded::Lost(Some(HostError::Interrupted)));
    let next = clearing.press();
    assert_ne!(earlier, next);
    let phase = clearing.clear.phase().clone();
    let late =
        [StepEnded::Quiesced { unstopped: BTreeSet::new() }, wiped(), StepEnded::Lost(Some(HostError::Interrupted))];
    for ended in late {
        assert!(clearing.settle(earlier, ended).is_empty());
        clearing.clear.wipe_queued(earlier, Some(9));
        assert_eq!(clearing.clear.phase(), &phase);
    }
    clearing.begin_wipe(next);
    assert!(matches!(&clearing.settle(next, wiped())[..], [ClearEffect::Show { .. }]));
    assert!(clearing.settle(next, wiped()).is_empty());
    assert!(matches!(clearing.clear.phase(), ClearPhase::Completed { .. }));
}

#[test]
fn a_lost_step_ends_the_clear_and_wipes_only_with_a_leave() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    let effects = clearing.settle(ticket, StepEnded::Lost(Some(HostError::Interrupted)));
    assert_eq!(effects.len(), 1);
    assert_eq!(clearing.take_told(&effects), Some(HostError::Interrupted));
    let stopped_at = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
    assert_eq!(clearing.aborted(), Some(&stopped_at));

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    let mut effects = clearing.settle(ticket, StepEnded::Lost(Some(HostError::Interrupted)));
    assert_eq!(effects.len(), 2);
    assert_eq!(clearing.take_told(&effects), Some(HostError::Interrupted));
    let ClearEffect::WipeHere { leave, .. } = effects.remove(0) else { panic!("part of it may be gone already") };
    clearing.clear.finish(leave, Err(ClearAbortReason::WipeFailed)).unwrap();
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
    clearing.press();
}

#[test]
fn a_clear_gives_up_on_what_never_comes_to_rest() {
    let mut clearing = Clearing::new();
    for (step_writers, host_writers, stopped_at, expected_writers) in [
        (
            BTreeSet::from([ClearWriterKind::Engine]),
            BTreeSet::new(),
            ClearSubsystem::EngineSidecars,
            BTreeSet::from([ClearWriterKind::Engine]),
        ),
        (
            BTreeSet::from([ClearWriterKind::Terminal]),
            BTreeSet::from([ClearWriterKind::Storage]),
            ClearSubsystem::EngineSidecars,
            BTreeSet::from([ClearWriterKind::Terminal, ClearWriterKind::Storage]),
        ),
        (
            BTreeSet::new(),
            BTreeSet::from([ClearWriterKind::Storage]),
            ClearSubsystem::PackageStore,
            BTreeSet::from([ClearWriterKind::Storage]),
        ),
    ] {
        let ticket = clearing.press();
        clearing.around.host_unstopped = host_writers;
        clearing.pass(CLEAR_WITHIN);
        let effects = clearing.settle(ticket, StepEnded::Quiesced { unstopped: step_writers });
        assert_eq!(effects.len(), 1, "nothing is removed");
        assert_eq!(clearing.aborted(), Some(&ClearAbortReason::SubsystemFailedToQuiesce(stopped_at)));
        assert_eq!(clearing.take_told(&effects), Some(HostError::ClearNotStopped(expected_writers)));
    }

    clearing.around.host_unstopped.clear();
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    clearing.around.host_unstopped.insert(ClearWriterKind::Storage);
    clearing.pass(CLEAR_WITHIN);
    let effects = clearing.settle(ticket, wiped());
    assert!(matches!(&effects[..], [ClearEffect::Show { domains: Some(_), .. }, ClearEffect::DeliverOutcome { .. }]));
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
}

#[test]
fn a_credential_that_may_be_left_behind_is_told_with_the_data_root_emptied() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    let emptied = EmptiedOutcome {
        foreign_root: false,
        data_gone: true,
        connectors_gone: true,
        wallets_gone: true,
        wakes_gone: true,
        domains: Some(first_run()),
    };
    let effects = clearing.settle(ticket, StepEnded::Wiped { credentials_gone: false, emptied });
    let stays = HostError::ClearStayed(ClearLeftBehind { credentials: true, ..ClearLeftBehind::default() });
    assert!(matches!(&effects[..], [ClearEffect::Show { domains: Some(_), .. }, ClearEffect::DeliverOutcome { .. }]));
    assert_eq!(clearing.take_told(&effects), Some(stays));
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
}

#[test]
fn a_data_clear_names_what_stayed_without_hiding_one_part_behind_another() {
    use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message};

    let zh = I18nCatalog::new(Locale::ZhCn);
    let en = I18nCatalog::new(Locale::EnUs);
    let mut clearing = Clearing::new();
    for data_gone in [false, true] {
        for credentials_gone in [false, true] {
            for connectors_gone in [false, true] {
                for wallets_gone in [false, true] {
                    for wakes_gone in [false, true] {
                        let ticket = clearing.press();
                        clearing.begin_wipe(ticket);
                        let emptied = EmptiedOutcome {
                            foreign_root: false,
                            data_gone,
                            connectors_gone,
                            wallets_gone,
                            wakes_gone,
                            domains: Some(first_run()),
                        };
                        let effects = clearing.settle(ticket, StepEnded::Wiped { credentials_gone, emptied });
                        let left = ClearLeftBehind {
                            data: !data_gone,
                            credentials: !credentials_gone,
                            connectors: !connectors_gone,
                            wallet: !wallets_gone,
                            wakes: !wakes_gone,
                        };
                        if left.is_empty() {
                            assert_eq!(clearing.aborted(), None);
                            assert_eq!(effects.len(), 1);
                            continue;
                        }
                        let expected_abort =
                            if !left.data && !left.credentials && !left.connectors && !left.wallet && left.wakes {
                                ClearAbortReason::WakesLeft
                            } else {
                                ClearAbortReason::WipeFailed
                            };
                        assert_eq!(clearing.aborted(), Some(&expected_abort));
                        let told = HostError::ClearStayed(left);
                        assert_eq!(clearing.take_told(&effects), Some(told.clone()));
                        let ChoiceLabel::Text(zh_words) = crate::bindings::status::failure_words(&told, &zh) else {
                            panic!("expected named stayed parts in zh for {left:?}");
                        };
                        let ChoiceLabel::Text(en_words) = crate::bindings::status::failure_words(&told, &en) else {
                            panic!("expected named stayed parts in en for {left:?}");
                        };
                        assert!(!zh_words.contains("{}") && !en_words.contains("{}"));
                        for (stayed, msg) in [
                            (left.data, Message::SettingsClearPartData),
                            (left.credentials, Message::SettingsClearPartCredentials),
                            (left.connectors, Message::SettingsClearPartConnectors),
                            (left.wallet, Message::SettingsClearPartWallet),
                            (left.wakes, Message::SettingsClearPartWakes),
                        ] {
                            assert_eq!(zh_words.contains(zh.text(msg)), stayed, "zh={zh_words} left={left:?}");
                            assert_eq!(en_words.contains(en.text(msg)), stayed, "en={en_words} left={left:?}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_clear_of_the_credentials_names_what_stays() {
    let mut clearing = Clearing::new();
    for account in [false, true] {
        for connectors in [false, true] {
            for wallets in [false, true] {
                let ticket = clearing.press_for(ClearLevel::Credentials);
                let effects = clearing.settle(ticket, StepEnded::Quiesced { unstopped: BTreeSet::new() });
                assert!(matches!(&effects[..], [ClearEffect::Wipe(_)]), "no window forgets anything it shows");
                let forgotten =
                    ForgottenOutcome { account, connectors, wallets, extensions: Box::new(ExtensionsLook::default()) };
                let effects = clearing.settle(ticket, StepEnded::Forgotten(Box::new(forgotten)));
                assert!(matches!(
                    &effects[..2],
                    [ClearEffect::ShowExtensions(_), ClearEffect::Show { domains: None, .. }]
                ));
                let left = ClearLeftBehind {
                    data: false,
                    credentials: !account,
                    connectors: !connectors,
                    wallet: !wallets,
                    wakes: false,
                };
                if left.is_empty() {
                    assert_eq!(effects.len(), 2);
                    assert_eq!(clearing.aborted(), None);
                } else {
                    let stays = HostError::ClearStayed(left);
                    assert_eq!(effects.len(), 3);
                    assert_eq!(clearing.take_told(&effects), Some(stays));
                    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
                }
            }
        }
    }
}

#[test]
fn a_wipe_that_finds_something_running_removes_nothing_and_can_be_repeated() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    let effects = clearing.settle(
        ticket,
        StepEnded::Kept {
            subsystem: ClearSubsystem::EngineSidecars,
            unstopped: BTreeSet::from([ClearWriterKind::Engine]),
            domains: None,
        },
    );
    assert!(matches!(&effects[..], [ClearEffect::Return, ClearEffect::DeliverOutcome { .. }]));
    let stopped_at = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
    assert_eq!(clearing.aborted(), Some(&stopped_at));
    assert_eq!(
        clearing.take_told(&effects),
        Some(HostError::ClearNotStopped(BTreeSet::from([ClearWriterKind::Engine])))
    );

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    clearing.around.submitted += 1;
    let effects = clearing.settle(ticket, wiped());
    assert!(matches!(&effects[..], [ClearEffect::Leave { again: true }, ClearEffect::Wipe(step)] if step.again));
    let effects = clearing.settle(
        ticket,
        StepEnded::Kept {
            subsystem: ClearSubsystem::BackgroundWriters,
            unstopped: BTreeSet::from([ClearWriterKind::Storage]),
            domains: Some(first_run()),
        },
    );
    assert!(matches!(&effects[..], [ClearEffect::Show { domains: Some(_), .. }, ClearEffect::DeliverOutcome { .. }]));
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
    assert_eq!(
        clearing.take_told(&effects),
        Some(HostError::ClearStayed(ClearLeftBehind { data: true, ..ClearLeftBehind::default() }))
    );

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    assert!(matches!(&clearing.settle(ticket, wiped())[..], [ClearEffect::Show { .. }]));
    assert!(matches!(clearing.clear.phase(), ClearPhase::Completed { .. }));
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
    core.type_in_form(window, CustomProviderField::ApiKey, String::from("sk-typed"));
    core.type_in_workspace(window, String::from("/project"));
    core.type_attachment(window, String::from("/project/a.png"));
    core.type_chat_search(window, String::from("定价"));
    core.type_import(window, String::from("/project/plugin.zip"));
    let id = codepuppy_contracts::entities::AutomationId::new("daily").unwrap();
    core.select_automation(window, Some(id));
    core.type_automation(window, feature_automation::TextInput::Sentence, String::from("summarise"));
    let summary = core.windows.get(&window).unwrap().summary;

    let state = core.windows.get_mut(&window).unwrap();
    let left = state.reset_for_data_clear();

    let parts = &state.parts;
    assert!(parts.models().form().is_none() && parts.extensions().import_input().is_empty());
    assert_eq!((parts.workspace().typed(), parts.conversation().attachment_input()), ("", ""));
    assert!(parts.conversation().chat_search().is_none() && parts.automation().new_automation().is_none());
    assert_eq!(parts.automation().selected(), None);
    assert_eq!(state.summary, summary, "the page and theme stay");

    state.return_after_data_clear(left, false);
    let parts = &state.parts;
    assert!(parts.models().form().is_some() && !parts.extensions().import_input().is_empty());
    assert_eq!((parts.workspace().typed(), parts.conversation().attachment_input()), ("/project", "/project/a.png"));
    let written = parts.automation().new_automation().map(|new| new.sentence.as_str());
    assert_eq!((parts.conversation().chat_search(), written), (Some("定价"), Some("summarise")));
}

/// #4: When a concurrent write triggers a second wipe pass and that retry cannot start, the parts already
/// known to have stayed from the first pass (e.g. scheduled wakes) are kept alongside data, never lost.
#[test]
fn a_retry_wipe_that_cannot_begin_keeps_earlier_stayed_parts() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    clearing.around.submitted += 1;
    let first = StepEnded::Wiped {
        credentials_gone: true,
        emptied: EmptiedOutcome {
            foreign_root: false,
            data_gone: true,
            connectors_gone: true,
            wallets_gone: true,
            wakes_gone: false,
            domains: Some(first_run()),
        },
    };
    let effects = clearing.settle(ticket, first);
    assert!(matches!(&effects[..], [ClearEffect::Leave { again: true }, ClearEffect::Wipe(step)] if step.again));

    let effects = clearing.settle(
        ticket,
        StepEnded::Kept {
            subsystem: ClearSubsystem::BackgroundWriters,
            unstopped: BTreeSet::from([ClearWriterKind::Storage]),
            domains: Some(first_run()),
        },
    );
    let expected = HostError::ClearStayed(ClearLeftBehind { data: true, wakes: true, ..ClearLeftBehind::default() });
    assert_eq!(clearing.take_told(&effects), Some(expected), "earlier stayed wakes must not be lost");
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
        match core.data_clear.clear.press(w1, ClearLevel::Credentials, Running::default(), now).unwrap() {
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
        let forgotten = ForgottenOutcome {
            account: true,
            connectors: true,
            wallets: false,
            extensions: Box::new(ExtensionsLook::default()),
        };
        core.clear_effect(ClearDone::Step(ClearReceipt { ticket, ended: StepEnded::Forgotten(Box::new(forgotten)) }))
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
    use codepuppy_platform::system::log_files::LogPort;

    struct StuckLog {
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl LogPort for StuckLog {
        fn write(&self, _: &'static str, _: &str) {}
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

    let since = Instant::now();
    let generation = host.begin_clear(ClearLevel::Data, 150).unwrap();
    host.report_clear(generation, ClearSubsystem::EngineSidecars, true).unwrap();
    host.report_clear(generation, ClearSubsystem::PackageStore, true).unwrap();
    let phase = host.complete_clear(generation).unwrap();
    let elapsed = since.elapsed();
    assert!(elapsed < Duration::from_secs(2), "stuck log writer ignored clear deadline: {elapsed:?}");
    assert!(
        !matches!(phase, ClearPhase::Completed { .. }),
        "clear must not report Completed while log writer is stuck"
    );
}
