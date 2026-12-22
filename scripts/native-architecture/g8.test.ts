// The G8 gate over a small workspace that has all of it, and over that workspace with one defect at a time. Run with
// `bun test ./scripts/native-architecture/g8.test.ts`.
import { expect, test } from "bun:test"
import { join, resolve } from "node:path"
import { checkG8, collectG8Violations, G8_GATE, PRODUCT_ENTRIES } from "./g8"
import { readWorkspaceSources } from "./rules"

type Tree = Map<string, string>
type Mutation = (tree: Tree) => Tree
const APP = "apps/desktop"
const HOST = APP + "/src/application"
const AREAS = Object.keys(PRODUCT_ENTRIES)
const layers = new Map<string, "ui" | "feature" | "application">([
  ["codepuppy-ui", "ui"], ["codepuppy-desktop", "application"], ...AREAS.map(area => ["feature-" + area, "feature"] as const),
])
const rules = { layers }

const feature = (area: string) => `use codepuppy_ui::Node;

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

mod page;
pub use page::{ViewProps, view};
// ${area}
`
const page = (area: string) => `use codepuppy_ui::Node;

pub struct ViewProps;

pub fn view(props: &ViewProps) -> Node {
    column(props)
}

fn column(_: &ViewProps) -> Node {
    Node::Column { key: "${area}/root", children: Vec::new() }
}
`
const useCase = (area: string) => `use super::*;
use feature_${area}::{Choice, FeatureAction as Action};

impl DesktopHost {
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

impl DesktopHost {
    fn draft_focused(&self, window: u64, focused: Option<&str>) -> bool {
        self.windows.get(window).surface == Surface::Models && focused.is_some()
    }

    pub fn handle_ime(&self, window: u64, event: &Ime, focused: Option<&str>) -> bool {
        if !self.draft_focused(window, focused) {
            return false;
        }
        match event {
            Ime::Preedit(text, ..) => self.compose(window, text),
            Ime::Commit(text) => self.append(window, text),
            _ => return false,
        }
        true
    }

    pub fn handle_key(&self, window: u64, event: &KeyEvent, focused: Option<&str>) -> bool {
        self.draft_focused(window, focused) && self.append(window, &event.text)
    }
}
`
const shell = `impl WindowShell {
    pub fn app(self) -> App<WindowShell> {
        let mut spec = AppSpec::new(window_view);
        spec.on_key = Some(window_key);
        spec.with_state(self).on_ime(window_ime)
    }
}

pub fn window_view(shell: &WindowShell) -> El {
    frame(shell).on_key(|shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx| {
        shell.host.handle_key(shell.window, event, tx.focused())
    })
}

fn window_ime(shell: &mut WindowShell, event: &Ime, tx: &mut Tx) -> bool {
    shell.host.handle_ime(shell.window, event, tx.focused())
}

fn window_key(shell: &mut WindowShell, event: &KeyEvent, tx: &mut Tx) -> bool {
    shell.host.handle_key(shell.window, event, tx.focused())
}
`
const entryTest = (area: string, surface: string) => `#[test]
fn the_${area}_page_is_used_from_its_window() {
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
const registered = `[[test]]\nname = "${G8_GATE.target}"\npath = "../../${G8_GATE.file}"\n`

const complete = (): Tree => new Map([
  ["Cargo.toml", "[workspace]\n"],
  ["crates/codepuppy-ui/Cargo.toml", '[package]\nname = "codepuppy-ui"\n'],
  ["crates/codepuppy-ui/src/lib.rs", "pub enum Node {\n    Column { key: &'static str, children: Vec<Node> },\n    Text { key: &'static str },\n}\n"],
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
  [HOST + "/mod.rs", `${["input", ...AREAS].map(name => `mod ${name};`).join("\n")}

pub enum HostError {
    NotConnected(u8),
    Busy,
}

pub struct DesktopHost;
`],
  [HOST + "/input.rs", input],
  [APP + "/src/shell.rs", shell],
  [G8_GATE.file, gateTests],
])

const edit = (file: string, from: string, to: string): Mutation => tree => {
  const raw = tree.get(file) ?? ""
  expect(raw.split(from).length, file + " holds once: " + from).toBe(2)
  return new Map(tree).set(file, raw.replace(from, () => to))
}
const append = (file: string, code: string): Mutation => tree => new Map(tree).set(file, tree.get(file)! + code)
const chain = (...steps: Mutation[]): Mutation => tree => steps.reduce((current, apply) => apply(current), tree)
const messagesOf = (tree: Tree) => collectG8Violations(tree, rules).violations.map(item => item.message)
const lineIn = (tree: Tree, file: string, text: string) => tree.get(file)!.split("\n").findIndex(line => line.includes(text)) + 1

test("a workspace whose seven pages all act and are proven passes", () => {
  expect(messagesOf(complete())).toEqual([])
  expect(checkG8(complete(), rules)).toEqual({ entries: 7, actions: 21, proofs: 11, tests: 11 })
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
  expect(messagesOf(arm(complete()))).toEqual([expect.stringMatching(/workspace\.rs:10: feature-action: Choice::Other of feature-workspace is answered with NotConnected$/)])
  const condition = edit(file, "=> match choice {\n                Choice::Open => self.start(window),\n                Choice::Other => self.stop(window),\n            },",
    "=> {\n                if choice != Choice::Open {\n                    return Err(HostError::NotConnected(1));\n                }\n                self.start(window)\n            }")
  expect(messagesOf(condition(complete()))).toEqual([expect.stringMatching(/workspace\.rs:9: feature-action: FeatureAction::Pick of feature-workspace is answered with NotConnected unless it is Choice::Open$/)])
})

test("an action no arm acts on fails, also where a wildcard keeps the build going", () => {
  const dropped: Array<[string, string, Mutation]> = [
    ...AREAS.filter(area => area !== "settings").map((area): [string, string, Mutation] =>
      [area, area + ".rs:6", edit(`${HOST}/${area}.rs`, "Action::Press => self.start(window),", "_ => Ok(()),")]),
    ["settings", "settings.rs:5", edit(HOST + "/settings.rs", "            Action::Press => return self.start(window),\n", "")],
    ["account", "account.rs:5", edit(HOST + "/account.rs", "Action::Press => self.start(window),", "Action::Press => Ok(()),")],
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

test("a page of unkeyed or foreign nodes fails", () => {
  const file = "features/models/src/page.rs"
  const cases: Array<[Mutation, string]> = [
    [edit(file, 'key: "models/root"', 'key: ""'), "page.rs:10: accessible-view: Node::Column of feature-models has no key"],
    [edit(file, 'Node::Column { key: "models/root", children: Vec::new() }', "drawn()"), "accessible-view: the view of feature-models builds no keyed Node"],
    [edit(file, "pub fn view(props: &ViewProps) -> Node", "pub fn view(props: &ViewProps) -> String"), "accessible-view: feature-models has no view that answers a codepuppy-ui Node"],
  ]
  for (const [apply, expected] of cases) expect(messagesOf(apply(complete())), expected).toContainEqual(expect.stringContaining(expected))
  const matched = append(file, "\npub fn is_open(node: &Node) -> bool {\n    matches!(node, Node::Column { children, .. } if children.is_empty())\n}\n")
  expect(messagesOf(matched(complete()))).toEqual([])
})

test("keys and compositions have to reach the page in front, without waiting for a file", () => {
  const cases: Array<[Mutation, string]> = [
    [edit(APP + "/src/shell.rs", ".on_ime(window_ime)", ""), "shell.rs: input-route: the window registers no on_ime"],
    [edit(APP + "/src/shell.rs", "    shell.host.handle_ime(shell.window, event, tx.focused())", "    false"), "the on_ime of the window does not hand the event to handle_ime"],
    [edit(APP + "/src/shell.rs", "Some(window_key)", "Some(ignored)"), "the on_key of the window does not hand the event to handle_key"],
    [edit(HOST + "/input.rs", "Ime::Preedit(text, ..) => self.compose(window, text),", "Ime::Preedit(..) => {}"), "input.rs:8: input-route: handle_ime does nothing with Ime::Preedit"],
    [edit(HOST + "/input.rs", "            Ime::Commit(text) => self.append(window, text),\n", ""), "handle_ime does nothing with Ime::Commit"],
    [edit(HOST + "/input.rs", ".surface == Surface::Models", ".ready"), "handle_key does not ask which page is in front"],
    [append(HOST + "/input.rs", "\nfn remember(text: &str) {\n    std::fs::write(\"draft\", text).ok();\n}\n"), "input-route: std::fs would hold up the window"],
    [append(HOST + "/input.rs", "\nuse std::{net, time};\n"), "input-route: std::net would hold up the window"],
    [append(APP + "/src/bindings/settings.rs", "\nuse std as system;\nfn load() {\n    system::fs::read(\"x\").ok();\n}\n"), "bindings/settings.rs:13: input-route: std::fs would hold up the window"],
  ]
  for (const [apply, expected] of cases) expect(messagesOf(apply(complete())), expected).toContainEqual(expect.stringContaining(expected))
  const tested = append(HOST + "/input.rs", "\n#[cfg(test)]\nmod tests {\n    use std::fs;\n}\n")
  expect(messagesOf(tested(complete()))).toEqual([])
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
  const moved = new Map(complete()).set(elsewhere.file, gateTests).set(manifest, '[package]\nname = "codepuppy-desktop"\n\n[[test]]\nname = "entrypoints"\npath = "../../tests/scenarios/entrypoints.rs"\n')
  expect(collectG8Violations(moved, rules, elsewhere).violations).toEqual([])
})

test("each part of the proof is missed when its test is skipped, renamed away or asserts nothing", () => {
  const proofs = new Map([
    ...AREAS.map(area => [`the_${area}_page_is_used_from_its_window`, `the ${area} page is opened in a real window`] as const),
    ["chinese_is_composed_committed_and_withdrawn", "a Chinese composition is shown, committed and withdrawn"],
    ["the_keyboard_and_the_screen_reader_reach_the_controls", "the keyboard reaches the controls"],
    ["a_window_leaves_the_other_alone", "what one window does leaves the other as it was"],
    ["a_fault_is_said_in_its_window", "a fault is said in the window it happened in"],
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
  const alone = edit(G8_GATE.file, "let second = runtime(host.open_window(Surface::Models));", "let second = &first;")
  expect(messagesOf(alone(complete()))).toEqual([expect.stringContaining("open_window twice")])
  const latin = edit(G8_GATE.file, 'Ime::Commit(String::from("你好"))', 'Ime::Commit(String::from("hello"))')
  expect(messagesOf(chain(latin, edit(G8_GATE.file, 'assert_eq!(draft(&rt), "你好");', 'assert_eq!(draft(&rt), "hello");'))(complete()))).toEqual([expect.stringContaining("a Chinese composition")])
})

const real = readWorkspaceSources(join(resolve(import.meta.dir, "../.."), "codepuppy-desktop"))
test.if(real.size > 0)("the real settings page, the input routes and every page tree hold", () => {
  const { layers } = require("./baseline/architecture.json") as { layers: Record<string, string[]> }
  const named = new Map(Object.entries(layers).flatMap(([layer, names]) => names.map(name => [name, layer] as const)))
  const { violations, actions } = collectG8Violations(real, { layers: named as never })
  expect(actions).toBeGreaterThanOrEqual(78)
  const own = violations.filter(item => item.rule === "input-route" || item.rule === "accessible-view" || item.subject.startsWith("settings/") || item.message.includes("cannot be read"))
  expect(own.map(item => item.message)).toEqual([])
})
