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
    clear: DataClear,
    around: Around,
}

impl Clearing {
    fn new() -> Self {
        let around = Around {
            writing: false,
            terminals: false,
            submitted: 0,
            now: MonotonicInstant::from_nanos(0),
            at: Instant::now(),
        };
        Self { clear: DataClear::default(), around }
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

    fn settle(&mut self, ticket: ClearTicket, ended: StepEnded) -> Vec<ClearEffect> {
        let mut effects = Vec::new();
        self.clear.settle(ClearReceipt { ticket, ended }, &self.around, &mut effects);
        effects
    }

    /// Everything came to rest and the wipe is queued, as the host's next work and beside nothing else.
    fn begin_wipe(&mut self, ticket: ClearTicket) {
        let effects = self.settle(ticket, StepEnded::Quiesced { quiet: true });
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

fn wiped() -> StepEnded {
    StepEnded::Wiped {
        credentials_gone: true,
        emptied: Emptied { files_gone: true, wallets_gone: true, wakes_gone: true, domains: first_run() },
    }
}

/// Whether the last of `effects` tells the window that pressed: `error`, or what the clear stopped at.
fn is_told(effects: &[ClearEffect], error: Option<&HostError>) -> bool {
    matches!(effects.last(), Some(ClearEffect::Tell(PRESSED_IN, told)) if told.as_ref() == error)
}

const NOT_STARTED: HostError = HostError::OperationRefused(codepuppy_ui::Message::SettingsClearNotStarted);
const INCOMPLETE: HostError = HostError::OperationRefused(codepuppy_ui::Message::SettingsClearIncomplete);

#[test]
fn a_save_on_its_way_is_waited_for_and_one_beside_the_wipe_is_wiped_too() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.around.writing = true;
    for _ in 0..3 {
        let effects = clearing.settle(ticket, StepEnded::Quiesced { quiet: true });
        assert!(matches!(&effects[..], [ClearEffect::Quiesce(step)] if step.pause == CLEAR_RECHECK));
    }
    clearing.around.writing = false;
    clearing.begin_wipe(ticket);

    // Still on its way as the wipe ends, then landed, then a terminal: each time all of it goes again.
    type Beside = fn(&mut Around);
    let beside: [Beside; 3] =
        [|around| around.writing = true, |around| around.submitted += 1, |around| around.terminals = true];
    for beside in beside {
        beside(&mut clearing.around);
        let effects = clearing.settle(ticket, wiped());
        assert!(
            matches!(&effects[..], [ClearEffect::Leave { again: true }, ClearEffect::Wipe(step)] if step.pause == CLEAR_RECHECK)
        );
        assert!(matches!(clearing.clear.phase(), ClearPhase::Wiping { .. }));
        (clearing.around.writing, clearing.around.terminals) = (false, false);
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
    let late = [StepEnded::Quiesced { quiet: true }, wiped(), StepEnded::Lost(Some(HostError::Interrupted))];
    for ended in late {
        assert!(clearing.settle(earlier, ended).is_empty());
        clearing.clear.wipe_queued(earlier, Some(9));
        assert_eq!(clearing.clear.phase(), &phase);
    }
    // The next one has lost nothing by it; once it ended, a second receipt of it is as late.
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
    assert!(effects.len() == 1 && is_told(&effects, Some(&HostError::Interrupted)), "nothing is removed");
    let stopped_at = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
    assert_eq!(clearing.aborted(), Some(&stopped_at));

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    let mut effects = clearing.settle(ticket, StepEnded::Lost(Some(HostError::Interrupted)));
    assert!(effects.len() == 2 && is_told(&effects, Some(&HostError::Interrupted)));
    let ClearEffect::WipeHere { leave, .. } = effects.remove(0) else { panic!("part of it may be gone already") };
    clearing.clear.finish(leave, Err(ClearAbortReason::WipeFailed)).unwrap();
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
    clearing.press();
}

#[test]
fn a_clear_gives_up_on_what_never_comes_to_rest() {
    let mut clearing = Clearing::new();
    for (quiet, writing, stopped_at) in [
        (false, false, ClearSubsystem::EngineSidecars),
        (false, true, ClearSubsystem::EngineSidecars),
        (true, true, ClearSubsystem::PackageStore),
    ] {
        let ticket = clearing.press();
        clearing.around.writing = writing;
        clearing.pass(CLEAR_WITHIN);
        let effects = clearing.settle(ticket, StepEnded::Quiesced { quiet });
        assert!(effects.len() == 1 && is_told(&effects, None), "nothing is removed");
        assert_eq!(clearing.aborted(), Some(&ClearAbortReason::SubsystemFailedToQuiesce(stopped_at)));
        assert_eq!(clearing.clear.failure(), NOT_STARTED);
    }

    // Beside the wipe something is started again and again: the windows show what is left, as not done.
    clearing.around.writing = false;
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    clearing.around.writing = true;
    clearing.pass(CLEAR_WITHIN);
    let effects = clearing.settle(ticket, wiped());
    assert!(matches!(&effects[..], [ClearEffect::Show { domains: Some(_), .. }, ClearEffect::Tell(..)]));
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
}

/// The data root is empty and the account could not say that a credential went: whoever asked hears what stayed.
#[test]
fn a_credential_that_may_be_left_behind_is_told_with_the_data_root_emptied() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    let emptied = Emptied { files_gone: true, wallets_gone: true, wakes_gone: true, domains: first_run() };
    let effects = clearing.settle(ticket, StepEnded::Wiped { credentials_gone: false, emptied });
    let stays = HostError::ClearStayed(ClearLeftBehind { credentials: true, ..ClearLeftBehind::default() });
    assert!(matches!(&effects[..], [ClearEffect::Show { domains: Some(_), .. }, ClearEffect::Tell(..)]));
    assert!(is_told(&effects, Some(&stays)));
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
}

/// Every stayed part of a data clear is named independently in one sentence, with no part hidden behind another
/// and no generic "not everything" fallback.
#[test]
fn a_data_clear_names_what_stayed_without_hiding_one_part_behind_another() {
    use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale};

    let zh = I18nCatalog::new(Locale::ZhCn);
    let en = I18nCatalog::new(Locale::EnUs);
    let mut clearing = Clearing::new();
    for files_gone in [false, true] {
        for credentials_gone in [false, true] {
            for wallets_gone in [false, true] {
                for wakes_gone in [false, true] {
                    let ticket = clearing.press();
                    clearing.begin_wipe(ticket);
                    let emptied = Emptied { files_gone, wallets_gone, wakes_gone, domains: first_run() };
                    let effects = clearing.settle(ticket, StepEnded::Wiped { credentials_gone, emptied });
                    let left = ClearLeftBehind {
                        data: !files_gone,
                        credentials: !credentials_gone,
                        connectors: false,
                        wallet: !wallets_gone,
                        wakes: !wakes_gone,
                    };
                    if left.is_empty() {
                        assert_eq!(clearing.aborted(), None);
                        assert_eq!(effects.len(), 1);
                        continue;
                    }
                    let expected_abort = if !left.data && !left.credentials && !left.wallet && left.wakes {
                        ClearAbortReason::WakesLeft
                    } else {
                        ClearAbortReason::WipeFailed
                    };
                    assert_eq!(
                        clearing.aborted(),
                        Some(&expected_abort),
                        "files={files_gone} cred={credentials_gone} wallets={wallets_gone} wakes={wakes_gone}"
                    );
                    let told = HostError::ClearStayed(left);
                    assert!(
                        is_told(&effects, Some(&told)),
                        "files={files_gone} cred={credentials_gone} wallets={wallets_gone} wakes={wakes_gone}"
                    );
                    let ChoiceLabel::Text(zh_words) = crate::bindings::status::failure_words(&told, &zh) else {
                        panic!("expected named stayed parts in zh for {left:?}");
                    };
                    let ChoiceLabel::Text(en_words) = crate::bindings::status::failure_words(&told, &en) else {
                        panic!("expected named stayed parts in en for {left:?}");
                    };
                    assert!(!zh_words.contains("剩下的内容"), "must name parts instead of generic copy: {zh_words}");
                    assert!(
                        !en_words.contains("Not everything"),
                        "must name parts instead of generic copy: {en_words}"
                    );
                    for (stayed, zh_part, en_part) in [
                        (left.data, "应用数据", "app data"),
                        (left.credentials, "登录凭证或密钥", "sign-ins or keys"),
                        (left.wallet, "钱包网页的登录信息", "wallet page sign-in"),
                        (left.wakes, "定时启动", "scheduled starts"),
                    ] {
                        assert_eq!(zh_words.contains(zh_part), stayed, "zh={zh_words} left={left:?}");
                        assert_eq!(en_words.contains(en_part), stayed, "en={en_words} left={left:?}");
                    }
                }
            }
        }
    }
}

/// What is left of the credentials is named, every stayed part listed independently (account, connectors, wallet
/// pages); the packages are shown as they are now either way.
#[test]
fn a_clear_of_the_credentials_names_what_stays() {
    let mut clearing = Clearing::new();
    for account in [false, true] {
        for connectors in [false, true] {
            for wallets in [false, true] {
                let ticket = clearing.press_for(ClearLevel::Credentials);
                let effects = clearing.settle(ticket, StepEnded::Quiesced { quiet: true });
                assert!(matches!(&effects[..], [ClearEffect::Wipe(_)]), "no window forgets anything it shows");
                let forgotten = Forgotten { account, connectors, wallets, extensions: ExtensionsLook::default() };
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
                    assert!(effects.len() == 3 && is_told(&effects, Some(&stays)), "left={left:?}");
                    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
                }
            }
        }
    }
}

/// Something runs again as the wipe begins. The first time nothing was removed, and the windows go on with what
/// they had; once the data root was emptied they show what is left.
#[test]
fn a_wipe_that_finds_something_running_removes_nothing_and_can_be_repeated() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    let effects = clearing.settle(ticket, StepEnded::Kept { subsystem: ClearSubsystem::EngineSidecars, domains: None });
    assert!(matches!(&effects[..], [ClearEffect::Return, ClearEffect::Tell(..)]) && is_told(&effects, None));
    let stopped_at = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
    assert_eq!((clearing.aborted(), clearing.clear.failure()), (Some(&stopped_at), NOT_STARTED));

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    clearing.around.submitted += 1;
    let effects = clearing.settle(ticket, wiped());
    assert!(matches!(&effects[..], [ClearEffect::Leave { again: true }, ClearEffect::Wipe(step)] if step.again));
    let effects = clearing
        .settle(ticket, StepEnded::Kept { subsystem: ClearSubsystem::BackgroundWriters, domains: Some(first_run()) });
    assert!(matches!(&effects[..], [ClearEffect::Show { domains: Some(_), .. }, ClearEffect::Tell(..)]));
    assert_eq!((clearing.aborted(), clearing.clear.failure()), (Some(&ClearAbortReason::WipeFailed), INCOMPLETE));

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    assert!(matches!(&clearing.settle(ticket, wiped())[..], [ClearEffect::Show { .. }]));
    assert!(matches!(clearing.clear.phase(), ClearPhase::Completed { .. }));
}

/// What a window keeps is in as many places as there are use cases; a data clear forgets all of it.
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

    // Nothing is removed after all.
    state.return_after_data_clear(left, false);
    let parts = &state.parts;
    assert!(parts.models().form().is_some() && !parts.extensions().import_input().is_empty());
    assert_eq!((parts.workspace().typed(), parts.conversation().attachment_input()), ("/project", "/project/a.png"));
    let written = parts.automation().new_automation().map(|new| new.sentence.as_str());
    assert_eq!((parts.conversation().chat_search(), written), (Some("定价"), Some("summarise")));
}
