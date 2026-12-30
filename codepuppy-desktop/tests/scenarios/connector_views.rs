//! Scenario (AC-01, `tools`): the view a connector has for the result of its tool. A connector of the protocol this
//! repository is built with has its page, the engine of this repository gets it, and the system draws it in the
//! application as it is started: what the page may do, what the user is asked for it, and what becomes of it with its
//! chat, its connector and its engine.
//!
//! No window is on a screen for it: the page is laid out in none, and says itself what became of everything, to the
//! connector and to the model. The main thread runs an application of the system, which web views need, and each case has
//! a process of its own.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
#[path = "../support/asking.rs"]
mod asking;
#[cfg(target_os = "macos")]
#[path = "../support/candidate.rs"]
mod candidate;
#[cfg(target_os = "macos")]
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[cfg(target_os = "macos")]
#[path = "../support/wave1.rs"]
mod fixtures;
#[cfg(target_os = "macos")]
#[path = "../support/packages.rs"]
mod packages;
#[cfg(target_os = "macos")]
#[path = "../support/production.rs"]
mod production;
#[cfg(target_os = "macos")]
#[path = "../support/stand_in.rs"]
mod stand_in;
#[cfg(target_os = "macos")]
#[path = "../support/supervised.rs"]
mod supervised;
#[cfg(target_os = "macos")]
#[path = "../support/desktop.rs"]
mod support;
#[cfg(target_os = "macos")]
#[path = "../support/wave2.rs"]
mod wave2;

#[cfg(target_os = "macos")]
fn main() {
    macos::main();
}

#[cfg(target_os = "macos")]
mod macos {
    use std::fs;
    use std::process::Command;
    use std::time::{Instant, SystemTime};

    use codepuppy_contracts::entities::WindowId;
    use codepuppy_contracts::permissions::PermissionTier;
    use codepuppy_desktop::bindings::sidebar::NEW_CHAT_KEY;
    use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
    use codepuppy_preview::NativeBounds;
    use codepuppy_ui::Message;
    use codepuppy_ui::components::{TurnStep, close_key};
    use codepuppy_ui::host::{App, AppSpec, Cx, El, Runtime, col};
    use feature_workspace::TABS_KEY;
    use serde_json::{Value, json};

    use crate::asking::*;
    use crate::candidate::{ENGINE_PATIENCE, Machine};
    use crate::entrypoints::*;
    use crate::stand_in::*;
    use crate::supervised;
    use crate::support::*;

    type Case = (&'static str, fn());

    const CASES: [Case; 5] = [
        ("a_view_opens_beside_its_chat_and_calls_a_tool_only_as_the_user_allows", opens_and_asks),
        ("a_view_whose_call_the_user_refuses_is_told_no_and_nothing_goes_out", is_refused),
        ("a_call_without_a_script_has_its_view_too", opens_of_a_direct_call),
        ("a_view_keeps_its_state_until_it_is_closed_and_an_old_chat_opens_it_only_when_asked", is_of_its_chat),
        ("a_view_ends_with_its_connector_its_engine_and_its_account", ends_with_its_connector),
    ];

    /// The room the layout has for a preview.
    const ROOM: NativeBounds = NativeBounds { x: 0, y: 0, width: 400, height: 300 };

    pub fn main() {
        let again = |_: &str, _: &std::path::Path| Command::new(std::env::current_exe().unwrap());
        let (chosen, _) = supervised::begin_each(&CASES.map(|(name, _)| name), again);
        let case = CASES.into_iter().find(|(name, _)| *name == chosen).unwrap();
        supervised::run_beside(vec![(case.0, Box::new(case.1))]);
        fn nothing(_: &(), _: &mut Cx<()>) -> El {
            col()
        }
        let mut app = App::new(AppSpec::new("Code Puppy (test)", (1.0, 1.0), || (), nothing)).windowless();
        app.accessory = true;
        app.run();
    }

    /// How far a view came, which no screen shows: said when the wait it is made for fails.
    struct HowFar<'a> {
        machine: &'a Machine,
        host: DesktopHost,
        window: WindowId,
        /// How much the connector had heard before.
        before: usize,
    }

    impl<'a> HowFar<'a> {
        fn of(run: &Run<'a>) -> Self {
            let host = host_of(&run.chat).clone();
            let mut here = Self { machine: run.machine, host, window: id_of(&run.chat), before: 0 };
            here.before = here.heard().len();
            here
        }

        /// What the connector was sent, each with the tool or the resource it is about.
        fn heard(&self) -> Vec<String> {
            let heard = fs::read_to_string(self.machine.world.root.path.join("stand-in/heard.jsonl"));
            let heard = heard.unwrap_or_default();
            let heard = heard.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
            heard
                .map(|sent| format!("{} {} {}", sent["method"], sent["params"]["name"], sent["params"]["uri"]))
                .collect()
        }

        /// What the engines wrote of connectors and of what they asked.
        fn written(&self) -> String {
            let logs = fs::read_dir(self.machine.world.root.path.join("opencode/data/opencode/log"));
            let logs = logs.into_iter().flatten().flatten().filter_map(|log| fs::read_to_string(log.path()).ok());
            let is_of_it = |line: &&str| line.contains("mcp") || line.contains("permission");
            logs.flat_map(|log| log.lines().filter(is_of_it).map(|line| format!("  {line}\n")).collect::<Vec<_>>())
                .collect()
        }
    }

    impl Drop for HowFar<'_> {
        fn drop(&mut self) {
            if !std::thread::panicking() {
                return;
            }
            let page = self.host.page(self.window);
            let keys = ["workspace/view-loading", "workspace/view-failed", "workspace/preview-blocked"];
            let shown = keys.map(|key| (key, page.as_ref().is_some_and(|page| page.find(key).is_some())));
            let status = self.host.preview_pane(self.window).map(|pane| pane.status);
            let waiting: Vec<_> = self.host.pending_approvals().into_iter().map(|card| card.title).collect();
            eprintln!("the connector heard since: {:?}", &self.heard()[self.before..]);
            eprintln!("beside the chat: {shown:?} {status:?}; the user is asked: {waiting:?}");
            eprintln!("the engine wrote:\n{}", self.written());
        }
    }

    /// Goes on until `is_there`. The chat has room for a preview meanwhile, as the layout of a window says it.
    #[track_caller]
    fn until_seen(run: &mut Run<'_>, what: &str, is_there: impl Fn(&Runtime<WindowShell>) -> bool) {
        let _how_far = HowFar::of(run);
        until_within(&mut run.chat, ENGINE_PATIENCE, what, |rt| {
            host_of(rt).place_preview(id_of(rt), ROOM);
            is_there(rt)
        });
    }

    /// What the page told the assistant of itself, as the model gets it with the next message.
    fn told_by_the_page(run: &mut Run<'_>) -> Value {
        run.says("what does it show?", "that");
        let turns = run.machine.gateway.turns();
        let said = turns.last().unwrap().texts("user").join("\n");
        let from = said.rfind(r#"{"by""#).unwrap_or_else(|| panic!("the page told nothing: {said}"));
        serde_json::Deserializer::from_str(&said[from..]).into_iter::<Value>().next().unwrap().unwrap()
    }

    /// The model calls a tool that has a view, in a script as it does by default. The view opens beside the chat by
    /// itself. Its page is told of the call and calls a tool itself: the user is asked about that in the chat as they
    /// are about a call of the model, the connector gets it only when they allow it, and what the page then knows goes
    /// to the model with the next message.
    fn opens_and_asks() {
        let machine = machine("connector-view");
        let mut run = Run::start(&machine);
        let stand_in = StandIn::joins(&mut run, "stand-in");
        choose_tier(&mut run.chat, PermissionTier::Ask);
        // As the layout of a window says it whenever it is drawn.
        host_of(&run.chat).place_preview(id_of(&run.chat), ROOM);
        let (asked, told) = run.uses("chart", &of_it("chart({})"), &["allow-once"]);
        assert_eq!(asked, ["chart"]);
        assert!(told.contains(r#""points":[1,2,3]"#), "{told}");

        until_seen(&mut run, "the card of what the page calls", |rt| asks_for(rt).is_some());
        assert_eq!(asks_for(&run.chat).as_deref(), Some("redraw"));
        assert!(stand_in.calls("redraw").is_empty(), "nothing went out before the user said so");
        press(&mut run.chat, &card("allow-once"));
        until_seen(&mut run, "what the page does with the answer", |_| stand_in.reads("stand-in://told") == 1);
        assert_eq!(stand_in.calls("redraw"), [json!({ "points": 4 })]);
        has_its_icon(&mut run, "chart");
        let page = told_by_the_page(&mut run);
        let room = json!({ "maxWidth": ROOM.width, "maxHeight": ROOM.height });
        assert_eq!(page["shows"], "drawn again with 4 points", "{page}");
        assert_eq!(page["legend"], "what is in stand-in://legend", "{page}");
        assert_eq!((&page["by"], &page["theme"], &page["room"]), (&json!("Code Puppy"), &json!("light"), &room));
        let shown = "drawn again with 4 points";
        assert_eq!(is_told(&run, "user", shown), 1);
        run.says("thanks", "welcome");
        assert_eq!(is_told(&run, "user", shown), 1, "with that message only");
        run.quits();
    }

    /// The user refuses what the page calls. The connector hears nothing of it, and the page hears no: it says so to the
    /// model, and goes on with what it may do.
    fn is_refused() {
        let machine = machine("connector-view-refused");
        let mut run = Run::start(&machine);
        let stand_in = StandIn::joins(&mut run, "stand-in");
        choose_tier(&mut run.chat, PermissionTier::Ask);
        run.uses("chart", &of_it("chart({})"), &["allow-once"]);
        asks_again(&mut run);
        press(&mut run.chat, &card("deny"));
        until_seen(&mut run, "what the page does with the refusal", |_| stand_in.reads("stand-in://told") == 1);
        assert_eq!(stand_in.calls("redraw"), [] as [Value; 0], "the user said no");
        assert_eq!(asks_for(&run.chat), None, "and is not asked again");
        let page = told_by_the_page(&mut run);
        assert!(page["shows"].as_str().unwrap().starts_with("refused: "), "{page}");
        assert_eq!(page["legend"], "what is in stand-in://legend", "{page}");
        assert_eq!(stand_in.calls("redraw"), [] as [Value; 0]);
        run.quits();
    }

    /// The model calls the tool itself where the connector is set to that, as one of the released client may be.
    fn opens_of_a_direct_call() {
        let machine = machine("connector-view-direct");
        let (set, direct) = ("codemode: entry.config.codemode,", "codemode: false,");
        machine.changes_engine("packages/core/src/mcp/index.ts", set, direct);
        let mut run = Run::start(&machine);
        let stand_in = StandIn::joins(&mut run, "stand-in");
        choose_tier(&mut run.chat, PermissionTier::Ask);
        let (asked, _) = run.uses("chart", &("standin_chart", json!({})), &["allow-once"]);
        assert_eq!((asked, stand_in.calls("chart").len()), (vec![String::from("chart")], 1));
        has_its_icon(&mut run, "chart");
        asks_again(&mut run);
        press(&mut run.chat, &card("allow-once"));
        until_seen(&mut run, "what the page does with the answer", |_| stand_in.reads("stand-in://told") == 1);
        assert_eq!(stand_in.calls("redraw"), [json!({ "points": 4 })]);
        run.quits();
    }

    /// [`machine`], where the application and the platform have the time of the engine, which is the real one: what is
    /// old is told by it.
    fn machine_of_today(name: &str) -> Machine {
        let machine = machine(name);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis();
        let now = i64::try_from(now).unwrap();
        machine.world.clock.advance_millis(u32::try_from(now - NOW).unwrap());
        machine.world.platform.state().clock = Some(now);
        machine
    }

    /// Whether anything is open beside the chat, though the window may have no room for it now.
    fn has_preview(rt: &Runtime<WindowShell>) -> bool {
        host_of(rt).preview_pane(id_of(rt)).is_some_and(|pane| pane.current().is_some())
    }

    fn closes_preview(rt: &mut Runtime<WindowShell>) {
        let mut closers = (0..4).map(|at| close_key(TABS_KEY, at));
        let closer = closers.find(|key| element(rt, key).is_some()).expect("something is open beside the chat");
        press(rt, &closer);
        assert!(!has_preview(rt));
    }

    /// Opens the view of the call `name` by the button under its step, behind the fold of its turn.
    #[track_caller]
    fn opens_by_its_step(run: &mut Run<'_>, name: &str) {
        let button = format!("conversation/item-tool:call_{name}:view-0");
        unfolds(&mut run.chat, &button);
        assert_eq!(label_of(&run.chat, &button).as_deref(), Some("Open interactive view"));
        press(&mut run.chat, &button);
    }

    /// The step of the call `name` has the icon the connector gives the tool.
    fn has_its_icon(run: &mut Run<'_>, name: &str) {
        let step = format!("conversation/item-tool:call_{name}");
        unfolds(&mut run.chat, &step);
        until_seen(run, "the icon of the tool", |rt| {
            let node = node(rt, &step).unwrap();
            let picture = <&TurnStep>::try_from(&node).unwrap().picture.as_ref();
            picture.is_some_and(|picture| picture.width == 8 && picture.rgba[..4] == [200, 40, 40, 255])
        });
    }

    /// The user turns the only connector they have off, or on again, and goes back to the chat.
    fn switches_connector(run: &mut Run<'_>) {
        go(&mut run.chat, Surface::Customization);
        press(&mut run.chat, "app/customize-connectors");
        until_within(&mut run.chat, ENGINE_PATIENCE, "its card", |rt| !cards(rt, INSTALLED).is_empty());
        let (installed, _) = cards(&run.chat, INSTALLED).remove(0);
        choose_in(&mut run.chat, &format!("{installed}:menu"), Message::CustomizationTurnOn);
        go(&mut run.chat, Surface::Conversation);
    }

    /// The page of a view that opened now asks for a call, which it does once and first of all.
    #[track_caller]
    fn asks_again(run: &mut Run<'_>) {
        until_seen(run, "the card of what the page calls", |rt| {
            let why = says(rt, "workspace/view-failed");
            assert!(why.is_none(), "it does not open: {why:?}");
            asks_for(rt).as_deref() == Some("redraw")
        });
    }

    /// The user opens the view of a connector they just turned on, and again while that is not there yet.
    fn opens_once_it_is_back(run: &mut Run<'_>) {
        let since = Instant::now();
        loop {
            opens_by_its_step(run, "chart");
            until_seen(run, "the page, or why there is none", |rt| {
                says(rt, "workspace/view-failed").is_some() || asks_for(rt).as_deref() == Some("redraw")
            });
            if asks_for(&run.chat).is_some() {
                return;
            }
            assert!(since.elapsed() < ENGINE_PATIENCE, "it is on and does not come back");
        }
    }

    /// The page keeps what it is at for as long as it is open, whatever the user does in the chat: they refuse what it
    /// asks for, and it goes on. Closed while the user is asked, it takes its question with it. A chat the user comes
    /// back to opens nothing by itself, and opens the view from what it keeps when they ask, also after a restart.
    fn is_of_its_chat() {
        let machine = machine_of_today("connector-view-chat");
        let mut run = Run::start(&machine);
        let stand_in = StandIn::joins(&mut run, "stand-in");
        choose_tier(&mut run.chat, PermissionTier::Ask);
        run.uses("chart", &of_it("chart({})"), &["allow-once"]);
        asks_again(&mut run);
        press(&mut run.chat, &card("deny"));
        until_seen(&mut run, "what the page does with the refusal", |_| stand_in.reads("stand-in://told") == 1);
        let page = told_by_the_page(&mut run);
        assert!(page["shows"].as_str().unwrap().starts_with("refused: "), "{page}");
        // It is there: the button shows it, and does not begin it again.
        opens_by_its_step(&mut run, "chart");
        run.says("and the colours?", "blue");
        assert_eq!((stand_in.reads("stand-in://told"), asks_for(&run.chat)), (1, None));

        closes_preview(&mut run.chat);
        opens_by_its_step(&mut run, "chart");
        asks_again(&mut run);
        closes_preview(&mut run.chat);
        until_seen(&mut run, "the end of the question", |rt| asks_for(rt).is_none());

        opens_by_its_step(&mut run, "chart");
        asks_again(&mut run);
        machine.world.clock.advance_millis(600_000);
        go_to_chat_alone(&mut run.chat);
        assert!(has_preview(&run.chat) && asks_for(&run.chat).is_some(), "it goes on where nobody looks at it");
        press(&mut run.chat, NEW_CHAT_KEY);
        until_seen(&mut run, "the end of the view and of its question", |rt| {
            !has_preview(rt) && asks_for(rt).is_none()
        });
        run.says("something else", "of course");
        let (_, old) = chats(&run.chat).pop().unwrap();
        press(&mut run.chat, &old);
        until_seen(&mut run, "the old chat", |rt| shows(rt, "blue"));
        run.says("still blue?", "still");
        assert!(!has_preview(&run.chat), "nothing opens by itself in a chat the user comes back to");
        assert_eq!(stand_in.calls("redraw"), [] as [Value; 0]);
        run.quits();

        let mut run = Run::start(&machine);
        go_to_chat_alone(&mut run.chat);
        until_seen(&mut run, "the chats of the run before", |rt| chats(rt).len() == 2);
        let old = chats(&run.chat).into_iter().map(|(_, key)| key);
        for chat in old.collect::<Vec<_>>() {
            if !shows(&run.chat, "still blue?") {
                press(&mut run.chat, &chat);
                until_seen(&mut run, "a chat", |rt| shows(rt, "still blue?") || shows(rt, "of course"));
            }
        }
        assert!(!has_preview(&run.chat));
        opens_by_its_step(&mut run, "chart");
        asks_again(&mut run);
        press(&mut run.chat, &card("allow-once"));
        until_seen(&mut run, "what the page does with the answer", |_| stand_in.reads("stand-in://told") == 2);
        assert_eq!(stand_in.calls("redraw"), [json!({ "points": 4 })], "it had what the chat keeps of the call");
        assert_eq!(stand_in.calls("chart").len(), 1, "the tool was not called for it again");
        run.quits();
    }

    /// A view whose connector was turned off or whose engine is gone is closed and says so. Its button opens it again
    /// once they are back. The next account has nothing of it.
    fn ends_with_its_connector() {
        let machine = machine_of_today("connector-view-ends");
        let mut run = Run::start(&machine);
        let stand_in = StandIn::joins(&mut run, "stand-in");
        choose_tier(&mut run.chat, PermissionTier::Ask);
        run.uses("chart", &of_it("chart({})"), &["allow-once"]);
        asks_again(&mut run);
        let is_gone = |rt: &Runtime<WindowShell>| {
            says(rt, "workspace/view-failed") == Some(Message::ConnectorViewDisconnected.key())
                && asks_for(rt).is_none()
        };
        switches_connector(&mut run);
        until_seen(&mut run, "the end of the connector", is_gone);
        switches_connector(&mut run);
        opens_once_it_is_back(&mut run);

        machine.engine_crashes();
        until_seen(&mut run, "the end of the engine", is_gone);
        opens_by_its_step(&mut run, "chart");
        asks_again(&mut run);
        assert_eq!(stand_in.calls("redraw"), [] as [Value; 0]);

        press(&mut run.chat, "workspace/tab-files");
        assert!(has_preview(&run.chat) && asks_for(&run.chat).is_some());
        run.changes_to("acct_b");
        assert!(!has_preview(&run.chat) && asks_for(&run.chat).is_none(), "nothing of it is left for the next account");
        run.quits();
    }
}
