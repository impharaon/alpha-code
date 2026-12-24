//! What a frame draws and what it costs: which windows a change reaches, and how much of a history a
//! frame reads.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};

use codepuppy_contracts::entities::{
    CanonicalToolId, PartId, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin,
};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::ports::ManualClock;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_session::timeline::{
    EventSeq, HistoryExecution, HistoryMessage, HistoryPart, MessageRole, PartPayload, ReasoningPart, TextPart,
    TimelineEvent,
};
use codepuppy_session::tool_display::{ReportedToolCall, ToolCallStatus};
use codepuppy_session::{ChatListing, ListedChat};
use codepuppy_ui::components::Markdown;
use feature_conversation::{ATTACHMENT_INPUT, COMPOSER, VIEWPORT_ROWS};
use feature_settings::{FontSlot, GeneralToggle};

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

fn host_at(name: &str, clock: &Arc<ManualClock>) -> DesktopHost {
    let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
    let root = std::env::temp_dir().join(format!("cp-frame-{name}-{started}"));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
    let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let mut environment = HostEnvironment::system(|_| None);
    environment.clock = Arc::<ManualClock>::clone(clock);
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
    core.conversation_props(window, core.windows.get(&window).unwrap(), &core.settings.shared_snapshot()).timeline.len()
}

#[test]
fn a_window_is_drawn_in_the_fonts_of_the_settings_and_remembers_that_it_was() {
    let host = host("fonts");
    let window = host.open_window(Surface::Settings).window();
    let env = Env::new(false, 1.0);
    for (slot, family) in [(FontSlot::Sans, "Georgia"), (FontSlot::Mono, "Menlo"), (FontSlot::Terminal, "Monaco")] {
        host.settings_action(window, SettingsAction::SetFont(slot, family.to_owned())).unwrap();
        host.flush_background();
    }
    let chosen = host.settings_snapshot().ui.unwrap().value.appearance;
    let plain = DesktopTheme::for_env(ThemeChoice::System, env, chosen.font_size);
    assert_ne!(plain.with_fonts(&chosen), plain);

    let Frame::Open(frame) = host.present(window, env, 1280.0) else { panic!("the window is open") };
    assert_eq!(frame.theme, plain.with_fonts(&chosen));
    let shown = host.core.borrow().windows.get(&window).unwrap().presented.as_ref().unwrap().theme;
    assert_eq!(shown, frame.theme);
    host.close_window(window);
    let Frame::Closed { theme, .. } = host.present(window, env, 1280.0) else { panic!("the window was closed") };
    assert_eq!(theme, plain.with_fonts(&chosen));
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
        ("scroll", |host, window| host.scroll_conversation(window, TimelineScroll::Older).unwrap()),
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
        // As each window does with every poll.
        host.run_due_work();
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

    let reasoning = SettingsAction::SetGeneral(GeneralToggle::ShowReasoningSummaries, true);
    let shared: [Act; 3] = [
        ("a scheme", |host, window| {
            host.settings_action(window, SettingsAction::SetTheme(ThemeChoice::Dark)).unwrap();
            host.flush_background();
        }),
        ("the stream breaks", |host, _| host.session_stream_disconnected()),
        ("it is back", |host, _| host.session_stream_reconnected(GENERATION)),
    ];
    host.settings_action(one, reasoning).unwrap();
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

// ── the rows in view ────────────────────────────────────────────────────────────────────────────

/// The rows `page` shows: the place of the first among how many, and what each says.
fn rows(page: &Node) -> (usize, usize, Vec<String>) {
    let Some(Node::VirtualList { viewport_start, total_count, items, .. }) = page.find("conversation/timeline") else {
        panic!("no timeline")
    };
    let said = |row: &Node| {
        let Node::Column { children, .. } = row else { panic!("{row:?}") };
        let text = children.iter().find_map(|child| match child {
            Node::Text { text, .. } => Some(text.clone()),
            Node::ActionList { entries, .. } => entries.first().cloned(),
            other => <&Markdown>::try_from(other).ok().map(|answer| answer.text.clone()),
        });
        text.unwrap()
    };
    (*viewport_start, *total_count, items.iter().map(said).collect())
}

/// What message `number` says.
fn said(number: usize) -> String {
    format!("{number:0128}")
}

/// Somebody reads an older part of a chat and writes there while the chat goes on, gets the history before
/// it and loses messages: the rows in view, the open card and the composition stay as they are.
#[test]
fn the_rows_in_view_stay_while_the_chat_goes_on_around_them() {
    let host = host("around");
    let (reader, follower) = (window_on(&host, "ses_1"), window_on(&host, "ses_1"));
    host.session_history(session("ses_1"), history(1, (100..160).map(message).collect())).unwrap();
    live(&host, "ses_1", 2, shell_call(120, "call_1"));
    settle(&host, &[reader, follower]);
    for _ in 0..2 {
        host.scroll_conversation(reader, TimelineScroll::Older).unwrap();
    }
    let card = PartId::new("call_1").unwrap();
    host.conversation_action(reader, ConversationAction::ToggleToolCard(card)).unwrap();
    assert!(host.handle_ime(reader, &Ime::Commit(String::from("再看")), Some(COMPOSER)));
    assert!(host.handle_ime(reader, &composing("yi xia"), Some(COMPOSER)));

    // Row 13 of 61: the messages 113 to 135 and the card of 120.
    let in_view: Vec<String> =
        (113..=120).map(said).chain([String::from("运行命令")]).chain((121..=135).map(said)).collect();
    let mut written = draw(&host, reader);
    assert_eq!(rows(&written), (13, 61, in_view.clone()));
    let unchanged = |page: &Node| {
        let card = format!("{:?}", page.find("conversation/timeline"));
        assert!(card.contains("bun test"), "its card stays open");
        let composer = page.find(COMPOSER).unwrap();
        assert!(
            matches!(composer, Node::Textbox { value, preedit: Some(open), .. } if value == "再看" && open == "yi xia")
        );
    };
    unchanged(&written);

    // The answer grows and the next ones come: the reader stays, the other window follows them.
    let mut seq = 2;
    for number in 160..170 {
        for _ in 0..3 {
            seq += 1;
            live(&host, "ses_1", seq, grows(number));
        }
        assert_eq!(stale(&host, &[reader, follower]), [true, true]);
        written = draw(&host, reader);
        assert_eq!(rows(&written), (13, 61 + number - 159, in_view.clone()), "{number}");
        unchanged(&written);
        let (start, total, newest) = rows(&draw(&host, follower));
        assert_eq!((start + VIEWPORT_ROWS, newest.last().unwrap().as_str()), (total, "接着说接着说接着说"));
        assert_eq!(host.conversation_action(follower, ConversationAction::ToggleTiers), Ok(()));
    }
    let closed = draw(&host, follower);
    assert!(!format!("{closed:?}").contains("bun test"), "the card is open where it was opened");

    // The history before it arrives. What was reported since stays after it.
    host.session_history(session("ses_1"), history(1, (40..160).map(message).collect())).unwrap();
    written = draw(&host, reader);
    assert_eq!(rows(&written), (13 + 60, 131, in_view.clone()), "each row says its new place");
    unchanged(&written);

    // A message above goes, then the one the window is held by: it shows the newest rows again.
    let removed = |number: usize| TimelineEvent::MessageRemoved { message_id: message(number).id };
    live(&host, "ses_1", seq + 1, removed(50));
    assert_eq!(rows(&draw(&host, reader)), (12 + 60, 130, in_view));
    live(&host, "ses_1", seq + 2, removed(113));
    let (start, total, _) = rows(&draw(&host, reader));
    assert_eq!((start, total), (129 - VIEWPORT_ROWS, 129));
}

/// A chat of `(reasoning, text)` in each message.
fn thinking(messages: usize) -> Vec<HistoryMessage> {
    let think = |number| HistoryPart {
        id: PartId::new(format!("thk_{number:06}")).unwrap(),
        payload: PartPayload::Reasoning(ReasoningPart { summary: format!("想 {number}") }),
    };
    let with_thoughts = |number| {
        let said = message(number);
        HistoryMessage { parts: [think(number)].into_iter().chain(said.parts).collect(), ..said }
    };
    (0..messages).map(with_thoughts).collect()
}

/// Reasoning has rows only where the settings show it. Turning it on or off keeps the message in view.
#[test]
fn reasoning_comes_and_goes_with_the_settings_around_the_row_in_view() {
    let host = host("reasoning");
    let window = window_on(&host, "ses_1");
    host.session_history(session("ses_1"), history(1, thinking(60))).unwrap();
    let show = |shown| {
        let toggle = SettingsAction::SetGeneral(GeneralToggle::ShowReasoningSummaries, shown);
        host.settings_action(window, toggle).unwrap();
        host.flush_background();
    };
    show(false);
    assert_eq!(rows(&draw(&host, window)), (36, 60, (36..60).map(said).collect()));
    host.scroll_conversation(window, TimelineScroll::Older).unwrap();
    assert_eq!(rows(&draw(&host, window)), (24, 60, (24..48).map(said).collect()));
    show(true);
    let both = |number| [format!("想 {number}"), said(number)];
    let from_24: Vec<String> = [said(24)].into_iter().chain((25..48).flat_map(both)).take(VIEWPORT_ROWS).collect();
    assert_eq!(rows(&draw(&host, window)), (49, 120, from_24));
    // Half a page up is a thought. Without them the message it belongs to is first.
    host.scroll_conversation(window, TimelineScroll::Newer).unwrap();
    host.scroll_conversation(window, TimelineScroll::Older).unwrap();
    host.scroll_conversation(window, TimelineScroll::Older).unwrap();
    assert_eq!(rows(&draw(&host, window)).0, 37);
    show(false);
    assert_eq!(rows(&draw(&host, window)), (18, 60, (18..42).map(said).collect()));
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
    // The reader stays at the message in the middle, which was near the end when it scrolled there.
    arrives(1, messages / 2 + 2 * VIEWPORT_ROWS);
    draw(&host, reader);
    host.scroll_conversation(reader, TimelineScroll::Older).unwrap();
    host.scroll_conversation(reader, TimelineScroll::Older).unwrap();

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
    let jump = spent(&|| {
        let page = draw(&host, reader);
        let Some(Node::VirtualList { viewport_start, total_count, items, .. }) = page.find("conversation/timeline")
        else {
            panic!("no timeline")
        };
        assert_eq!((*viewport_start, items.len(), *total_count), (messages / 2, VIEWPORT_ROWS, messages));
    });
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
            // A row in view is a message and a part. Its place is found in as many steps as a tree is deep.
            assert!(spent <= 2 * view + 6 * 16, "{messages} messages, {what}: {spent}");
        }
        assert_eq!((search, copied), (0, VIEWPORT_ROWS), "{messages}");
    }
}
