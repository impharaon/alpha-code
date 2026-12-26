// The G8 gate over a small workspace that has all of it, and over that workspace with one defect at a time. The test gate runs it
// through `scripts/native-architecture/gates.fast.test.ts`.
import { expect, test } from "bun:test"
import { join, resolve } from "node:path"
import { checkG8, collectG8Violations, G8_GATE, PRODUCT_ENTRIES } from "./g8"
import { readWorkspaceSources } from "./rules"

type Tree = Map<string, string>
type Mutation = (tree: Tree) => Tree
const APP = "apps/desktop"
const HOST = APP + "/src/application"
const AREAS = Object.keys(PRODUCT_ENTRIES)
/** Where the journey of HC-05 may live as a scenario of its own. */
const HC05_GATE = { target: "hc05_full_journey", file: "tests/scenarios/hc05_full_journey.rs" }
const layers = new Map<string, "ui" | "feature" | "application">([
  ["codepuppy-ui", "ui"], ["codepuppy-desktop", "application"], ...AREAS.map(area => ["feature-" + area, "feature"] as const),
])
const rules = { layers }

const UI = "crates/codepuppy-ui/src"
const uiLib = `pub mod render;
pub mod widgets;

pub enum Command {
    Start,
}

impl Command {
    pub const fn id_str(self) -> &'static str {
        "app.start"
    }

    pub fn from_id_str(id: &str) -> Option<Self> {
        (id == "app.start").then_some(Self::Start)
    }
}

pub enum UiIntent {
    Command(&'static str),
    Choose { listbox: &'static str, index: usize },
}

pub enum Role {
    Group,
    Button,
    Textbox,
}

impl Role {
    pub const fn aria(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Button => "button",
            Self::Textbox => "textbox",
        }
    }
}

pub enum Node {
    Column { key: &'static str, children: Vec<Node> },
    Button { key: &'static str, command: &'static str },
    Listbox { key: &'static str, choices: Vec<String> },
    Textbox { key: &'static str, value: String },
    TextInput { key: &'static str, value: String, editable: bool },
}

impl Node {
    pub const fn role(&self) -> Role {
        match self {
            Self::Column { .. } | Self::Listbox { .. } => Role::Group,
            Self::Button { .. } => Role::Button,
            Self::Textbox { .. } | Self::TextInput { .. } => Role::Textbox,
        }
    }
}
`
const uiRender = `use rune::{El, col};

use crate::widgets::{composer_box, preview_box};
use crate::{Node, Role};

pub fn render_node(node: &Node) -> El {
    match node {
        Node::Column { key, children } => col().key(*key).children(children.iter().map(|child| {
            let drawn = render_node(child);
            if matches!(child, Node::TextInput { .. } | Node::Textbox { .. }) { drawn.grow(1.0) } else { drawn }
        })),
        Node::Button { key, .. } | Node::Listbox { key, .. } => col().key(*key).role(Role::Button.aria()),
        Node::Textbox { key, value } => composer_box(key, value),
        Node::TextInput { key, value, editable } => {
            if *editable {
                composer_box(key, value)
            } else {
                preview_box(key, value)
            }
        }
    }
}
`
const uiWidgets = `use rune::{El, TextEdit, col, text, text_input};

fn published(key: &str, content: &str) -> El {
    text_input(&TextEdit::new(content)).key(key).label(content)
}

pub fn composer_box(key: &str, content: &str) -> El {
    let input = published(key, content).tab_index(-1);
    col().child(input).child(col().focusable(true).child(text(content)))
}

pub fn preview_box(key: &str, content: &str) -> El {
    col().child(published(key, content).read_only(true)).child(text(content))
}
`

/** The text box of a page: the two that share the draft, whose text comes in by keys and no control. */
const FIELDS: Record<string, string> = { models: "DRAFT_KEY", conversation: "COMPOSER" }
const feature = (area: string) => `use codepuppy_ui::{Command, Node, UiIntent};

pub const PICK_COMMAND: &str = "${area}.pick";
pub const LIST_KEY: &str = "${area}/list";
${FIELDS[area] ? `pub const ${FIELDS[area]}: &str = "${area}/field";\n` : ""}
pub enum Choice {
    Open,
    Other,
}

pub enum FeatureAction {
    /// Starts it.
    Press,
    Pick { choice: Choice },
    #[allow(dead_code)]
    Type(String),
}

pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Command(PICK_COMMAND) => props.open.then_some(FeatureAction::Pick { choice: Choice::Open }),
        UiIntent::Command(id) => (Command::from_id_str(id) == Some(Command::Start)).then_some(FeatureAction::Press),
        UiIntent::Choose { listbox: LIST_KEY, index } => props.names.get(index).map(${area === "models" ? "|_| FeatureAction::Press" : "|name| FeatureAction::Type(name.clone())"}),
        UiIntent::Choose { .. } => None,
    }
}

mod page;
pub use page::{ViewProps, view};
// ${area}
`
const page = (area: string) => `use codepuppy_ui::{Command, Node};

use crate::*;

pub struct ViewProps {
    pub open: bool,
    pub names: Vec<String>,
}

pub fn view(props: &ViewProps) -> Node {
    column(props)
}

fn button(key: &'static str, command: &'static str) -> Node {
    Node::Button { key, command }
}

fn column(props: &ViewProps) -> Node {
    let children = vec![
        button("${area}/start", Command::Start.id_str()),
        button("${area}/pick", PICK_COMMAND),
        Node::Listbox { key: LIST_KEY, choices: props.names.clone() },
${FIELDS[area] ? `        Node::Textbox { key: ${FIELDS[area]}, value: String::new() },\n` : ""}    ];
    Node::Column { key: "${area}/root", children }
}
`
const press = (area: string) => `    pub fn ${area}_intent(&self, window: u64, intent: UiIntent) -> Result<(), HostError> {
        if let Some(action) = feature_${area}::intent_action(&self.props(window), intent) {
            return self.${area}_action(window, action);
        }
        Ok(())
    }
`
const useCase = (area: string) => `use super::*;
use feature_${area}::{Choice, FeatureAction as Action};

impl DesktopHost {
${press(area)}
    pub fn ${area}_action(&self, window: u64, action: Action) -> Result<(), HostError> {
        match action {
            Action::Press => self.start(window),
            Action::Pick { choice } => match choice {
                Choice::Open => self.start(window),
                Choice::Other => self.stop(window),
            },
            Action::Type(text) => {
                let port = self.port.as_ref().ok_or(HostError::NotConnected(1))?;
                port.write(text)
            }
        }
    }
}
`
/** The settings hand what their use case does not take itself on to the writer, whose binding knows the rest. */
const settingsUseCase = `use super::*;
use feature_settings::FeatureAction as Action;

impl DesktopHost {
${press("settings")}
    pub fn settings_action(&self, window: u64, action: Action) -> Result<(), HostError> {
        match &action {
            Action::Press => return self.start(window),
            _ => {}
        }
        self.writer.submit(Job { window, action });
        Ok(())
    }
}
`
const settingsBinding = `use feature_settings::FeatureAction as Action;

pub fn apply(store: &Store, action: &Action) -> bool {
    match action {
        Action::Pick { choice } => store.pick(choice),
        Action::Type(text) => store.write(text),
        _ => false,
    }
}
`
const input = `use super::*;
use feature_models::FeatureAction as ModelsAction;

impl DesktopHost {
    fn draft_focused(&self, window: u64, focused: Option<&str>) -> bool {
        match self.windows.get(window).surface {
            Surface::Models => focused == Some(feature_models::DRAFT_KEY),
            Surface::Conversation => focused == Some(feature_conversation::COMPOSER),
            _ => false,
        }
    }

    fn note_focused(&self, window: u64, focused: Option<&str>) -> bool {
        self.windows.get(window).surface == Surface::Models && focused == Some("models/note")
    }

    fn compose_note(&self, window: u64, event: &Ime) -> bool {
        let shown = match event {
            Ime::Preedit(text, ..) => text.as_str(),
            Ime::Commit(_) => "",
            _ => return false,
        };
        self.windows.get(window).composing = shown.to_owned();
        true
    }

    pub fn handle_ime(&self, window: u64, event: &Ime, focused: Option<&str>) -> bool {
        if self.note_focused(window, focused) {
            let taken = self.compose_note(window, event);
            if let Ime::Commit(note) = event {
                self.edit_note(window, note.clone());
            }
            return taken;
        }
        if !self.draft_focused(window, focused) {
            return false;
        }
        let preedit = match event {
            Ime::Preedit(text, ..) => Some((!text.is_empty()).then(|| text.clone())),
            Ime::Commit(_) => Some(None),
            _ => None,
        };
        let Some(preedit) = preedit else { return false };
        self.windows.get(window).preedit = preedit;
        if let Ime::Commit(text) = event {
            self.models_action(window, ModelsAction::Type(text.clone())).ok();
        }
        true
    }

    pub fn handle_key(&self, window: u64, event: &KeyEvent, focused: Option<&str>) -> bool {
        if self.note_focused(window, focused) {
            if let Key::Text(note) = &event.key {
                self.edit_note(window, note.clone());
                return true;
            }
        }
        let typing = self.draft_focused(window, focused);
        if typing && !event.mods.cmd {
            let action = match &event.key {
                Key::Text(text) => Some(ModelsAction::Type(text.clone())),
                _ => None,
            };
            if let Some(action) = action {
                self.models_action(window, action).ok();
                return true;
            }
        }
        false
    }

    pub fn run_key(&self, window: u64, event: &KeyEvent) -> bool {
        event.mods.cmd && self.windows.get(window).preedit.is_none()
    }
}
`
/** Each page on its own surface: what is drawn, and where a press goes. */
const frame = `use super::*;

impl DesktopHost {
    pub fn page(&self, window: u64) -> Node {
        match self.windows.get(window).surface {
${Object.entries(PRODUCT_ENTRIES).map(([area, surface]) => `            Surface::${surface} => feature_${area}::view(&self.props(window)),`).join("\n")}
        }
    }
}
`
const shell = `impl WindowShell {
    pub fn app(self) -> App<WindowShell> {
        let mut spec = AppSpec::new(window_view);
        spec.on_key = Some(window_key);
        spec.with_state(self).on_key_capture(typed_key).on_ime(window_ime)
    }
}

pub fn window_view(shell: &WindowShell) -> El {
    let page = shell.host.page(shell.window);
    let body = match shell.surface {
${Object.entries(PRODUCT_ENTRIES).map(([area, surface]) => `        Surface::${surface} => render_node(&page, |shell, intent| shell.host.${area}_intent(shell.window, intent)),`).join("\n")}
    };
    frame(body)
}

fn window_ime(shell: &mut WindowShell, event: &Ime, tx: &mut Tx) -> bool {
    shell.host.handle_ime(shell.window, event, tx.focused())
}

fn typed_key(shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx) -> bool {
    shell.host.handle_key(shell.window, event, tx.focused())
}

fn window_key(shell: &mut WindowShell, event: &KeyEvent, _: &mut Tx) -> bool {
    shell.host.run_key(shell.window, event)
}
`
const entryTest = (area: string, surface: string) => `#[test]
fn the_${area}_entry_is_used_from_its_window() {
    let mut rt = runtime(host().open_window(Surface::${surface}));
    press(&mut rt, "${area}/start");
    assert!(rt.find("${area}/started").is_some());
}
`
const gateTests = `${Object.entries(PRODUCT_ENTRIES).map(([area, surface]) => entryTest(area, surface)).join("\n")}
#[test]
fn chinese_is_composed_committed_and_withdrawn() {
    let mut rt = runtime(host().open_window(Surface::Conversation));
    ime(&mut rt, Ime::Preedit(String::from("ni hao"), None, Vec::new()));
    assert_eq!(preedit(&rt), "ni hao");
    ime(&mut rt, Ime::Commit(String::from("你好")));
    assert_eq!(draft(&rt), "你好");
    ime(&mut rt, Ime::Preedit(String::new(), None, Vec::new()));
    assert_eq!(preedit(&rt), "");
}

#[test]
fn the_keyboard_and_the_screen_reader_reach_the_controls() {
    let mut rt = runtime(host().open_window(Surface::Settings));
    tab_to(&mut rt, "settings/start");
    let node = a11y_node(&rt, "settings/start");
    assert_eq!(node.role(), A11yRole::Button);
    assert_eq!(node.label(), Some("开始"));
}

#[test]
fn a_window_leaves_the_other_alone() {
    let host = host();
    let mut first = runtime(host.open_window(Surface::Models));
    let second = runtime(host.open_window(Surface::Models));
    type_text(&mut first, "one");
    assert_eq!(draft(&first), "one");
    assert_eq!(draft(&second), "");
}

#[test]
fn a_fault_is_said_in_its_window() {
    let mut rt = runtime(host().open_window(Surface::Workspace));
    press(&mut rt, "workspace/start");
    assert_eq!(a11y_node(&rt, "app/window-error").role(), A11yRole::Alert);
}
`
/** The whole journey: a scenario of its own, or the last test of the entries. */
const JOURNEY = "one_user_goes_from_the_first_start_to_a_scheduled_run"
const journey = `
#[test]
fn ${JOURNEY}() {
    let host = host();
    let mut rt = window(&host, Surface::Models);
    for surface in [Surface::Customization, Surface::Workspace, Surface::Conversation] {
        go(&mut rt, surface);
        press(&mut rt, "app/next");
    }
    assert!(rt.find("conversation/answer").is_some());
    host.shutdown();
    let again = window(&restarted(&host), Surface::Automations);
    assert!(again.find("automation/run").is_some());
}
`
const registered = `[[test]]\nname = "${G8_GATE.target}"\npath = "../../${G8_GATE.file}"\n`

const complete = (): Tree => new Map([
  ["Cargo.toml", "[workspace]\n"],
  ["crates/codepuppy-ui/Cargo.toml", '[package]\nname = "codepuppy-ui"\n'],
  [UI + "/lib.rs", uiLib],
  [UI + "/render.rs", uiRender],
  [UI + "/widgets.rs", uiWidgets],
  ...AREAS.flatMap((area): Array<[string, string]> => [
    [`features/${area}/Cargo.toml`, `[package]\nname = "feature-${area}"\n`],
    [`features/${area}/src/lib.rs`, feature(area)],
    [`features/${area}/src/page.rs`, page(area)],
    [`${HOST}/${area}.rs`, area === "settings" ? settingsUseCase : useCase(area)],
  ]),
  [APP + "/Cargo.toml", '[package]\nname = "codepuppy-desktop"\n\n' + registered],
  [APP + "/src/lib.rs", "pub mod application;\nmod bindings;\nmod shell;\n"],
  [APP + "/src/bindings/mod.rs", "pub mod settings;\n"],
  [APP + "/src/bindings/settings.rs", settingsBinding],
  [HOST + "/mod.rs", `${["frame", "input", ...AREAS].map(name => `mod ${name};`).join("\n")}

pub enum HostError {
    NotConnected(u8),
    Busy,
}

pub struct DesktopHost;
`],
  [HOST + "/frame.rs", frame],
  [HOST + "/input.rs", input],
  [APP + "/src/shell.rs", shell],
  [G8_GATE.file, gateTests + journey],
])

const edit = (file: string, from: string, to: string): Mutation => tree => {
  const raw = tree.get(file) ?? ""
  expect(raw.split(from).length, file + " holds once: " + from).toBe(2)
  return new Map(tree).set(file, raw.replace(from, () => to))
}
const append = (file: string, code: string): Mutation => tree => new Map(tree).set(file, tree.get(file)! + code)
const chain = (...steps: Mutation[]): Mutation => tree => steps.reduce((current, apply) => apply(current), tree)
const messagesOf = (tree: Tree) => collectG8Violations(tree, rules).violations.map(item => item.message)
const drop = (file: string, line: string) => edit(file, line, "")
const lineIn = (tree: Tree, file: string, text: string) => tree.get(file)!.split("\n").findIndex(line => line.includes(text)) + 1

test("a workspace whose seven pages all act and are proven passes", () => {
  expect(messagesOf(complete())).toEqual([])
  expect(checkG8(complete(), rules)).toEqual({ entries: 7, actions: 21, proofs: 12, tests: 12 })
})

test("an action answered with NotConnected fails in every page, with its file and line", () => {
  for (const area of AREAS) {
    const file = `${HOST}/${area}.rs`
    const from = area === "settings" ? "Action::Press => return self.start(window)," : "Action::Press => self.start(window),"
    const tree = edit(file, from, "Action::Press => return Err(HostError::NotConnected(1)),")(complete())
    const line = lineIn(tree, file, "HostError::NotConnected(1)),")
    expect(messagesOf(tree), area).toEqual([`G8 ${file}:${line}: feature-action: FeatureAction::Press of feature-${area} is answered with NotConnected`])
    expect(() => checkG8(tree, rules), area).toThrow(`${file}:${line}: feature-action`)
  }
})

test("however NotConnected is written, an action that always gets it is found", () => {
  const file = HOST + "/account.rs"
  const press = "Action::Press => self.start(window),"
  const cases: Array<[string, Mutation]> = [
    ["the bare answer", edit(file, press, "Action::Press => Err(HostError::NotConnected(1)),")],
    ["after a change of state", edit(file, press, "Action::Press => {\n                self.count(window);\n                return Err(HostError::NotConnected(1));\n            }")],
    ["on both sides of a condition", edit(file, press, "Action::Press => {\n                if self.ready() { Err(HostError::NotConnected(1)) } else { Err(HostError::NotConnected(2)) }\n            }")],
    ["raised with ?", edit(file, press, "Action::Press => {\n                Err(HostError::NotConnected(1))?;\n                self.start(window)\n            }")],
    ["under another name", chain(edit(file, "use super::*;", "use super::*;\nuse super::HostError as Refusal;"), edit(file, press, "Action::Press => Err(Refusal::NotConnected(1)),"))],
    ["through a helper", chain(edit(file, press, "Action::Press => self.later(),"), append(file, "\nimpl DesktopHost {\n    fn later(&self) -> Result<(), HostError> {\n        Err(missing())\n    }\n}\n\nfn missing() -> HostError {\n    HostError::NotConnected(1)\n}\n"))],
    ["in an if let", edit(file, "        match action {", "        if let Action::Press = action {\n            return Err(HostError::NotConnected(1));\n        }\n        match action {")],
  ]
  for (const [name, apply] of cases) {
    expect(messagesOf(apply(complete())), name).toEqual([expect.stringMatching(/account\.rs:\d+: feature-action: FeatureAction::Press of feature-account is answered with NotConnected$/)])
  }
})

test("a choice inside an action may not be disconnected either", () => {
  const file = HOST + "/workspace.rs"
  const arm = edit(file, "Choice::Other => self.stop(window),", "Choice::Other => return Err(HostError::NotConnected(1)),")
  expect(messagesOf(arm(complete()))).toEqual([expect.stringMatching(/workspace\.rs:17: feature-action: Choice::Other of feature-workspace is answered with NotConnected$/)])
  const condition = edit(file, "=> match choice {\n                Choice::Open => self.start(window),\n                Choice::Other => self.stop(window),\n            },",
    "=> {\n                if choice != Choice::Open {\n                    return Err(HostError::NotConnected(1));\n                }\n                self.start(window)\n            }")
  expect(messagesOf(condition(complete()))).toEqual([expect.stringMatching(/workspace\.rs:16: feature-action: FeatureAction::Pick of feature-workspace is answered with NotConnected unless it is Choice::Open$/)])
})

test("an action no arm acts on fails, also where a wildcard keeps the build going", () => {
  const dropped: Array<[string, string, Mutation]> = [
    ...AREAS.filter(area => area !== "settings").map((area): [string, string, Mutation] =>
      [area, area + ".rs:6", edit(`${HOST}/${area}.rs`, "Action::Press => self.start(window),", "_ => Ok(()),")]),
    ["settings", "settings.rs:5", edit(HOST + "/settings.rs", "            Action::Press => return self.start(window),\n", "")],
    ["account", "account.rs:5", edit(HOST + "/account.rs", "Action::Press => self.start(window),", "Action::Press => return Err(HostError::Busy),")],
    ["account", "account.rs:5", edit("features/account/src/lib.rs", "    Press,", "    Press,\n    Renew,")],
    ["settings", "settings.rs:5", edit(APP + "/src/bindings/settings.rs", "Action::Type(text) => store.write(text),", "Action::Type(_) => false,")],
    ["settings", "settings.rs:5", edit(HOST + "/settings.rs", "self.writer.submit(Job { window, action });", "self.writer.wake();")],
  ]
  for (const [area, , apply] of dropped) {
    const found = messagesOf(apply(complete()))
    expect(found.length, area).toBeGreaterThan(0)
    for (const message of found) expect(message).toMatch(new RegExp(`application/${area}\\.rs:\\d+: feature-action: no arm acts on FeatureAction::\\w+ of feature-${area} \\(features/${area}/src/lib\\.rs:\\d+\\)$`))
  }
})

test("a use case that is gone or cannot be read is not taken for one that acts", () => {
  const gone = edit(HOST + "/automation.rs", "action: Action)", "action: u8)")
  expect(messagesOf(gone(complete()))).toContainEqual(expect.stringContaining("no use case of the application takes the actions of feature-automation"))
  const unread = edit(HOST + "/automation.rs", "        match action {", "        self.;\n        match action {")
  expect(messagesOf(unread(complete()))).toContainEqual(expect.stringMatching(/automation\.rs:\d+: feature-action: automation_action cannot be read/))
})

test("a page that matches on ranges is read, and what its arms draw is still judged", () => {
  const file = "features/account/src/page.rs"
  const helper = (last: string) => `
fn sized(bytes: u64) -> Node {
    const KB: u64 = 1024;
    match bytes {
        0..KB => button("account/small", PICK_COMMAND),
        KB..=9_999 | 20_000..=29_999 => button("account/middle", PICK_COMMAND),
        size @ 10_000..20_000 if size > KB => button("account/large", PICK_COMMAND),
        ..=u64::MAX => ${last},
    }
}
`
  const drawn = (last: string) => chain(edit(file, "    column(props)\n", "    column(props, sized(props.names.len() as u64))\n"), append(file, helper(last)))(complete())
  expect(messagesOf(drawn('button("account/huge", PICK_COMMAND)'))).toEqual([])
  expect(messagesOf(drawn('Node::Button { key: "account/huge", command: "account.gone" }')))
    .toEqual([expect.stringMatching(/page\.rs:\d+: feature-action: the page of feature-account draws a control for account\.gone/)])
})

test("a page of unkeyed or foreign nodes fails", () => {
  const file = "features/models/src/page.rs"
  const cases: Array<[Mutation, string]> = [
    [edit(file, 'key: "models/root"', 'key: ""'), "page.rs:25: accessible-view: Node::Column of feature-models has no key"],
    [edit(file, "    column(props)", "    drawn()"), "accessible-view: the view of feature-models builds no keyed Node"],
    [edit(file, "pub fn view(props: &ViewProps) -> Node", "pub fn view(props: &ViewProps) -> String"), "accessible-view: feature-models has no view that answers a codepuppy-ui Node"],
  ]
  for (const [apply, expected] of cases) expect(messagesOf(apply(complete())), expected).toContainEqual(expect.stringContaining(expected))
  // A page of components only: what makes one is given its key first.
  const component = append(UI + "/lib.rs", `
pub struct Stack;

impl Stack {
    pub fn of(key: impl Into<NodeKey>) -> Stack {
        Stack
    }

    pub fn spaced(gap: u8) -> Stack {
        Stack
    }
}
`)
  const built = (made: string, from = "use codepuppy_ui::Stack;") => messagesOf(chain(component,
    edit(file, "    column(props)", "    " + made + ".into()"), edit(file, "use crate::*;", "use crate::*;\n" + from))(complete()))
  const none = expect.stringContaining("accessible-view: the view of feature-models builds no keyed Node")
  expect(built('Stack::of("models/root")')).toEqual([])
  expect(built("Stack::of(ROOT_KEY)")).toEqual([])
  expect(built('Stack::of("")')).toEqual([expect.stringContaining("page.rs:12: accessible-view: Stack::of of feature-models has no key"), none])
  expect(built("Stack::spaced(4)")).toEqual([none])
  expect(built('Stack::of("models/root")', "use elsewhere::Stack;")).toEqual([none])
  const matched = append(file, "\npub fn is_open(node: &Node) -> bool {\n    matches!(node, Node::Column { children, .. } if children.is_empty())\n}\n")
  expect(messagesOf(matched(complete()))).toEqual([])
})

/** Components of codepuppy-ui, each made with the key it is drawn under: a card, a button and a text box. */
const components = append(UI + "/lib.rs", ["Card", "Press", "Field"].map(name => `
pub struct ${name} {
    pub key: NodeKey,
}

impl ${name} {
    pub fn new<T>(key: impl Into<NodeKey>, _: T) -> Node {
        Node::from(Self { key: key.into() })
    }
}

impl Part for ${name} {
    fn role(&self) -> Role {
        Role::${{ Card: "Group", Press: "Button", Field: "Textbox" }[name]}
    }
}
`).join(""))

test("a component is known by the key it is made with, and a text box among them has to take typing", () => {
  const file = "features/models/src/page.rs"
  const made = chain(
    components,
    edit(file, "use codepuppy_ui::{Command, Node};", "use codepuppy_ui::{Card, Command, Field, Node, Press, nodes};"),
    edit(file, "Node::Button { key, command }", "Press::new(key, command)"),
    edit(file, "vec![", "nodes!["),
    edit(file, "        Node::Listbox { key: LIST_KEY, choices: props.names.clone() },\n", ""),
    edit(file, "Node::Textbox { key: DRAFT_KEY, value: String::new() }", "Field::new(DRAFT_KEY, String::new())"),
    edit(file, 'Node::Column { key: "models/root", children }', 'Card::new("models/root", children)'),
  )
  expect(messagesOf(made(complete()))).toEqual([])
  const cases: Array<[Mutation, string]> = [
    [edit(file, 'Card::new("models/root"', 'Card::new(""'), "accessible-view: Card::new of feature-models has no key"],
    [edit(file, "Field::new(DRAFT_KEY", "Field::new(LIST_KEY"), "input-route: the text box LIST_KEY of feature-models takes no typing"],
    [edit("features/models/src/lib.rs", "props.open.then_some(FeatureAction::Pick { choice: Choice::Open })", "None"), "the page of feature-models draws a control for PICK_COMMAND"],
  ]
  for (const [apply, expected] of cases) expect(messagesOf(chain(made, apply)(complete())), expected).toContainEqual(expect.stringContaining(expected))
})

test("the side bar asks for what no page of its own does", () => {
  const action = chain(edit("features/conversation/src/lib.rs", "    Press,", "    Press,\n    Begin,"),
    edit(HOST + "/conversation.rs", "Action::Press => self.start(window),", "Action::Press | Action::Begin => self.start(window),"))
  expect(messagesOf(action(complete()))).toEqual([expect.stringContaining("no control and no key asks for FeatureAction::Begin of feature-conversation")])
  const beside = "use super::*;\nuse feature_conversation::FeatureAction as Action;\n\nimpl DesktopHost {\n    pub fn sidebar_intent(&self, window: u64) {\n        self.conversation_action(window, Action::Begin).ok();\n    }\n}\n"
  const listed = (tree: Tree) => {
    const module = [...tree].find(([file, raw]) => file.startsWith(HOST) && raw.includes("mod conversation;"))![0]
    return chain(edit(module, "mod conversation;", "mod conversation;\nmod sidebar;"), other => new Map(other).set(HOST + "/sidebar.rs", beside))(tree)
  }
  expect(messagesOf(chain(action, listed)(complete()))).toEqual([])
})

test("keys and compositions have to reach the page in front, without waiting for a file", () => {
  const cases: Array<[Mutation, string]> = [
    [edit(APP + "/src/shell.rs", ".on_ime(window_ime)", ""), "shell.rs: input-route: the window registers no on_ime"],
    [edit(APP + "/src/shell.rs", "    shell.host.handle_ime(shell.window, event, tx.focused())", "    false"), "the on_ime of the window does not hand the event to handle_ime"],
    [edit(APP + "/src/shell.rs", ".on_key_capture(typed_key)", ""), "shell.rs: input-route: the window registers no on_key_capture"],
    [edit(APP + "/src/shell.rs", "on_key_capture(typed_key)", "on_key_capture(ignored)"), "the on_key_capture of the window does not hand the event to handle_key"],
    [edit(APP + "/src/shell.rs", "Some(window_key)", "Some(ignored)"), "the on_key of the window does not hand the event to run_key"],
    [append(HOST + "/input.rs", "\nfn remember(text: &str) {\n    std::fs::write(\"draft\", text).ok();\n}\n"), "input-route: std::fs would hold up the window"],
    [append(HOST + "/input.rs", "\nuse std::{net, time};\n"), "input-route: std::net would hold up the window"],
    [append(APP + "/src/bindings/settings.rs", "\nuse std as system;\nfn load() {\n    system::fs::read(\"x\").ok();\n}\n"), "bindings/settings.rs:13: input-route: std::fs would hold up the window"],
  ]
  for (const [apply, expected] of cases) expect(messagesOf(apply(complete())), expected).toContainEqual(expect.stringContaining(expected))
  const tested = append(HOST + "/input.rs", "\n#[cfg(test)]\nmod tests {\n    use std::fs;\n}\n")
  expect(messagesOf(tested(complete()))).toEqual([])
})

test("each control a page draws is taken by its intent_action, and each action is asked for", () => {
  const pick = "        UiIntent::Command(PICK_COMMAND) => props.open.then_some(FeatureAction::Pick { choice: Choice::Open }),\n"
  for (const area of AREAS) {
    const file = `features/${area}/src/lib.rs`
    const unmapped = [
      expect.stringMatching(new RegExp(`${area}/src/lib\\.rs:\\d+: feature-action: no control and no key asks for FeatureAction::Pick of feature-${area}$`)),
      expect.stringMatching(new RegExp(`${area}/src/page\\.rs:\\d+: feature-action: the page of feature-${area} draws a control for PICK_COMMAND, which its intent_action answers with nothing$`)),
    ]
    expect(messagesOf(drop(file, pick)(complete())), area).toEqual(unmapped)
    expect(messagesOf(edit(file, "props.open.then_some(FeatureAction::Pick { choice: Choice::Open })", "None")(complete())), area).toEqual(unmapped)
  }
  const file = "features/account/src/lib.rs"
  const cases: Array<[Mutation, string]> = [
    // Another control still asks for the action; this one is dead all the same.
    [edit(file, "(Command::from_id_str(id) == Some(Command::Start)).then_some(FeatureAction::Press)", "Some(FeatureAction::Press)"), "draws a control for Command::Start"],
    [edit(file, "        UiIntent::Choose { listbox: LIST_KEY, index } => ", "        UiIntent::Choose { listbox: OTHER_KEY, index } => "), "draws a control for LIST_KEY"],
    [edit("features/account/src/page.rs", '"account/pick", PICK_COMMAND', '"account/pick", OTHER_COMMAND'), "draws a control for OTHER_COMMAND"],
    [edit("features/account/src/page.rs", "Node::Button { key, command }", 'Node::Button { key, command: "account.other" }'), "draws a control for account.other"],
    [chain(edit(file, "    Press,", "    Press,\n    Renew,"), edit(HOST + "/account.rs", "Action::Press => self.start(window),", "Action::Press | Action::Renew => self.start(window),")), "no control and no key asks for FeatureAction::Renew"],
    [edit(HOST + "/account.rs", "return self.account_action(window, action);", "return Ok(());"), "account_intent does not hand what intent_action of feature-account answers"],
    [edit(HOST + "/account.rs", "feature_account::intent_action", "feature_models::intent_action"), "account_intent does not hand what intent_action of feature-account answers"],
    [edit(file, "pub fn intent_action", "fn answer"), "feature-account has no intent_action"],
  ]
  const constants = append(file, 'pub const OTHER_COMMAND: &str = Command::Start.id_str();\npub const OTHER_KEY: &str = "account/other";\n')
  for (const [apply, expected] of cases) expect(messagesOf(chain(constants, apply)(complete())), expected).toContainEqual(expect.stringContaining(expected))
  expect(messagesOf(constants(complete()))).toEqual([])
  // An action known to be left over may stay unasked, and may not stay on the list once it is asked for.
  const left = chain(edit("features/conversation/src/lib.rs", "    Press,", "    Press,\n    EditDraft,"),
    edit(HOST + "/conversation.rs", "Action::Press => self.start(window),", "Action::Press | Action::EditDraft => self.start(window),"))
  expect(messagesOf(left(complete()))).toEqual([])
  const again = edit("features/conversation/src/lib.rs", "UiIntent::Choose { .. } => None,", "UiIntent::Choose { .. } => Some(FeatureAction::EditDraft),")
  expect(messagesOf(chain(left, again)(complete()))).toEqual([expect.stringContaining("FeatureAction::EditDraft of feature-conversation is asked for again: take it from UNOFFERED")])
})

test("a control is one of the place of a page that draws it, whatever another place calls by the same name", () => {
  const beside = `use codepuppy_ui::{Node, UiIntent, nodes};

use crate::FeatureAction;

pub const CLOSE_COMMAND: &str = "models.close";

pub struct ViewProps {
    pub open: bool,
}

impl ViewProps {
    fn column(&self) -> Node {
        Node::Column { key: "models/beside", children: nodes![Node::Button { key: "models/close", command: CLOSE_COMMAND }] }
    }
}

pub fn view(props: &ViewProps) -> Node {
    props.column()
}

pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    match intent {
        UiIntent::Command(CLOSE_COMMAND) => props.open.then_some(FeatureAction::Press),
        _ => None,
    }
}
`
  const file = "features/models/src/beside.rs"
  const placed = chain(
    edit("features/models/src/lib.rs", "mod page;", "pub mod beside;\nmod page;"),
    tree => new Map(tree).set(file, beside),
    append(HOST + "/models.rs", `
impl DesktopHost {
    pub fn models_beside_intent(&self, window: u64, intent: UiIntent) -> Result<(), HostError> {
        if let Some(action) = feature_models::beside::intent_action(&self.beside(window), intent) {
            return self.models_action(window, action);
        }
        Ok(())
    }
}
`),
  )
  expect(messagesOf(placed(complete()))).toEqual([])
  const deaf = edit(file, "UiIntent::Command(CLOSE_COMMAND) =>", 'UiIntent::Command("models.other") =>')
  expect(messagesOf(chain(placed, deaf)(complete()))).toEqual([
    expect.stringContaining(file + ":13: feature-action: the page of feature-models draws a control for CLOSE_COMMAND"),
  ])
})

test("a row of the sidebar asks for an action of a page, and only what a press there comes to does", () => {
  const file = HOST + "/sidebar.rs"
  const sidebar = `use super::*;
use feature_account::FeatureAction as AccountAction;

impl DesktopHost {
    pub fn sidebar_intent(&self, window: u64, intent: UiIntent) -> Result<(), HostError> {
        self.pressed(window, intent).map_or(Ok(()), |target| self.go_to(window, target))
    }

    fn go_to(&self, window: u64, target: Target) -> Result<(), HostError> {
        match target {
            Target::Renew => self.account_action(window, AccountAction::Renew),
        }
    }
}
`
  const beside = chain(
    edit("features/account/src/lib.rs", "    Press,", "    Press,\n    Renew,"),
    edit(HOST + "/account.rs", "Action::Press => self.start(window),", "Action::Press | Action::Renew => self.start(window),"),
    edit(HOST + "/mod.rs", "mod input;", "mod input;\nmod sidebar;"),
    tree => new Map(tree).set(file, sidebar))
  expect(messagesOf(beside(complete()))).toEqual([])
  const unasked = [expect.stringMatching(/account\/src\/lib\.rs:\d+: feature-action: no control and no key asks for FeatureAction::Renew of feature-account$/)]
  const cases: Array<[string, Mutation]> = [
    ["the row does nothing", edit(file, "self.account_action(window, AccountAction::Renew)", "Ok(())")],
    ["no press comes to it", edit(file, "self.go_to(window, target)", "Ok(())")],
    ["it is no use case of the sidebar", edit(file, "pub fn sidebar_intent", "pub fn renew_at_midnight")],
  ]
  for (const [name, apply] of cases) expect(messagesOf(chain(beside, apply)(complete())), name).toEqual(unasked)
})

test("an arm that does nothing acts on nothing, whatever stands around it", () => {
  const file = HOST + "/account.rs"
  const press = "Action::Press => self.start(window),"
  const dead = /feature-action: (?:no arm acts on FeatureAction::Press of feature-account|FeatureAction::Press of feature-account is answered with Ok and nothing is done)/
  // The use case first gives each action what the window showed, which acts on none of them.
  const rebuilt = edit(file, "            return self.account_action(window, action);",
    "            let action = match action {\n                Action::Press => Action::Press,\n                Action::Type(text) => Action::Type(text.trim().to_owned()),\n                other => other,\n            };\n            return self.account_action(window, action);")
  const helper = append(file, "\nimpl DesktopHost {\n    fn begin(&self, window: u64) -> Result<(), HostError> {\n        self.begun(window)\n    }\n\n    fn begun(&self, _: u64) -> Result<(), HostError> {\n        Ok(())\n    }\n}\n")
  const cases: Array<[string, Mutation]> = [
    ["the bare answer", edit(file, press, "Action::Press => Ok(()),")],
    ["returned", edit(file, press, "Action::Press => return Ok(()),")],
    ["behind an arm that hands the action on", chain(rebuilt, edit(file, press, "Action::Press => return Ok(()),"))],
    ["behind a press of an earlier page", edit(file, press, "Action::Press if self.is_late(window) => return Ok(()),\n            Action::Press => Ok(()),")],
    ["with a value that is dropped", edit(file, press, "Action::Press => {\n                let _ = window;\n                Ok(())\n            }")],
    ["by a refusal", edit(file, press, "Action::Press => Err(HostError::Busy),")],
    ["through a helper that does nothing", chain(helper, edit(file, press, "Action::Press => self.begin(window),"))],
  ]
  for (const [name, apply] of cases) expect(messagesOf(apply(complete())), name).toEqual([expect.stringMatching(dead)])
  expect(messagesOf(rebuilt(complete()))).toEqual([])
  // What the action carries may go on by itself, and an action that was acted on may be left out further down.
  const carried = edit(file, "            Action::Type(text) => {", "            Action::Type(text) if self.is_open(window) => text,\n            Action::Type(text) => {")
  expect(messagesOf(carried(complete()))).toEqual([])
  const later = edit(file, "        match action {", "        if let Action::Press = action {\n            return self.start(window);\n        }\n        match action {")
  expect(messagesOf(chain(later, edit(file, press, "Action::Press => return Ok(()),"))(complete()))).toEqual([])
})

test("an action nested in an action is held to the same", () => {
  const lib = "features/models/src/lib.rs", file = HOST + "/models.rs"
  const nested = chain(
    edit(lib, "    Press,", "    Press,\n    Row(RowAction),"),
    append(lib, "pub enum RowAction {\n    Edit,\n    Remove,\n}\n"),
    edit(lib, "        UiIntent::Choose { .. } => None,", '        UiIntent::Choose { listbox: "models/rows", index: 0 } => Some(FeatureAction::Row(RowAction::Edit)),\n        UiIntent::Choose { .. } => Some(FeatureAction::Row(RowAction::Remove)),'),
    edit(file, "Action::Press => self.start(window),", "Action::Press => self.start(window),\n            Action::Row(row) => self.row_action(window, row),"),
    append(file, "\nimpl DesktopHost {\n    fn row_action(&self, window: u64, row: feature_models::RowAction) -> Result<(), HostError> {\n        match row {\n            feature_models::RowAction::Edit => self.edit(window),\n            feature_models::RowAction::Remove => self.remove(window),\n        }\n    }\n}\n"),
  )
  expect(messagesOf(nested(complete()))).toEqual([])
  const idle = edit(file, "RowAction::Remove => self.remove(window),", "RowAction::Remove => Ok(()),")
  expect(messagesOf(chain(nested, idle)(complete()))).toEqual([expect.stringContaining("RowAction::Remove of feature-models is answered with Ok and nothing is done")])
  const unasked = edit(lib, "Some(FeatureAction::Row(RowAction::Remove))", "None")
  expect(messagesOf(chain(nested, unasked)(complete()))).toEqual([expect.stringContaining("no control and no key asks for RowAction::Remove of feature-models")])
})

test("each surface draws its own page and hands presses to its own use case", () => {
  const surfaces = Object.entries(PRODUCT_ENTRIES)
  for (const [idx, [area, surface]] of surfaces.entries()) {
    const other = surfaces[(idx + 1) % surfaces.length]![0]
    const draws = `            Surface::${surface} => feature_${area}::view(&self.props(window)),`
    const takes = `        Surface::${surface} => render_node(&page, |shell, intent| shell.host.${area}_intent(shell.window, intent)),`
    expect(messagesOf(edit(HOST + "/frame.rs", draws, draws.replace(`feature_${area}`, `feature_${other}`))(complete())), area)
      .toEqual([expect.stringMatching(new RegExp(`frame\\.rs:\\d+: surface-route: Surface::${surface} is answered with view of feature-${other}$`))])
    expect(messagesOf(edit(APP + "/src/shell.rs", takes, takes.replace(`${area}_intent`, `${other}_intent`))(complete())), area)
      .toEqual([expect.stringMatching(new RegExp(`shell\\.rs:\\d+: surface-route: Surface::${surface} is answered with ${other}_intent of feature-${other}$`))])
    expect(messagesOf(drop(HOST + "/frame.rs", draws + "\n".repeat(idx < surfaces.length - 1 ? 1 : 0))(complete())), area).toEqual([expect.stringContaining(`no window draws Surface::${surface} with the view of feature-${area}`)])
    expect(messagesOf(drop(APP + "/src/shell.rs", takes)(complete())), area).toEqual([expect.stringContaining(`no window hands the presses of Surface::${surface} to ${area}_intent`)])
  }
  const typed = edit(HOST + "/input.rs", "Surface::Conversation => focused == Some(feature_conversation::COMPOSER)", "Surface::Settings => focused == Some(feature_conversation::COMPOSER)")
  expect(messagesOf(typed(complete()))).toEqual([expect.stringMatching(/input\.rs:\d+: surface-route: Surface::Settings is answered with COMPOSER of feature-conversation$/)])
  const asked = edit(HOST + "/input.rs", '.surface == Surface::Models && focused == Some("models/note")', ".surface == Surface::Account && focused == Some(feature_models::LIST_KEY)")
  expect(messagesOf(asked(complete()))).toEqual([expect.stringMatching(/input\.rs:\d+: surface-route: Surface::Account is answered with LIST_KEY of feature-models$/)])
})

test("each text that can be edited takes compositions, commits and typed characters", () => {
  const file = HOST + "/input.rs"
  const commit = "        if let Ime::Commit(text) = event {\n            self.models_action(window, ModelsAction::Type(text.clone())).ok();\n        }\n"
  const typed = "                Key::Text(text) => Some(ModelsAction::Type(text.clone())),\n"
  const cases: Array<[Mutation, string]> = [
    [drop(file, commit), "handle_ime does nothing with Ime::Commit in the text draft_focused finds"],
    [edit(file, "Ime::Preedit(text, ..) => Some((!text.is_empty()).then(|| text.clone())),", "Ime::Preedit(..) => None,"), "handle_ime does nothing with Ime::Preedit in the text draft_focused finds"],
    [drop(file, "        self.windows.get(window).preedit = preedit;\n"), "handle_ime does nothing with Ime::Preedit in the text draft_focused finds"],
    // The other field still takes them, which says nothing about the composer.
    [edit(file, "            if let Ime::Commit(note) = event {", "            if let Ime::Disabled = event {"), "handle_ime does nothing with Ime::Commit in the text note_focused finds"],
    [edit(file, 'Ime::Preedit(text, ..) => text.as_str(),', 'Ime::Preedit(..) => "",'), "handle_ime does nothing with Ime::Preedit in the text note_focused finds"],
    [drop(file, typed), "handle_key does nothing with Key::Text in the text draft_focused finds"],
    [edit(file, typed, "                Key::Text(_) => None,\n"), "handle_key does nothing with Key::Text in the text draft_focused finds"],
    [edit(file, "if let Key::Text(note) = &event.key {", "if let Key::Paste(note) = &event.key {"), "handle_key does nothing with Key::Text in the text note_focused finds"],
    [edit(file, "        let typing = self.draft_focused(window, focused);\n", "        let typing = false;\n"), "handle_key passes over the text draft_focused finds, which handle_ime edits"],
    [drop(file, "            Surface::Conversation => focused == Some(feature_conversation::COMPOSER),\n"), "the text box COMPOSER of feature-conversation takes no typing"],
    [edit(file, "feature_models::DRAFT_KEY", "feature_models::LIST_KEY"), "the text box DRAFT_KEY of feature-models takes no typing"],
    [edit("features/account/src/page.rs", "        Node::Listbox {", '        Node::TextInput { key: LIST_KEY, value: String::new(), editable: props.open },\n        Node::Listbox {'), "the text box LIST_KEY of feature-account takes no typing"],
  ]
  for (const [apply, expected] of cases) expect(messagesOf(apply(complete())), expected).toContainEqual(expect.stringContaining(expected))
  // The use case that has the draft keeps the composition in its own file.
  const kept = chain(
    edit(file, "        self.windows.get(window).preedit = preedit;\n", "        self.core.borrow_mut().compose_draft(window, preedit);\n"),
    append(HOST + "/frame.rs", "\nimpl HostCore {\n    pub(super) fn compose_draft(&mut self, window: u64, composing: Option<String>) {\n        if let Some(part) = self.own(window) {\n            part.preedit = composing;\n        }\n    }\n}\n"))
  expect(messagesOf(kept(complete()))).toEqual([])
  const lost = "handle_ime does nothing with Ime::Preedit in the text draft_focused finds"
  for (const apply of [
    drop(file, "        self.core.borrow_mut().compose_draft(window, preedit);\n"),
    edit(HOST + "/frame.rs", "part.preedit = composing;", "part.preedit = None;"),
    edit(HOST + "/frame.rs", "part.preedit = composing;", "log(composing);"),
    edit(file, "compose_draft(window, preedit)", "compose_draft(window, None)"),
    append(HOST + "/frame.rs", "\nimpl Other {\n    fn compose_draft(&mut self, _window: u64, _composing: Option<String>) {}\n}\n"),
  ]) expect(messagesOf(chain(kept, apply)(complete()))).toContainEqual(expect.stringContaining(lost))
  const read = edit("features/account/src/page.rs", "        Node::Listbox {", '        Node::TextInput { key: LIST_KEY, value: String::new(), editable: false },\n        Node::Listbox {')
  expect(messagesOf(read(complete()))).toEqual([])
})

test("a text box reaches a screen reader as a text input and not as a group", () => {
  const box = /accessible-view: Node::Textbox is drawn without a keyed text_input of Rune, so a screen reader finds a group and no text input$/
  const widgets = UI + "/widgets.rs"
  const cases: Array<[string, Mutation, unknown]> = [
    ["an element with a role of its own", edit(widgets, "text_input(&TextEdit::new(content)).key(key)", 'col().key(key).role("textbox")'), box],
    ["a text input that is made a group", edit(widgets, ".key(key).label(content)", ".key(key).role(Role::Group.aria()).label(content)"), box],
    ["a group by the one that calls it", edit(widgets, ".tab_index(-1)", '.role("group")'), box],
    ["out of the tree", edit(widgets, ".tab_index(-1)", ".a11y_hidden()"), box],
    ["without the key of the field", edit(widgets, "text_input(&TextEdit::new(content)).key(key)", "text_input(&TextEdit::new(content))"), box],
    ["another text_input than that of Rune", edit(widgets, "use rune::{El, TextEdit, col, text, text_input};", "use rune::{El, TextEdit, col, text};\n\nfn text_input(_: &TextEdit) -> El {\n    col()\n}"), box],
    ["one of two drawings", edit(widgets, "published(key, content).read_only(true)", "col().key(key)"), /Node::TextInput is drawn without a keyed text_input of Rune/],
    ["no drawing at all", drop(UI + "/render.rs", "        Node::Textbox { key, value } => composer_box(key, value),\n"), /codepuppy-ui draws no Node::Textbox$/],
    ["the name of the role", edit(UI + "/lib.rs", 'Self::Textbox => "textbox"', 'Self::Textbox => "group"'), /lib\.rs:\d+: accessible-view: Role::Textbox is not a textbox by Role::aria$/],
    ["the role of the node", edit(UI + "/lib.rs", "Self::Textbox { .. } | Self::TextInput { .. } => Role::Textbox", "Self::Textbox { .. } | Self::TextInput { .. } => Role::Group"), /lib\.rs:\d+: accessible-view: Node::Textbox is not a textbox by Node::role$/],
  ]
  for (const [name, apply, expected] of cases) expect(messagesOf(apply(complete())), name).toContainEqual(expect.stringMatching(expected as RegExp))
})

test("components that draw one another under one name stay bounded by the memoized walk", () => {
  // A call of `draw` may mean any of them; without the fixed-point memo, walking ten cyclic `draw` functions explodes.
  const parts = Array.from({ length: 10 }, (_, idx) => `\npub struct Part${idx};\n\nimpl Part${idx} {\n    pub fn draw() -> El {\n        col().child(Part${(idx + 1) % 10}::draw())\n    }\n}\n`).join("")
  const drawn = (box: string) => chain(
    append(UI + "/widgets.rs", parts),
    edit(UI + "/render.rs", "Node::Textbox { key, value } => composer_box(key, value),", `Node::Textbox { key, value } => col().child(Part0::draw()).child(${box}),`),
  )(complete())
  const good = collectG8Violations(drawn("composer_box(key, value)"), rules)
  const bad = collectG8Violations(drawn("text(value)"), rules)
  expect(good.violations).toEqual([])
  expect(bad.violations.map(item => item.message)).toEqual([expect.stringContaining("Node::Textbox is drawn without a keyed text_input of Rune")])
  expect(good.textInputVisits).toBeLessThanOrEqual(200)
  expect(bad.textInputVisits).toBeLessThanOrEqual(200)
})

test("a use case may turn away a command that is not of its page", () => {
  const file = HOST + "/account.rs"
  const start = "        if let Some(action) = feature_account::intent_action(&self.props(window), intent) {"
  const handed = "            return self.account_action(window, action);\n        }\n        Ok(())"
  const cases: Array<[string, Mutation]> = [
    ["what is left over", edit(file, handed, handed.replace("Ok(())", "Err(HostError::NotConnected(1))"))],
    ["a guard before the page is asked", edit(file, start, "        if !self.knows(intent) {\n            return Err(HostError::NotConnected(1));\n        }\n" + start)],
    ["a command of another page", edit(file, start, "        match intent {\n            UiIntent::Command(feature_models::PICK_COMMAND) => return Err(HostError::NotConnected(1)),\n            UiIntent::Command(id) if Command::from_id_str(id).is_none() => return Err(HostError::NotConnected(1)),\n            _ => {}\n        }\n" + start)],
    ["a let that finds no action", edit(file, start + "\n" + handed, "        let Some(action) = feature_account::intent_action(&self.props(window), intent) else {\n            return Err(HostError::NotConnected(1));\n        };\n        self.account_action(window, action)")],
    ["a match on the answer of the page", edit(file, start + "\n" + handed, "        match feature_account::intent_action(&self.props(window), intent) {\n            Some(action) => self.account_action(window, action),\n            None => Err(HostError::NotConnected(1)),\n        }")],
  ]
  for (const [name, apply] of cases) expect(messagesOf(apply(complete())), name).toEqual([])
})

test("the proof counts only while its target runs and no test is skipped", () => {
  const manifest = APP + "/Cargo.toml"
  const cases: Array<[Mutation, string]> = [
    [edit(manifest, registered, ""), "the test target " + G8_GATE.target + " is not registered"],
    [edit(manifest, registered, registered + "test = false\n"), "is not run by default"],
    [edit(manifest, registered, registered + 'required-features = ["slow"]\n'), "is not run by default"],
    [edit(manifest, G8_GATE.file, "tests/integration/other.rs"), "does not run " + G8_GATE.file],
    [tree => { const copy = new Map(tree); copy.delete(G8_GATE.file); return copy }, "the test file is missing"],
    [append(G8_GATE.file, "#[cfg(unix)]\n#[test]\nfn more() {}\n"), "a gate test may not be compiled conditionally"],
  ]
  for (const [apply, expected] of cases) expect(() => checkG8(apply(complete()), rules), expected).toThrow(expected)
  const elsewhere = { target: "entrypoints", file: "tests/scenarios/entrypoints.rs" }
  const moved = new Map(complete()).set(elsewhere.file, gateTests + journey).set(manifest, '[package]\nname = "codepuppy-desktop"\n\n[[test]]\nname = "entrypoints"\npath = "../../tests/scenarios/entrypoints.rs"\n')
  expect(collectG8Violations(moved, rules, elsewhere).violations).toEqual([])
})

test("each part of the proof is missed when its test is skipped, renamed away or asserts nothing", () => {
  const proofs = new Map([
    ...AREAS.map(area => [`the_${area}_entry_is_used_from_its_window`, `the ${area} page is opened in a real window`] as const),
    ["chinese_is_composed_committed_and_withdrawn", "a Chinese composition is shown, committed and withdrawn"],
    ["the_keyboard_and_the_screen_reader_reach_the_controls", "the keyboard reaches the controls"],
    ["a_window_leaves_the_other_alone", "what one window does leaves the other as it was"],
    ["a_fault_is_said_in_its_window", "a fault is said in the window it happened in"],
    [JOURNEY, "one user goes from an own model"],
  ])
  for (const [name, settles] of proofs) {
    const head = "#[test]\nfn " + name + "()"
    const ignored = messagesOf(edit(G8_GATE.file, head, "#[test]\n#[ignore]\nfn " + name + "()")(complete()))
    expect(ignored, name).toEqual([expect.stringMatching(/g8\.rs:\d+: gate-test: a gate test may not be #\[ignore\]d$/), expect.stringContaining("proof: no test of its own proves that " + settles)])
    expect(messagesOf(edit(G8_GATE.file, head, "fn " + name + "()")(complete())), name).toEqual([expect.stringContaining(settles)])
    const silent: Mutation = tree => {
      const [before, rest] = tree.get(G8_GATE.file)!.split(head) as [string, string]
      const end = rest.indexOf("\n}\n")
      return new Map(tree).set(G8_GATE.file, before + head + rest.slice(0, end).replaceAll(/assert(?:_eq)?!/g, "note!") + rest.slice(end))
    }
    expect(messagesOf(silent(complete())), name).toEqual([expect.stringContaining(settles)])
  }
  // A test that only passes by a page, or asserts nothing for certain, is no proof of it either.
  const alone = edit(G8_GATE.file, "let second = runtime(host.open_window(Surface::Models));", "let second = &first;")
  expect(messagesOf(alone(complete()))).toEqual([expect.stringContaining("open_window twice")])
  const latin = edit(G8_GATE.file, 'Ime::Commit(String::from("你好"))', 'Ime::Commit(String::from("hello"))')
  expect(messagesOf(chain(latin, edit(G8_GATE.file, 'assert_eq!(draft(&rt), "你好");', 'assert_eq!(draft(&rt), "hello");'))(complete()))).toEqual([expect.stringContaining("a Chinese composition")])
})

test("a test that may leave early proves nothing", () => {
  const press = '    press(&mut rt, "models/start");\n'
  const start = "fn the_models_entry_is_used_from_its_window() {\n"
  const missing = expect.stringContaining("no test of its own proves that the models page is opened in a real window")
  const early = expect.stringMatching(/c5_product_entrypoints_g8\.rs:\d+: gate-test: the_models_entry_is_used_from_its_window may return early/)
  const entry = (from: string, to: string) => edit(G8_GATE.file, from, to)
  expect(messagesOf(entry(start, start + "    return;\n")(complete()))).toEqual([early, missing])
  expect(messagesOf(entry(press, press + "    return;\n")(complete()))).toEqual([early, missing])
  // Where it depends on the computer, the assertions are still not certain.
  expect(messagesOf(entry(start, start + '    if std::env::var_os("CI").is_some() {\n        return;\n    }\n')(complete()))).toEqual([early])
  expect(messagesOf(entry(start, start + "    let Some(_) = display() else { return };\n")(complete()))).toEqual([early])
  const silent: Array<[string, Mutation]> = [
    ["behind a panic", entry(press, press + '    todo!("later");\n')],
    ["in a branch that never runs", chain(entry(press, press + "    if false {\n"), entry('assert!(rt.find("models/started").is_some());\n}', 'assert!(rt.find("models/started").is_some());\n    }\n}'))],
    ["in a closure nobody calls", entry('    assert!(rt.find("models/started").is_some());', '    let _ = || assert!(rt.find("models/started").is_some());')],
    ["before the page is used", chain(drop(G8_GATE.file, press), entry('    assert!(rt.find("models/started").is_some());\n', '    assert!(rt.find("models/started").is_some());\n' + press))],
    ["in some builds", entry('    assert!(rt.find("models/started").is_some());', '    #[cfg(windows)]\n    assert!(rt.find("models/started").is_some());')],
  ]
  for (const [name, apply] of silent) expect(messagesOf(apply(complete())), name).toEqual([missing])
  // A closure may return: that leaves the closure.
  expect(messagesOf(entry(press, press + "    let settled = |rt: &Runtime| { return rt.settled(); };\n")(complete()))).toEqual([])
})

test("each entry has a test of its own, which uses the controls of that page", () => {
  const models = "the_models_entry_is_used_from_its_window"
  const missing = expect.stringContaining("no test of its own proves that the models page is opened in a real window")
  const cases: Array<[string, Mutation]> = [
    ["a test that happens to visit the page", edit(G8_GATE.file, `fn ${models}()`, "fn a_page_is_used_from_its_window()")],
    ["a window on another page", edit(G8_GATE.file, `fn ${models}() {\n    let mut rt = runtime(host().open_window(Surface::Models));`, `fn ${models}() {\n    let mut rt = runtime(host().open_window(Surface::Account));`)],
    ["a control of another page", edit(G8_GATE.file, 'press(&mut rt, "models/start");', 'press(&mut rt, "account/pick");')],
    ["the calls of the host behind the page", edit(G8_GATE.file, 'press(&mut rt, "models/start");', "host.models_action(1, Action::Press);")],
  ]
  for (const [name, apply] of cases) expect(messagesOf(apply(complete())), name).toEqual([missing])
  // One test for two entries is one proof.
  const merged = chain(edit(G8_GATE.file, entryTest("account", "Account"), ""), edit(G8_GATE.file, `fn ${models}() {\n`, "fn the_models_entry_and_the_account_entry_are_used() {\n    let mut rt = runtime(host().open_window(Surface::Account));\n    press(&mut rt, \"account/start\");\n"))
  expect(messagesOf(merged(complete()))).toHaveLength(1)
  // Keys of the page may come as its constants, and the action through a helper of the file.
  const helped = chain(edit(G8_GATE.file, 'press(&mut rt, "conversation/start");', 'fill(&mut rt, COMPOSER, "hello");'),
    append(G8_GATE.file, "use feature_conversation::COMPOSER;\n\nfn fill(rt: &mut Runtime, key: &str, text: &str) {\n    press(rt, key);\n    type_text(rt, text);\n}\n"))
  expect(messagesOf(helped(complete()))).toEqual([])
})

test("the journey of HC-05 counts among the entries or as a scenario of its own", () => {
  const settles = "no test of its own proves that one user goes from an own model"
  const manifest = APP + "/Cargo.toml"
  const gone = edit(G8_GATE.file, journey, "")
  expect(messagesOf(gone(complete()))).toEqual([expect.stringContaining(`${G8_GATE.file}:1: proof: ${settles}`)])
  const entry = `\n[[test]]\nname = "${HC05_GATE.target}"\npath = "../../${HC05_GATE.file}"\n`
  const scenario: Mutation = tree => new Map(tree).set(HC05_GATE.file, journey)
  const moved = chain(gone, scenario, append(manifest, entry))
  expect(checkG8(moved(complete()), rules)).toEqual({ entries: 7, actions: 21, proofs: 12, tests: 12 })
  const cases: Array<[string, Mutation, string[]]> = [
    ["a file nobody runs", chain(gone, scenario), ["the test target hc05_full_journey is not registered"]],
    ["a target without its file", chain(gone, append(manifest, entry)), ["the test file is missing", settles]],
    ["a target that is left out", chain(gone, scenario, append(manifest, entry + "test = false\n")), ["the test target hc05_full_journey is not run by default"]],
    ["an early return", chain(moved, edit(HC05_GATE.file, `fn ${JOURNEY}() {\n`, `fn ${JOURNEY}() {\n    return;\n`)), [JOURNEY + " may return early", settles]],
    ["a surface left out", chain(moved, edit(HC05_GATE.file, "Surface::Workspace, ", "")), [settles]],
    ["no restart", chain(moved, edit(HC05_GATE.file, "    host.shutdown();\n", "")), [settles]],
  ]
  for (const [name, apply, expected] of cases) expect(messagesOf(apply(complete())), name).toEqual(expected.map(text => expect.stringContaining(text)))
})

const real = readWorkspaceSources(join(resolve(import.meta.dir, "../.."), "codepuppy-desktop"))
test.if(real.size > 0)("the real workspace holds", () => {
  const { layers } = require("./baseline/architecture.json") as { layers: Record<string, string[]> }
  const named = new Map(Object.entries(layers).flatMap(([layer, names]) => names.map(name => [name, layer] as const)))
  const { violations, actions } = collectG8Violations(real, { layers: named as never })
  expect(actions).toBeGreaterThanOrEqual(99)
  expect(violations.map(item => item.message)).toEqual([])
})
