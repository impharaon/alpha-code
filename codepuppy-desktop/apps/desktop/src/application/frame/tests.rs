//! What a frame draws and what it costs: which windows a change reaches, and how much of a history a
//! frame reads.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use codepuppy_contracts::entities::{
    CanonicalToolId, PartId, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin,
};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::ports::{ClockPort, ManualClock, MonotonicInstant};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_session::timeline::{
    EventSeq, HistoryExecution, HistoryMessage, HistoryPart, MessageFacts, MessageRole, PartPayload, ReasoningPart,
    Span, TextPart, TimelineEvent, TurnPhase,
};
use codepuppy_session::tool_display::{CallFacts, ReportedToolCall, ToolCallStatus};
use codepuppy_session::{ChatListing, ListedChat};
use codepuppy_ui::components::{ComposerSurface, Markdown, QuestionBubble, StepDetail, TurnStep};
use codepuppy_ui::frame::{NARROW_WINDOW, TITLE_KEY, TITLE_STATUS_KEY, TITLE_WITHIN_KEY};
use codepuppy_ui::host::Runtime;
use feature_conversation::{ATTACHMENT_INPUT, COMPOSER, VIEWPORT_ROWS};
use feature_settings::GeneralToggle;

use super::*;
use crate::composition::HostEnvironment;

const GENERATION: EngineGeneration = EngineGeneration::new(1);

/// The first moment of a minute.
const NOW: i64 = 1_800_000_000_000;

/// A host without an engine, on a data root of its own. Its clock stands still: the ages of the chats are drawn
/// in every window as a minute passes.
fn host(name: &str) -> DesktopHost {
    host_at(name, &Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(NOW))))
}

fn host_at<C: ClockPort + 'static>(name: &str, clock: &Arc<C>) -> DesktopHost {
    let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
    let root = std::env::temp_dir().join(format!("cp-frame-{name}-{started}"));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
    let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let mut environment = HostEnvironment::system(|_| None);
    environment.clock = Arc::<C>::clone(clock);
    composition.desktop_host(crate::bootstrap::launch_config(None).unwrap(), environment)
}

fn session(id: &str) -> SessionId {
    SessionId::new(id).unwrap()
}

/// A window whose conversation page shows the chat `id`.
fn window_on(host: &DesktopHost, id: &str) -> WindowId {
    window_in(host, std::env::temp_dir().to_string_lossy().trim_end_matches('/'), id)
}

/// [`window_on`] of a chat that works in `folder`.
fn window_in(host: &DesktopHost, folder: &str, id: &str) -> WindowId {
    let window = host.open_window_in(CanonicalDirectory::new(folder).unwrap()).window();
    host.set_surface(window, Surface::Conversation);
    host.open_chat_session(window, Some(session(id))).unwrap();
    window
}

fn draw(host: &DesktopHost, window: WindowId) -> Node {
    let Frame::Open(frame) = host.present(window, Env::new(false, 1.0), 1280.0) else { panic!("the window is open") };
    frame.places[&Place::Page].clone()
}

/// Draws `windows` until none of them has anything new to show, nor will have by what a first frame has read.
fn settle(host: &DesktopHost, windows: &[WindowId]) {
    let draw_all = || windows.iter().for_each(|window| drop(draw(host, *window)));
    draw_all();
    for _ in 0..2 {
        host.run_due_work();
        host.flush_background();
        draw_all();
    }
    assert_eq!(host.pending_background_jobs(), 0, "nothing is on its way");
    assert_eq!(stale(host, windows), vec![false; windows.len()], "nothing is left to draw");
}

fn stale(host: &DesktopHost, windows: &[WindowId]) -> Vec<bool> {
    windows.iter().map(|window| host.is_stale(*window)).collect()
}

fn text(id: &str, text: &str) -> HistoryPart {
    let payload = PartPayload::Text(TextPart { text: text.to_owned() });
    HistoryPart { id: PartId::new(id).unwrap(), payload }
}

/// Message `number` of a chat: one part of 128 bytes, asked and answered in turn.
fn message(number: usize) -> HistoryMessage {
    HistoryMessage {
        id: MessageId::new(format!("msg_{number:06}")).unwrap(),
        role: if number.is_multiple_of(2) { MessageRole::User } else { MessageRole::Assistant },
        turn_id: None,
        facts: MessageFacts::default(),
        parts: vec![text(&format!("prt_{number:06}"), &format!("{number:0128}"))],
    }
}

fn history(seq: u64, messages: Vec<HistoryMessage>) -> HistorySnapshot {
    HistorySnapshot {
        generation: GENERATION,
        seq: EventSeq::new(seq),
        messages,
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    }
}

fn live(host: &DesktopHost, id: &str, seq: u64, event: TimelineEvent) {
    let event = LiveEvent { generation: GENERATION, seq: EventSeq::new(seq), event };
    assert_eq!(host.session_live_event(session(id), event), LiveOutcome::Applied);
}

/// The answer `number` goes on.
fn grows(number: usize) -> TimelineEvent {
    TimelineEvent::TextDelta {
        message_id: MessageId::new(format!("msg_{number:06}")).unwrap(),
        part_id: PartId::new(format!("prt_{number:06}")).unwrap(),
        delta: String::from("接着说"),
    }
}

fn shell_call(message: usize, call: &str) -> TimelineEvent {
    TimelineEvent::PartUpserted {
        message_id: MessageId::new(format!("msg_{message:06}")).unwrap(),
        part_id: PartId::new(call).unwrap(),
        part: PartPayload::ToolCall(ReportedToolCall {
            canonical_id: CanonicalToolId::new("builtin:opencode:shell").unwrap(),
            origin: ToolOrigin::Builtin,
            claimed_authority: ToolAuthority::NotAsserted,
            location: ToolLocation::Local,
            risk: RiskClassification::Mid,
            status: ToolCallStatus::Completed,
            title: String::from("运行命令"),
            summary: String::from("bun test"),
            facts: CallFacts::default(),
        }),
    }
}

/// How many messages and parts of `id` were looked at so far.
fn visits(host: &DesktopHost, id: &str) -> u64 {
    host.core.borrow().conversation.snapshot().timeline(&session(id)).unwrap().visits()
}

/// The rows of the page of `window` with their text: what the frame copied.
fn copied(host: &DesktopHost, window: WindowId) -> usize {
    let core = host.core.borrow();
    core.conversation_props(window, core.windows.get(&window).unwrap()).timeline.len()
}

// ── which windows a change reaches ──────────────────────────────────────────────────────────────

/// Something done in one window, by what it is.
type Act = (&'static str, fn(&DesktopHost, WindowId));

fn composing(typed: &str) -> Ime {
    Ime::Preedit(typed.to_owned(), None, Vec::new())
}

/// What a window looks like, is scrolled to and has typed in it is its own: another window that shows the
/// same chat is not drawn for it, and nothing is read for it.
#[test]
fn what_one_window_alone_shows_is_drawn_in_no_other() {
    let acts: [Act; 18] = [
        ("look", |host, window| host.run_command(window, Command::ThemeToggle).unwrap()),
        ("scroll", |host, window| host.scroll_conversation(window, TimelineScroll::Around(0)).unwrap()),
        ("scroll back", |host, window| host.scroll_conversation(window, TimelineScroll::Latest).unwrap()),
        ("compose", |host, window| assert!(host.handle_ime(window, &composing("ni"), Some(COMPOSER)))),
        ("compose and take", |host, window| {
            assert!(host.handle_ime(window, &Ime::Commit(String::from("你好")), Some(COMPOSER)));
        }),
        ("erase", |host, window| host.models_action(window, ModelsAction::DeleteBackward).unwrap()),
        ("edit", |host, window| {
            host.conversation_action(window, ConversationAction::EditDraft(String::from("改过"))).unwrap();
        }),
        ("a path", |host, window| {
            assert!(host.handle_ime(window, &Ime::Commit(String::from("/a.md")), Some(ATTACHMENT_INPUT)));
        }),
        ("fold", |host, window| {
            let card = PartId::new("call_1").unwrap();
            host.conversation_action(window, ConversationAction::ToggleToolCard(card)).unwrap();
        }),
        ("the tiers", |host, window| host.conversation_action(window, ConversationAction::ToggleTiers).unwrap()),
        ("a tier", |host, window| {
            let tier = codepuppy_contracts::permissions::PermissionTier::ReadOnly;
            host.conversation_action(window, ConversationAction::SelectTier(tier)).unwrap();
        }),
        ("past chats", |host, window| host.conversation_action(window, ConversationAction::ToggleChats).unwrap()),
        ("a refused press", |host, window| host.record_intent_result(window, Err(HostError::NoWorkspace))),
        ("another page", |host, window| host.set_surface(window, Surface::Models)),
        ("the models", |host, window| host.models_action(window, ModelsAction::TogglePicker).unwrap()),
        ("no more of them", |host, window| host.models_action(window, ModelsAction::TogglePicker).unwrap()),
        ("the settings", |host, window| host.set_surface(window, Surface::Settings)),
        ("the chat again", |host, window| host.set_surface(window, Surface::Conversation)),
    ];
    let host = host("own");
    let (mine, other) = (window_on(&host, "ses_1"), window_on(&host, "ses_1"));
    host.session_history(session("ses_1"), history(1, (0..60).map(message).collect())).unwrap();
    live(&host, "ses_1", 2, shell_call(59, "call_1"));
    settle(&host, &[mine, other]);
    for (what, act) in acts {
        let before = draw(&host, other);
        act(&host, mine);
        assert_eq!(stale(&host, &[mine, other]), [true, false], "{what}");
        let read = visits(&host, "ses_1");
        // As each window does with every poll, and when what it handed on is done.
        host.run_due_work();
        host.flush_background();
        assert!(!host.is_stale(other), "{what}: a poll changes nothing of that");
        assert_eq!(visits(&host, "ses_1"), read, "{what}: a window that is not drawn reads nothing");
        assert_eq!(draw(&host, other), before, "{what}: it shows what it showed");
        draw(&host, mine);
        assert_eq!(stale(&host, &[mine, other]), [false, false], "{what}");
    }
}

/// The sidebar says how long ago each chat was: a poll in the next minute draws every window again, and none
/// before that does.
#[test]
fn the_next_minute_is_drawn_in_every_window_and_no_moment_before_it() {
    let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(NOW)));
    let host = host_at("minute", &clock);
    let all = [window_on(&host, "ses_1"), window_on(&host, "ses_2")];
    settle(&host, &all);
    clock.advance_millis(59_999);
    host.run_due_work();
    assert_eq!(stale(&host, &all), [false, false]);
    clock.advance_millis(1);
    host.run_due_work();
    assert_eq!(stale(&host, &all), [true, true]);
}

/// The settings are every window's, and a chat is that of the windows that show it, whatever page they are on.
#[test]
fn a_shared_change_is_drawn_in_every_window_that_shows_it() {
    let host = host("shared");
    let (one, two, elsewhere) = (window_on(&host, "ses_1"), window_on(&host, "ses_1"), window_on(&host, "ses_2"));
    let fresh = host.open_window(Surface::Models).window();
    let all = [one, two, elsewhere, fresh];
    host.session_history(session("ses_1"), history(1, (0..60).map(message).collect())).unwrap();
    host.session_history(session("ses_2"), history(1, (0..2).map(message).collect())).unwrap();
    settle(&host, &all);

    live(&host, "ses_1", 2, grows(59));
    assert_eq!(stale(&host, &all), [true, true, false, false], "a chat goes on where it is shown");
    for window in [one, two] {
        assert!(format!("{:?}", draw(&host, window)).contains("接着说"));
    }
    assert_eq!(stale(&host, &all), [false; 4]);

    // On another page of its own the window still follows the chat it composes in.
    host.set_surface(two, Surface::Models);
    settle(&host, &all);
    live(&host, "ses_1", 3, TimelineEvent::ExecutionStarted { turn_id: None });
    assert_eq!(stale(&host, &all), [true, true, false, false]);
    host.session_history(session("ses_2"), history(5, (0..3).map(message).collect())).unwrap();
    assert_eq!(stale(&host, &all), [true, true, true, false], "a history that arrives is news of its chat");
    settle(&host, &all);

    // A window that goes to a chat shows what became of it meanwhile.
    live(&host, "ses_1", 6, grows(59));
    settle(&host, &all);
    host.open_chat_session(elsewhere, Some(session("ses_1"))).unwrap();
    assert!(host.is_stale(elsewhere));
    assert!(format!("{:?}", draw(&host, elsewhere)).contains("接着说接着说"));
    settle(&host, &all);

    let shared: [Act; 3] = [
        ("a scheme", |host, window| {
            host.settings_action(window, SettingsAction::SetTheme(ThemeChoice::Dark)).unwrap();
            host.flush_background();
        }),
        ("the stream breaks", |host, _| host.session_stream_disconnected()),
        ("it is back", |host, _| host.session_stream_reconnected(GENERATION)),
    ];
    host.settings_action(one, SettingsAction::SetGeneral(GeneralToggle::ReleaseNotes, false)).unwrap();
    host.flush_background();
    assert_eq!(stale(&host, &all), [true; 4], "a preference");
    settle(&host, &all);
    for (what, act) in shared {
        act(&host, one);
        assert_eq!(stale(&host, &all), [true; 4], "{what}");
        settle(&host, &all);
    }
}

/// The sidebar of every window names the chats of all folders. It is drawn again when one of them gets its name, by
/// the stream or by its history, and not for every word that is said in it.
#[test]
fn a_chat_that_gets_its_name_is_named_in_every_window_that_lists_it() {
    let host = host("named");
    let (chat, beside) = (window_on(&host, "ses_1"), window_in(&host, "/usr", "ses_2"));
    // The engine keeps both, and has no name for either.
    let kept = |window, id| ListedChat {
        session: session(id),
        title: None,
        updated_ms: 1,
        directory: host.chat(window).unwrap().directory,
        project: None,
    };
    let listing = ChatListing { chats: vec![kept(chat, "ses_1"), kept(beside, "ses_2")], ..ChatListing::default() };
    host.core.borrow_mut().chats_heard(listing);
    host.session_history(session("ses_2"), history(1, (0..2).map(message).collect())).unwrap();
    host.session_history(session("ses_1"), history(1, Vec::new())).unwrap();
    settle(&host, &[chat, beside]);
    let lists = |name: &str| {
        let Frame::Open(frame) = host.present(beside, Env::new(false, 1.0), 1280.0) else { panic!("it is open") };
        format!("{:?}", frame.places[&Place::Sidebar]).contains(name)
    };

    let asked = |text: &str| TimelineEvent::PartUpserted {
        message_id: MessageId::new("msg_000000").unwrap(),
        part_id: PartId::new("prt_000000").unwrap(),
        part: PartPayload::Text(TextPart { text: text.to_owned() }),
    };
    let user = TimelineEvent::MessageStarted {
        message_id: MessageId::new("msg_000000").unwrap(),
        role: MessageRole::User,
        turn_id: None,
    };
    live(&host, "ses_1", 2, user);
    live(&host, "ses_1", 3, asked("周报怎么写"));
    assert_eq!(stale(&host, &[chat, beside]), [true, true], "it has a name now");
    assert!(lists("周报怎么写"));
    settle(&host, &[chat, beside]);

    host.session_history(session("ses_1"), history(9, vec![message(0), message(1)])).unwrap();
    assert_eq!(stale(&host, &[chat, beside]), [true, true], "the history has another first word");
    assert!(lists(&said(0)[..40]));
    settle(&host, &[chat, beside]);
    live(&host, "ses_1", 10, grows(1));
    assert_eq!(stale(&host, &[chat, beside]), [true, false], "its answer goes on where it is shown");
}

/// What a frame draws and what the window remembers of it are of one revision of the settings, however soon the
/// next one is saved: a press is taken for what was drawn. Every page is drawn by the one read of the frame.
#[test]
fn a_frame_reads_the_settings_once_whatever_page_it_draws() {
    let host = host("one-read");
    let window = window_on(&host, "ses_1");
    host.session_history(session("ses_1"), history(1, (0..4).map(message).collect())).unwrap();
    host.show_column(window, codepuppy_ui::Column::Rail, true);
    settle(&host, &[window]);
    let followup = |page: &Node| format!("{:?}", page.find("settings/followup").unwrap());
    host.set_surface(window, Surface::Settings);
    let queued = followup(&draw(&host, window));

    for surface in Surface::ALL {
        host.set_surface(window, surface);
        let (reads, store) = (Arc::new(AtomicUsize::new(0)), host.settings_service());
        let counted = Arc::clone(&reads);
        host.core.borrow().settings.after_each_read(move || {
            // Somebody saves right behind it.
            let read = counted.fetch_add(1, Ordering::SeqCst);
            let next = if read.is_multiple_of(2) { PromptDelivery::Steer } else { PromptDelivery::Queue };
            settings_binding::apply(&store, None, &SettingsAction::SetFollowup(next));
        });
        let page = draw(&host, window);
        host.core.borrow().settings.after_each_read(|| {});
        let remembered = host.presented(window).unwrap();
        if surface == Surface::Settings {
            assert_eq!(followup(&page) == queued, remembered.followup == PromptDelivery::Queue, "drawn as remembered");
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1, "{surface:?}: read by the frame and by nothing it draws");
        settings_binding::apply(&host.settings_service(), None, &SettingsAction::SetFollowup(PromptDelivery::Queue));
    }
}

/// A clock on a wall in Berlin, which was put back an hour on the 25th of October 2026.
struct Berlin(ManualClock);

impl ClockPort for Berlin {
    fn now_utc(&self) -> UtcTimestamp {
        self.0.now_utc()
    }

    fn monotonic(&self) -> MonotonicInstant {
        self.0.monotonic()
    }

    fn local_offset_seconds(&self, at: UtcTimestamp) -> i32 {
        if at.epoch_millis() < 1_792_890_000_000 { 7200 } else { 3600 }
    }
}

/// A question of the summer is looked at in winter: both were asked at 08:00 UTC, and the clock on the wall did not
/// show the same then.
#[test]
fn a_turn_says_the_time_the_clock_on_the_wall_showed_on_its_day() {
    const JULY: i64 = 1_784_102_400_000;
    let winter = UtcTimestamp::from_epoch_millis(NOW);
    let host = host_at("berlin", &Arc::new(Berlin(ManualClock::starting_at(winter))));
    let window = window_on(&host, "ses_1");
    let asked = |number: usize, at: i64| {
        let facts = MessageFacts { time: Span::begun(UtcTimestamp::from_epoch_millis(at)), ..MessageFacts::default() };
        HistoryMessage { facts, ..message(number) }
    };
    host.session_history(session("ses_1"), history(1, vec![asked(0, JULY), asked(2, NOW)])).unwrap();
    settle(&host, &[window]);
    let drawn = host.presented(window).unwrap();
    let page = drawn.page.as_ref().and_then(PresentedPage::conversation).unwrap();
    let hours: Vec<Option<&str>> = page.turns.values().map(|turn| turn.hour.as_deref()).collect();
    assert_eq!(hours, [Some("10:00"), Some("09:00")]);
}

// ── what goes on by the second ──────────────────────────────────────────────────────────────────

/// A real window on the chat `id`, `width` points wide, at `now`.
fn seen(host: &DesktopHost, id: &str, width: f32, now: UtcTimestamp) -> Runtime<WindowShell> {
    let folder = CanonicalDirectory::new(std::env::temp_dir().to_string_lossy().trim_end_matches('/')).unwrap();
    let shell = host.open_window_in(folder);
    let window = shell.window();
    host.set_surface(window, Surface::Conversation);
    host.open_chat_session(window, Some(session(id))).unwrap();
    let mut rt = shell.headless((width, 800.0), Env::new(false, 1.0));
    // Its check of what only paints draws a window once more.
    rt.check_live_only(false);
    rt.set_wall_time(UNIX_EPOCH + Duration::from_millis(now.epoch_millis().unsigned_abs()));
    rt.frame(0.0);
    rt
}

/// What is written under `key`.
fn words(rt: &Runtime<WindowShell>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key) && !info.exiting).and_then(|info| info.text)
}

/// Seconds until `rt` is woken for its clock.
fn wakes(rt: &Runtime<WindowShell>) -> Option<f64> {
    rt.wake_deadline().map(|at| ((at - rt.clock) * 1000.0).round() / 1000.0)
}

const STATUS_CLOCK: &str = "app/title-status:clock";
/// A moment that is not the beginning of a second.
const HALFWAY: i64 = 1_768_435_200_400;

/// Finding ⑦ of 2026-12-24: every window was drawn again when a thing changed in one. The seconds of a turn that
/// runs pass in the two windows that show it: neither is drawn for them, nothing of the chat is read, and a window
/// on another chat is not even woken.
#[test]
fn the_seconds_of_a_turn_pass_without_a_window_being_drawn_for_them() {
    let host = host("seconds");
    let now = UtcTimestamp::from_epoch_millis(HALFWAY);
    host.session_history(session("ses_1"), history(1, vec![message(0)])).unwrap();
    host.session_history(session("ses_2"), history(1, vec![message(0), message(1)])).unwrap();
    live(&host, "ses_1", 2, TimelineEvent::ExecutionStarted { turn_id: None });
    let since = now.checked_add_millis(-44_400).unwrap();
    live(&host, "ses_1", 3, TimelineEvent::PhaseChanged { phase: TurnPhase::UsesTool, since });
    let mut call = shell_call(1, "call_1");
    if let TimelineEvent::PartUpserted { part: PartPayload::ToolCall(call), .. } = &mut call {
        call.status = ToolCallStatus::Running;
        call.facts.time = Span::begun(since);
    }
    live(&host, "ses_1", 4, call);

    let mut windows = ["ses_1", "ses_1", "ses_2"].map(|id| seen(&host, id, 1280.0, now));
    let ids = windows.each_ref().map(|rt| rt.state.window());
    let turn_all = |windows: &mut [Runtime<WindowShell>], seconds| {
        for rt in windows {
            rt.frame(seconds);
        }
    };
    for _ in 0..3 {
        host.run_due_work();
        host.flush_background();
        turn_all(&mut windows, 0.0);
    }
    assert_eq!(stale(&host, &ids), [false; 3], "nothing is left to draw");
    let call_clock = "conversation/item-call_1:clock";
    let clocks = |windows: &[Runtime<WindowShell>; 3]| {
        windows.each_ref().map(|rt| [STATUS_CLOCK, call_clock].map(|key| words(rt, key)))
    };
    let both = |seconds: i64| {
        let call = format!("已等 {}:{:02}", seconds / 60, seconds % 60);
        [I18nCatalog::new(Locale::ZhCn).duration(seconds * 1000), call].map(Some)
    };
    let none = || [None, None];
    assert_eq!(both(44), ["44 秒", "已等 0:44"].map(|words| Some(words.to_owned())));
    assert_eq!(clocks(&windows), [both(44), both(44), none()]);
    let next = Some(0.6);
    assert_eq!(windows.each_ref().map(wakes), [next, next, None], "nothing goes on in the third");

    let spent = |windows: &[Runtime<WindowShell>; 3]| {
        (windows.each_ref().map(|rt| rt.stats.commits), visits(&host, "ses_1"), visits(&host, "ses_2"))
    };
    let before = spent(&windows);
    for second in 45..62 {
        turn_all(&mut windows, 1.0);
        assert_eq!(clocks(&windows), [both(second), both(second), none()]);
    }
    assert_eq!(spent(&windows), before, "no window was drawn and no message read");
    assert_eq!(stale(&host, &ids), [false; 3]);

    // One of them is hidden: it is not woken, and right when it is seen again.
    windows[1].set_live_visible(false);
    turn_all(&mut windows, 1.0);
    assert_eq!(windows.each_ref().map(wakes), [next, None, None]);
    turn_all(&mut windows, 8.0);
    windows[1].set_live_visible(true);
    turn_all(&mut windows, 0.0);
    assert_eq!(clocks(&windows), [both(70), both(70), none()]);

    // The turn is over: there is nothing to say in the title, and nobody is woken.
    live(&host, "ses_1", 5, TimelineEvent::ExecutionIdle);
    for _ in 0..2 {
        turn_all(&mut windows, 0.0);
    }
    assert_eq!(windows.each_ref().map(|rt| words(rt, STATUS_CLOCK)), [None, None, None]);
    assert_eq!(windows.each_ref().map(wakes), [None; 3]);
}

/// What stands in the title bar of `rt`: what the chat is in, its name, and what it is at.
fn title(rt: &Runtime<WindowShell>) -> [Option<String>; 3] {
    let heard = rt.elements().into_iter().find(|info| info.key.as_deref() == Some(TITLE_STATUS_KEY) && !info.exiting);
    let status = heard.and_then(|info| info.label.or(info.accessible_name));
    [words(rt, TITLE_WITHIN_KEY), words(rt, TITLE_KEY), status]
}

/// The title of a chat says the folder it is in, its name, and while it runs what it is at; that it waits for the
/// user goes before everything else. A window that is too narrow for it keeps the names.
#[test]
fn the_title_bar_says_where_a_chat_is_and_what_it_is_at() {
    let host = host("title");
    let now = UtcTimestamp::from_epoch_millis(HALFWAY);
    let mut asked = message(0);
    asked.parts = vec![text("prt_000000", "看看周报文件夹")];
    host.session_history(session("ses_1"), history(1, vec![asked])).unwrap();
    let mut windows = [NARROW_WINDOW, NARROW_WINDOW + 1.0].map(|width| seen(&host, "ses_1", width, now));
    let folder = std::env::temp_dir().file_name().unwrap().to_string_lossy().into_owned();
    let mut says = |status: Option<&str>| {
        host.flush_background();
        for (rt, status) in windows.iter_mut().zip([None, status]) {
            rt.frame(0.0);
            rt.frame(0.0);
            let name = String::from("看看周报文件夹");
            assert_eq!(title(rt), [Some(folder.clone()), Some(name), status.map(String::from)]);
        }
        windows.each_ref().map(|rt| wakes(rt).is_some())
    };
    says(None);
    live(&host, "ses_1", 2, TimelineEvent::ExecutionStarted { turn_id: None });
    assert_eq!(says(Some("正在生成")), [false, false], "nobody said since when");
    live(&host, "ses_1", 3, TimelineEvent::PhaseChanged { phase: TurnPhase::AwaitsReply, since: now });
    assert_eq!(says(Some("等待回复")), [false, true], "what is not shown has no clock");
    live(&host, "ses_1", 4, TimelineEvent::ExecutionIdle);
    assert_eq!(says(None), [false, false]);

    // A new chat is in no folder yet, and not at anything.
    let [mut rt, _] = windows;
    host.open_chat_session(rt.state.window(), None).unwrap();
    rt.frame(0.0);
    rt.frame(0.0);
    assert_eq!(title(&rt), [None, Some(String::from("对话")), None]);
}

// ── the rows in view ────────────────────────────────────────────────────────────────────────────

/// The rows the page of `window` has: the place of the first among how many.
fn place(host: &DesktopHost, window: WindowId) -> (usize, usize) {
    let core = host.core.borrow();
    let page = core.conversation_props(window, core.windows.get(&window).unwrap());
    (page.first_row, page.total_rows)
}

/// What the turns on `page` say in the order they are drawn: the questions, what was done and the answers.
fn turns(page: &Node) -> Vec<String> {
    if let Ok(question) = <&QuestionBubble>::try_from(page) {
        return vec![question.text.clone()];
    }
    if let Ok(answer) = <&Markdown>::try_from(page) {
        return vec![answer.text.clone()];
    }
    if let Ok(step) = <&TurnStep>::try_from(page) {
        let thought = step.detail.iter().find_map(|detail| match detail {
            StepDetail::Thought(thought) => Some(thought.clone()),
            _ => None,
        });
        return step.object.clone().or(thought).into_iter().collect();
    }
    page.children().iter().flat_map(turns).collect()
}

/// What message `number` says.
fn said(number: usize) -> String {
    format!("{number:0128}")
}

/// Somebody reads an older part of a chat and writes there while the chat goes on, gets the history before
/// it and loses messages: the turns on the page, the open card and the composition stay as they are.
#[test]
fn the_rows_in_view_stay_while_the_chat_goes_on_around_them() {
    let host = host("around");
    let (reader, follower) = (window_on(&host, "ses_1"), window_on(&host, "ses_1"));
    host.session_history(session("ses_1"), history(1, (100..400).map(message).collect())).unwrap();
    live(&host, "ses_1", 2, shell_call(361, "call_1"));
    settle(&host, &[reader, follower]);
    assert_eq!(place(&host, reader), (236, 301), "from the question of the row that is 64 from the end");
    host.scroll_conversation(reader, TimelineScroll::Around(0)).unwrap();
    let card = PartId::new("call_1").unwrap();
    host.conversation_action(reader, ConversationAction::ToggleToolCard(card)).unwrap();
    assert!(host.handle_ime(reader, &Ime::Commit(String::from("再看")), Some(COMPOSER)));
    assert!(host.handle_ime(reader, &composing("yi xia"), Some(COMPOSER)));

    // Around message 336, which is first in view: the messages 312 to 375 and the call of 361.
    let in_view: Vec<String> =
        (312..=360).map(said).chain([String::from("bun test")]).chain((361..=375).map(said)).collect();
    let is_open = |page: &Node| page.component::<TurnStep>("conversation/item-call_1").unwrap().is_open;
    let unchanged = || {
        let page = draw(&host, reader);
        assert_eq!(turns(&page), in_view);
        assert_eq!(is_open(&page), Some(true), "its card stays open");
        let composer = page.component::<ComposerSurface>(COMPOSER).unwrap();
        assert_eq!((composer.value.as_str(), composer.preedit.as_deref()), ("再看", Some("yi xia")));
    };
    unchanged();
    assert_eq!(place(&host, reader), (212, 301));

    // The answer grows and the next ones come: the reader stays, the other window follows them.
    let mut seq = 2;
    for number in 400..410 {
        for _ in 0..3 {
            seq += 1;
            live(&host, "ses_1", seq, grows(number));
        }
        assert_eq!(stale(&host, &[reader, follower]), [true, true]);
        unchanged();
        let total = 301 + number - 399;
        assert_eq!(place(&host, reader), (212, total), "{number}");
        assert_eq!(turns(&draw(&host, follower)).last().unwrap(), "接着说接着说接着说");
        assert!((VIEWPORT_ROWS..=VIEWPORT_ROWS + 1).contains(&(total - place(&host, follower).0)), "{number}");
        assert_eq!(host.conversation_action(follower, ConversationAction::ToggleTiers), Ok(()));
    }
    assert_eq!(is_open(&draw(&host, follower)), Some(false), "the card is open where it was opened");

    // The history before it arrives. What was reported since stays after it.
    host.session_history(session("ses_1"), history(1, (40..400).map(message).collect())).unwrap();
    unchanged();
    assert_eq!(place(&host, reader), (212 + 60, 371), "the rows have a new place");

    // A message above goes, then the one the window is held by: it shows the end again.
    let removed = |number: usize| TimelineEvent::MessageRemoved { message_id: message(number).id };
    live(&host, "ses_1", seq + 1, removed(50));
    unchanged();
    assert_eq!(place(&host, reader), (212 + 59, 370));
    live(&host, "ses_1", seq + 2, removed(336));
    assert_eq!(turns(&draw(&host, reader)).last().unwrap(), "接着说接着说接着说");
    assert_eq!(place(&host, reader), place(&host, follower));
}

/// A chat that begins with an answer, of `(reasoning, text)` in each of them.
fn thinking(messages: std::ops::Range<usize>) -> Vec<HistoryMessage> {
    let think = |number| HistoryPart {
        id: PartId::new(format!("thk_{number:06}")).unwrap(),
        payload: PartPayload::Reasoning(ReasoningPart { summary: format!("想 {number}"), ..ReasoningPart::default() }),
    };
    let with_thoughts = |number| {
        let said = message(number);
        let thought = (said.role == MessageRole::Assistant).then(|| think(number));
        HistoryMessage { parts: thought.into_iter().chain(said.parts).collect(), ..said }
    };
    messages.map(with_thoughts).collect()
}

/// What the model thinks has a row beside what it says, in every chat: no setting takes it away, as in the
/// released client.
#[test]
fn what_the_model_thinks_is_a_row_of_the_chat_whatever_is_stored() {
    let host = host("reasoning");
    let window = window_on(&host, "ses_1");
    host.session_history(session("ses_1"), history(1, thinking(1..201))).unwrap();
    let general = host.settings_snapshot().ui.unwrap().value.general;
    assert!(!general.show_reasoning_summaries, "as it is stored on a new computer");
    let with_thoughts = |number: usize| {
        let thought = (!number.is_multiple_of(2)).then(|| format!("想 {number}"));
        thought.into_iter().chain([said(number)])
    };
    let page = || (place(&host, window), turns(&draw(&host, window)));
    // Of three rows for two messages the one that is 64 from the end is a question.
    assert_eq!(page(), ((236, 300), (158..=200).flat_map(with_thoughts).collect()));
    let scroll = || host.scroll_conversation(window, TimelineScroll::Around(0)).unwrap();
    scroll();
    assert_eq!(page(), ((212, 300), (142..=185).flat_map(with_thoughts).collect()), "around message 158");
    // The first row of the chat is a thought.
    while place(&host, window).0 > 0 {
        scroll();
    }
    scroll();
    assert_eq!(page(), ((0, 300), (1..=43).flat_map(with_thoughts).collect()));
}

// ── what a frame reads of a history ─────────────────────────────────────────────────────────────

/// What was looked at in a chat of `messages` messages, and how many rows a frame copied.
#[derive(Debug)]
struct Costs {
    messages: usize,
    /// The history arrives and is put in order.
    first_index: u64,
    /// The first frame of it.
    first_frame: u64,
    /// The answer in view goes on, and the frame after that.
    refresh: u64,
    /// The same for an answer that is far above the rows in view.
    elsewhere: u64,
    /// A window whose kept position is a message in the middle is drawn there.
    jump: u64,
    /// The past chats are searched.
    search: u64,
    copied: usize,
}

fn costs(messages: usize) -> Costs {
    let host = host(&format!("costs-{messages}"));
    let (window, reader) = (window_on(&host, "ses_1"), window_on(&host, "ses_1"));
    let spent = |act: &dyn Fn()| {
        let before = visits(&host, "ses_1");
        act();
        visits(&host, "ses_1") - before
    };
    let arrives = |seq, count| {
        host.session_history(session("ses_1"), history(seq, (0..count).map(message).collect())).unwrap();
    };
    // The reader stays at a message in the middle, which was near the end when it scrolled there.
    arrives(1, messages / 2 + 2 * VIEWPORT_ROWS);
    draw(&host, reader);
    for _ in 0..3 {
        host.scroll_conversation(reader, TimelineScroll::Around(0)).unwrap();
    }

    let first_index = spent(&|| arrives(2, messages));
    let first_frame = spent(&|| drop(draw(&host, window)));
    let refresh = spent(&|| {
        live(&host, "ses_1", 3, grows(messages - 1));
        assert!(format!("{:?}", draw(&host, window)).contains("接着说"), "the row in view goes on");
    });
    let elsewhere = spent(&|| {
        live(&host, "ses_1", 4, grows(1));
        draw(&host, window);
    });
    let jump = spent(&|| drop(draw(&host, reader)));
    assert_eq!(place(&host, reader), (messages / 2 - 8, messages));
    let search = spent(&|| {
        host.conversation_action(window, ConversationAction::ToggleChats).unwrap();
        let typed = Ime::Commit(String::from("对话"));
        assert!(host.handle_ime(window, &typed, Some(feature_conversation::CHAT_SEARCH)));
    });
    Costs { messages, first_index, first_frame, refresh, elsewhere, jump, search, copied: copied(&host, window) }
}

#[test]
fn a_frame_reads_the_rows_in_view_however_long_the_history_is() {
    let [short, long, longest] = [160, 1_600, 16_000].map(costs);
    // The counts themselves, for a run with `--nocapture`.
    println!("{short:?}\n{long:?}\n{longest:?}");
    let view = VIEWPORT_ROWS as u64;
    for Costs { messages, first_index, first_frame, refresh, elsewhere, jump, search, copied } in [short, long, longest]
    {
        // Every message is put in its place once, not looked for among all the others.
        assert!(first_index <= 32 * messages as u64, "{messages}: {first_index}");
        for (what, spent) in [("first", first_frame), ("refresh", refresh), ("elsewhere", elsewhere), ("jump", jump)] {
            // A row in view is a message and a part. Each turn on the page is found and its messages are looked at
            // once more, with the one after them. Its place is found in as many steps as a tree is deep.
            assert!(spent <= 4 * view + 6 * 16, "{messages} messages, {what}: {spent}");
        }
        assert_eq!((search, copied), (0, VIEWPORT_ROWS), "{messages}");
    }
}
