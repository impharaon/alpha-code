//! Scenario (AC-01, `tools`): the view a connector has for the result of its tool. A connector of the protocol this
//! repository is built with has its page, the engine of this repository gets it, and the system draws it in the
//! application as it is started: what the page may do and what the user is asked for it.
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
    use std::process::Command;

    use codepuppy_contracts::permissions::PermissionTier;
    use codepuppy_desktop::WindowShell;
    use codepuppy_preview::NativeBounds;
    use codepuppy_ui::host::{App, AppSpec, Cx, El, Runtime, col};
    use serde_json::{Value, json};

    use crate::asking::*;
    use crate::candidate::ENGINE_PATIENCE;
    use crate::entrypoints::*;
    use crate::stand_in::*;
    use crate::supervised;
    use crate::support::*;

    type Case = (&'static str, fn());

    const CASES: [Case; 3] = [
        ("a_view_opens_beside_its_chat_and_calls_a_tool_only_as_the_user_allows", opens_and_asks),
        ("a_view_whose_call_the_user_refuses_is_told_no_and_nothing_goes_out", is_refused),
        ("a_call_without_a_script_has_its_view_too", opens_of_a_direct_call),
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

    /// Goes on until `is_there`. The chat has room for a preview meanwhile, as the layout of a window says it.
    fn until_seen(run: &mut Run<'_>, what: &str, is_there: impl Fn(&Runtime<WindowShell>) -> bool) {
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
        asks_again(&mut run);
        press(&mut run.chat, &card("allow-once"));
        until_seen(&mut run, "what the page does with the answer", |_| stand_in.reads("stand-in://told") == 1);
        assert_eq!(stand_in.calls("redraw"), [json!({ "points": 4 })]);
        run.quits();
    }

    /// The page of a view that opened now asks for a call, which it does once and first of all.
    fn asks_again(run: &mut Run<'_>) {
        until_seen(run, "the card of what the page calls", |rt| asks_for(rt).as_deref() == Some("redraw"));
    }
}
