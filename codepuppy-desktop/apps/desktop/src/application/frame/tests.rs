//! What a frame draws and what it costs: which windows a change reaches, and how much of a history a
//! frame reads.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{
    CanonicalToolId, PartId, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin,
};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::ports::ManualClock;
use codepuppy_session::timeline::{
    EventSeq, HistoryExecution, HistoryMessage, HistoryPart, MessageFacts, MessageRole, PartPayload, ReasoningPart,
    TextPart, TimelineEvent,
};
use codepuppy_session::tool_display::{CallFacts, ReportedToolCall, ToolCallStatus};
use codepuppy_ui::components::{ComposerSurface, Markdown, QuestionBubble, StepDetail, TurnStep};
use feature_conversation::{ATTACHMENT_INPUT, COMPOSER, VIEWPORT_ROWS};
use feature_settings::{FontSlot, GeneralToggle};

use super::*;

const GENERATION: EngineGeneration = EngineGeneration::new(1);

/// A host without an engine, on a data root of its own. Its clock stands still: the ages of the chats are drawn
/// in every window as a minute passes.
fn host(name: &str) -> DesktopHost {
    let started = codepuppy_platform::SystemClock::new().now_utc();
    let root = std::env::temp_dir().join(format!("cp-frame-{name}-{}", started.epoch_millis()));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
    let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let mut environment = crate::HostEnvironment::system(|_| None);
    environment.clock = Arc::new(ManualClock::starting_at(started));
    composition.desktop_host(crate::launch_config(None).unwrap(), environment)
}

fn session(id: &str) -> SessionId {
    SessionId::new(id).unwrap()
}

/// A window whose conversation page shows the chat `id`.
fn window_on(host: &DesktopHost, id: &str) -> WindowId {
    let folder = CanonicalDirectory::new(std::env::temp_dir().to_string_lossy().trim_end_matches('/')).unwrap();
    let window = host.open_window_in(folder).window();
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
    let acts: [Act; 16] = [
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

/// Reasoning has rows only where the settings show it. Turning it on or off keeps the turn in view.
#[test]
fn reasoning_comes_and_goes_with_the_settings_around_the_row_in_view() {
    let host = host("reasoning");
    let window = window_on(&host, "ses_1");
    host.session_history(session("ses_1"), history(1, thinking(1..201))).unwrap();
    let show = |shown| {
        let toggle = SettingsAction::SetGeneral(GeneralToggle::ShowReasoningSummaries, shown);
        host.settings_action(window, toggle).unwrap();
        host.flush_background();
    };
    let page = || (place(&host, window), turns(&draw(&host, window)));
    let scroll = || host.scroll_conversation(window, TimelineScroll::Around(0)).unwrap();
    show(false);
    assert_eq!(page(), ((135, 200), (136..=200).map(said).collect()));
    scroll();
    assert_eq!(page(), ((111, 200), (112..=175).map(said).collect()), "around message 136");
    show(true);
    let with_thoughts = |number: usize| {
        let thought = (!number.is_multiple_of(2)).then(|| format!("想 {number}"));
        thought.into_iter().chain([said(number)])
    };
    assert_eq!(page(), ((179, 300), (120..=163).flat_map(with_thoughts).collect()), "still around it");
    // The first row of the chat is a thought. Without them the message it belongs to is first.
    while place(&host, window).0 > 0 {
        scroll();
    }
    scroll();
    assert_eq!(page().1[0], "想 1");
    show(false);
    assert_eq!(page(), ((0, 200), (1..=65).map(said).collect()));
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
            // A row in view is a message and a part. Its place is found in as many steps as a tree is deep.
            assert!(spent <= 2 * view + 6 * 16, "{messages} messages, {what}: {spent}");
        }
        assert_eq!((search, copied), (0, VIEWPORT_ROWS), "{messages}");
    }
}
