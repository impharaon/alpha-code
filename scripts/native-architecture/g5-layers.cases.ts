// What `g5-layers.ts` is for, as it once stood in this application, word for word from the revision that is named; the same after it
// was repaired; and the forms either can take. The lists of `g5-layer-answers.ts` are held against the application as it is now.
import { expect, test } from "bun:test"
import { join, resolve } from "node:path"
import { loadCrates, rustIdent } from "./g5"
import { findInLayers, sortLayers } from "./g5-layers"
import { readWorkspaceSources } from "./rules"
import { pathResolver } from "./rust-items"
import architecture from "./baseline/architecture.json"

type Tree = Map<string, string>
const SRC = "apps/desktop/src/"
const LAYERS = new Map(Object.entries(architecture.layers).flatMap(([layer, names]) => (names as string[]).map(name => [name, layer] as const)))

const crate = (name: string, dir: string, code: string): Array<[string, string]> => [
  [dir + "/Cargo.toml", `[package]\nname = "${name}"\n`],
  [dir + "/src/lib.rs", code],
]
/** The application with these files, beside the crates they speak of. */
function host(files: Record<string, string>): Tree {
  const folders = new Map<string, string[]>()
  for (const file of Object.keys(files)) {
    const [folder, name] = file.split("/") as [string, string]
    folders.set(folder, [...(folders.get(folder) ?? []), `mod ${name.slice(0, -3)};\n`])
  }
  return new Map([
    ...crate("codepuppy-permissions", "crates/codepuppy-permissions", "pub mod connector_view;\n"),
    ["crates/codepuppy-permissions/src/connector_view.rs", "pub enum ViewAsk {\n    Ping,\n    Call,\n}\npub enum ViewRefusal {\n    BadParams,\n    NotForViews,\n    Failed,\n}\npub fn is_for_views(whom: Option<&[String]>) -> bool {\n    whom.is_none()\n}\n"],
    ...crate("codepuppy-engine", "crates/codepuppy-engine", "pub enum TaskStatus {\n    Working,\n    InputRequired,\n    Completed,\n    Failed,\n    Cancelled,\n}\npub enum TaskConnection {\n    Connected,\n    Reconnecting,\n    NeedsAuth,\n}\npub enum TaskEnd {\n    Settled,\n    Wanted,\n    Failed,\n}\npub enum TaskStanding {\n    Working,\n    Done,\n    Lost,\n}\n"),
    ...crate("feature-conversation", "features/conversation", "pub enum TaskStateView {\n    Working,\n    NeedsInput,\n    Reconnecting,\n    NeedsSignIn,\n    Cancelling,\n    NotCancelled,\n    Done,\n    Failed,\n    Cancelled,\n    Lost,\n}\n"),
    ...crate("codepuppy-desktop", "apps/desktop", [...folders.keys()].map(folder => `mod ${folder};\n`).join("")),
    ...[...folders].map(([folder, mods]): [string, string] => [SRC + folder + "/mod.rs", mods.join("")]),
    ...Object.entries(files).map(([file, code]): [string, string] => [SRC + file, code]),
  ])
}
function findingsOf(tree: Tree) {
  const crates = loadCrates(tree, LAYERS)
  const app = crates.get("codepuppy-desktop")!
  const exports = new Map([...crates.values()].map(one => [rustIdent(one.name), new Set(one.surface.keys())]))
  const names = pathResolver([...crates.values()].map(one => ({ ident: rustIdent(one.name), roots: one.roots })))
  return findInLayers(tree, crates, app, { crateIdent: rustIdent(app.name), exportsOf: ident => exports.get(ident), resolve: names })
}
const nameOf = (one: { file: string; fn: string; found: string }) => `${one.file} ${one.fn}: ${one.found}`
const foundIn = (files: Record<string, string>) => findingsOf(host(files)).map(nameOf)

/** `composition/connector_apps.rs` before 400c3ca9f1. */
const CONNECTOR_APPS = `
use std::thread;

use codepuppy_permissions::connector_view::{ViewAsk, ViewMessage, ViewRefusal, is_for_views};

impl ConnectorApps {
    /// Does \`work\` beside whoever asked. Without a thread for it nothing is done, and the user can ask again.
    fn beside(self: &Arc<Self>, name: &str, work: impl FnOnce(&Arc<Self>) + Send + 'static) -> bool {
        let apps = Arc::clone(self);
        thread::Builder::new().name(format!("codepuppy-connector-{name}")).spawn(move || work(&apps)).is_ok()
    }

    /// What \`asks\` brings, asked again as [\`KnownEngine::asks\`] says as long as that is nothing and \`is_wanted\`.
    fn patiently<T>(
        &self,
        generation: EngineGeneration,
        is_wanted: impl Fn() -> bool,
        asks: impl Fn() -> Option<T>,
    ) -> Option<T> {
        for asked in 0.. {
            let looks = lock(&self.state).engine.asks(generation, asked, Instant::now())?;
            for _ in 0..looks {
                thread::sleep(LOOKS);
                if !is_wanted() {
                    return None;
                }
            }
            if let Some(answer) = asks() {
                return Some(answer);
            }
        }
        None
    }

    /// Does what the page of \`view\` asks for. The answer is JSON.
    fn does(&self, view: &McpAppViewId, surface: WebSurfaceHandle, ask: ViewAsk) -> Result<String, ViewRefusal> {
        let nothing = || Ok(String::from("{}"));
        let speaker = lock(&self.state).views.speaks(view).zip(call_of_view(view)).ok_or(ViewRefusal::Failed)?;
        let (Speaker { opening, of, is_dark, room }, (session, call)) = speaker;
        let asks = |question: &ConnectorQuestion| self.ask_for(&opening, &of, question).ok_or(ViewRefusal::Failed);
        let ViewSource { directory, server_key, .. } = of.clone();
        let session = session.as_str().to_owned();
        match ask {
            ViewAsk::Greet => Ok(ConnectorView::greeting(is_dark, room)),
            ViewAsk::Ping => nothing(),
            ViewAsk::Ready => {
                let told = lock(&self.state).views.is_ready(&opening);
                told.iter().for_each(|told| drop(self.carrier.send_app_message(surface, told)));
                nothing()
            }
            ViewAsk::Call { name, args } => {
                let whom = asks(&ConnectorQuestion::WhoMayCall {
                    directory: directory.clone(),
                    server_key: server_key.clone(),
                    name: name.clone(),
                })?;
                if !is_for_views(whom.read_as::<Option<Vec<String>>>().flatten().as_deref()) {
                    return Err(ViewRefusal::NotForViews);
                }
                let args = JsonDocument::from_json_text(&args).map_err(|_| ViewRefusal::BadParams)?;
                let owner = ViewOwner { server_key, session, call: call.to_owned() };
                asks(&ConnectorQuestion::Call { directory, owner, name, args }).map(|said| said.to_json_text())
            }
            ViewAsk::Read { uri } => {
                asks(&ConnectorQuestion::Read { directory, server_key, uri }).map(|read| read.to_json_text())
            }
            ViewAsk::Tell { context } => {
                let context = context.map(|context| JsonDocument::from_json_text(&context)).transpose();
                let context = context.map_err(|_| ViewRefusal::BadParams)?;
                let view_id = view.as_str().to_owned();
                asks(&ConnectorQuestion::TellAssistant { directory, session, view_id, context })?;
                nothing()
            }
            ViewAsk::Shrink { width, height } => {
                lock(&self.state).views.takes(&opening, width, height);
                self.is_news();
                nothing()
            }
        }
    }
}

impl Apps {
    fn tasks_of(&self, chat: &SessionId) -> Vec<ConnectorTask> {
        let runs = self.0.engine.running_generation();
        let mut state = lock(&self.0.state);
        if let Some(generation) = state.tasks.reads(chat.as_str(), runs) {
            let chat = chat.clone();
            self.0.beside("tasks", move |apps| _ = apps.look_for_tasks(generation, &chat));
        }
        state.tasks.of(chat.as_str())
    }
}
`
/** `composition/login_shell.rs` at d509257920. */
const LOGIN_SHELL = `
use std::thread;

/// [\`ask\`] with what \`shell\` said last in the file \`at\` under \`root\`; \`count\` is told what it exports. \`false\`
/// when the caller gave up or a data clear cancelled it before it was known.
fn ask_with(
    root: &Path,
    at: &Path,
    shell: LoginShell,
    is_waited_for: impl Fn() -> bool,
    count: impl Fn(ShellExports) + Send + 'static,
) -> bool {
    let Some(writer) = clear_gate_for_root(root).enter(ClearWriterKind::Shell) else {
        return false;
    };
    if let Some(kept) = Kept::of(&shell, at) {
        if !writer.is_current() {
            return false;
        }
        count(kept);
        let at = at.to_path_buf();
        let again = move || {
            if let Some(exports) = shell.ask(|| writer.is_current()) {
                writer.run_if_current(|| {
                    Kept::keep(&shell, &exports, &at);
                    count(exports);
                });
            }
            drop(writer);
        };
        thread::Builder::new().name("login-shell".into()).spawn(again).ok();
        return true;
    }
    if let Some(exports) = shell.ask(|| is_waited_for() && writer.is_current()) {
        return writer
            .run_if_current(|| {
                Kept::keep(&shell, &exports, at);
                count(exports);
            })
            .is_some();
    }
    is_waited_for() && writer.is_current()
}
`
/** `bindings/conversation.rs` at d509257920. */
const TASK_STATE = `match (task.status, task.connection) {
            (TaskStatus::Completed, _) => TaskStateView::Done,
            (TaskStatus::Failed, _) if task.is_lost => TaskStateView::Lost,
            (TaskStatus::Failed, _) => TaskStateView::Failed,
            (TaskStatus::Cancelled, _) => TaskStateView::Cancelled,
            _ if task.cancel_requested => TaskStateView::Cancelling,
            _ if task.end == TaskEnd::Failed => TaskStateView::NotCancelled,
            // A wish the connector does not know of waits for it, and the user sees why.
            (TaskStatus::InputRequired, _) if task.end == TaskEnd::Settled => TaskStateView::NeedsInput,
            (_, TaskConnection::Reconnecting) => TaskStateView::Reconnecting,
            (_, TaskConnection::NeedsAuth) => TaskStateView::NeedsSignIn,
            (_, TaskConnection::Connected) if task.end == TaskEnd::Wanted => TaskStateView::Cancelling,
            (_, TaskConnection::Connected) => TaskStateView::Working,
        }`
const taskView = (state: string) => `
use codepuppy_engine::{TaskConnection, TaskEnd, TaskStanding, TaskStatus};
use feature_conversation::TaskStateView;

fn task_view(tool: &str, task: &ConnectorTask) -> TaskView {
    TaskView {
        id: task.owner.id(),
        tool: tool.to_owned(),
        state: ${state},
        is_ending: task.is_ending(),
    }
}
`

test("G5: what the composition decided and started by itself for the connectors is found as it stood before 400c3ca9f1", () => {
  expect(foundIn({ "composition/connector_apps.rs": CONNECTOR_APPS })).toEqual([
    "composition/connector_apps.rs beside: starts a thread",
    "composition/connector_apps.rs patiently: waits in a loop",
    "composition/connector_apps.rs does: ViewRefusal by whom",
    "composition/connector_apps.rs tasks_of: drops what beside says",
  ])
  // Today a crew of `runtime/` does the work and says to a second closure that nobody does it, and `ViewPlace` of the domain refuses.
  expect(foundIn({ "composition/connector_apps.rs": `
use codepuppy_permissions::connector_view::{ViewAsk, ViewRefusal};

impl ConnectorApps {
    fn beside(
        self: &Arc<Self>,
        work: impl FnOnce(&Arc<Self>) + Send + 'static,
        undone: impl FnOnce(&Arc<Self>, Undone) + Send + 'static,
    ) {
        let (apps, without) = (Arc::clone(self), Arc::clone(self));
        self.crew.begin(move || work(&apps), move |why| undone(&without, why));
    }

    fn does(&self, view: &McpAppViewId, surface: WebSurfaceHandle, ask: ViewAsk) -> Result<String, ViewRefusal> {
        let speaker = lock(&self.state).views.speaks(view).zip(call_of_view(view)).ok_or(ViewRefusal::Failed)?;
        let asks = |question: &ConnectorQuestion| self.ask_for(&speaker.opening, &speaker.of, question);
        place.answer(ask, &SpeakerWindow { apps: self, surface, speaker: &speaker }, asks)
    }
}
` })).toEqual([])
})

test("G5: the shell that was asked again without a supervisor, and nobody knew when it was not, is found as it stood at d509257920", () => {
  expect(foundIn({ "composition/login_shell.rs": LOGIN_SHELL })).toEqual([
    "composition/login_shell.rs ask_with: starts a thread",
    "composition/login_shell.rs ask_with: drops what the start of a thread says",
  ])
  const crew = LOGIN_SHELL.replace(/thread::Builder[^;]*;\n\s*return true;/, "return crew.begin(again, |_| ());")
  expect(crew).not.toBe(LOGIN_SHELL)
  // The thread that `runtime/` starts for it is where one belongs, and a crew tells its second closure that nobody does it.
  const runtime = "impl Crew {\n    pub(crate) fn begin(&self, work: impl FnOnce() + Send + 'static, undone: impl FnOnce(Undone) + Send + 'static) -> bool {\n        self.place(work).map_err(undone).is_ok()\n    }\n\n    fn place(&self, work: impl FnOnce() + Send + 'static) -> Result<(), Refused> {\n        std::thread::Builder::new().spawn(work).map(drop).map_err(|_| Refused)\n    }\n}\n"
  expect(foundIn({ "composition/login_shell.rs": crew, "runtime/crew.rs": runtime })).toEqual([])
  // A builder that is handed to somebody else starts the same thread, and whoever asked is told that all is well.
  const handed = LOGIN_SHELL.replace(/(thread::Builder[^;]*)\.spawn\(again\)\.ok\(\);/, "beside($1, again);")
    + "\nfn beside(builder: thread::Builder, work: impl FnOnce() + Send + 'static) {\n    builder.spawn(work).ok();\n}\n"
  expect(handed).toContain("beside(thread::Builder::new()")
  expect(foundIn({ "composition/login_shell.rs": handed })).toEqual([
    "composition/login_shell.rs beside: starts a thread",
    "composition/login_shell.rs beside: drops what the start of a thread says",
  ])
})

test("G5: how a task of a connector stands was the binding's to say at d509257920 and is found there; the standing the domain gives is only put into words", () => {
  expect(foundIn({ "bindings/conversation.rs": taskView(TASK_STATE) })).toEqual([
    "bindings/conversation.rs task_view: TaskStateView by task.cancel_requested, task.connection, task.end, task.is_lost, task.status",
  ])
  const words = "match task.standing() {\n            TaskStanding::Working => TaskStateView::Working,\n            TaskStanding::Done => TaskStateView::Done,\n            TaskStanding::Lost => TaskStateView::Lost,\n        }"
  expect(foundIn({ "bindings/conversation.rs": taskView(words) })).toEqual([])
})

test("G5: work without a supervisor and a refusal nobody takes are found however they are written, and one that is taken is not", () => {
  const drops = "drops what submit says"
  for (const [name, code, expected] of [
    ["a thread nobody joins", "std::thread::spawn(work);", ["starts a thread", "drops what the start of a thread says"]],
    ["by another name, from a builder that is kept", "let threads = Threads::new().name(String::from(\"looks\"));\n        if threads.spawn(work).is_err() {\n            self.put_back();\n        }", ["starts a thread"]],
    ["from a builder that somebody keeps", "if self.threads().spawn(work).is_err() {\n            self.put_back();\n        }", ["starts a thread"]],
    ["one that is joined where it starts", "std::thread::scope(|scope| {\n            scope.spawn(work);\n        });", []],
    ["let go by ok", "self.lane.submit(work).ok();", [drops]],
    ["let go by a name that is none", "let _ = self.lane.submit(work);", [drops]],
    ["let go by an assignment", "_ = self.lane.submit(work);", [drops]],
    ["let go by drop", "drop(self.lane.submit(work));", [drops]],
    ["let go in one arm of a choice", "match self.lane.is_open() {\n            true => drop(self.lane.submit(work).is_ok()),\n            false => self.put_back(),\n        }", [drops]],
    ["let go as another error", "self.lane.submit(work).map_err(HostError::from).ok();", [drops]],
    ["let go as another error that is made of it", "self.lane.submit(work).map_err(|error| HostError::Busy(error)).ok();", [drops]],
    ["let go once it was written down", "self.lane.submit(work).unwrap_or_else(|error| {\n            log(&error);\n        });", [drops]],
    ["let go twice", "self.lane.submit(work).ok();\n        self.lane.submit(again).ok();", [drops, drops + " (2)"]],
    ["let go by whoever was told whether it went", "self.looks();", ["drops what looks says"]],
    ["put back", "if self.lane.submit(work).is_err() {\n            self.put_back();\n        }", []],
    ["put back by what is done on a refusal", "self.lane.submit(work).map_err(|_| self.put_back()).ok();", []],
    ["put back by hand there", "self.lane.submit(work).unwrap_or_else(|_| {\n            self.is_reading = false;\n        });", []],
    ["put back by a closure with a name", "let undo = |_| self.put_back();\n        self.lane.submit(work).map_err(undo).ok();", []],
    ["put back by a closure that is called there", "let undo = || self.put_back();\n        self.lane.submit(work).map_err(|_| undo()).ok();", []],
    ["handed on", "self.lane.submit(work)?;", []],
    ["kept", "self.is_reading = self.lane.submit(work).is_ok();", []],
    ["the `submit` of somebody else, who has nothing to say", "self.form.submit(work);", []],
  ] as Array<[string, string, string[]]>) {
    const file = `
use std::thread::Builder as Threads;

impl Looks {
    fn looks(&mut self) -> bool {
        self.lane.submit(look).is_ok()
    }

    fn put_back(&mut self) {
        self.is_reading = false;
    }

    fn begin(&mut self, work: Work) -> Result<(), HostError> {
        ${code}
        Ok(())
    }
}

impl Lane {
    pub(crate) fn submit(&mut self, work: Work) -> Result<(), TaskSubmitError> {
        self.queue.push(work)
    }
}
`
    expect(foundIn({ "application/looks.rs": file }), name).toEqual(expected.map(what => "application/looks.rs begin: " + what))
  }
})

test("G5: a decision of a domain in the composition or a binding is found however it is written, and an answer that is passed on is not", () => {
  const [composition, binding] = ["composition/views.rs", "bindings/tasks.rs"]
  const view = "use codepuppy_permissions::connector_view::ViewRefusal;\n"
  const state = "use feature_conversation::TaskStateView as State;\n"
  for (const [name, file, code, expected] of [
    ["a refusal by a plain condition", composition, view + "fn gives(is_ours: bool) -> Result<u8, ViewRefusal> {\n    if !is_ours {\n        return Err(ViewRefusal::NotForViews);\n    }\n    Ok(1)\n}", ["gives: ViewRefusal by is_ours"]],
    ["a refusal on the other side of the condition", composition, view + "fn gives(is_ours: bool) -> Result<u8, ViewRefusal> {\n    if is_ours { Ok(1) } else { Err(ViewRefusal::NotForViews) }\n}", ["gives: ViewRefusal by is_ours"]],
    ["a refusal of what a condition did not let out before", composition, view + "fn gives(is_ours: bool) -> Result<u8, ViewRefusal> {\n    if is_ours {\n        return Ok(1);\n    }\n    Err(ViewRefusal::NotForViews)\n}", ["gives: ViewRefusal by is_ours"]],
    ["a refusal by a condition written as a choice", composition, view + "fn gives(is_ours: bool) -> Result<u8, ViewRefusal> {\n    match is_ours {\n        true => Ok(1),\n        false => Err(ViewRefusal::NotForViews),\n    }\n}", ["gives: ViewRefusal by is_ours"]],
    ["a refusal by a condition written as a chain", composition, view + "fn gives(is_ours: bool) -> Result<u8, ViewRefusal> {\n    is_ours.then_some(1).ok_or(ViewRefusal::NotForViews)\n}", ["gives: ViewRefusal by is_ours"]],
    ["a refusal by a condition beside an answer", composition, view + "fn gives(owner: Option<&Owner>, me: &Owner) -> Result<u8, ViewRefusal> {\n    if let Some(owner) = owner\n        && owner != me\n    {\n        return Err(ViewRefusal::NotForViews);\n    }\n    Ok(1)\n}", ["gives: ViewRefusal by me, owner"]],
    ["the refusal of whoever was asked", composition, view + "fn gives(asks: &Asks) -> Result<u8, ViewRefusal> {\n    if let Some(why) = asks.refusal() {\n        return Err(ViewRefusal::Failed);\n    }\n    asks.answer().ok_or(ViewRefusal::Failed)\n}", []],
    ["the answer of one, in the words of another", composition, view + "fn told(why: Fault) -> ViewRefusal {\n    match why {\n        Fault::Words => ViewRefusal::BadParams,\n        Fault::Gone => ViewRefusal::Failed,\n    }\n}", []],
    ["one of several, by two facts", composition, view + "fn told(why: Fault, is_ours: bool) -> ViewRefusal {\n    match why {\n        Fault::Words => ViewRefusal::BadParams,\n        Fault::Gone if is_ours => ViewRefusal::Failed,\n        Fault::Gone => ViewRefusal::NotForViews,\n    }\n}", ["told: ViewRefusal by is_ours, why"]],
    ["what the composition calls its own", composition, "enum Way {\n    Here,\n    There,\n}\nfn way(is_near: bool, is_open: bool) -> Way {\n    if is_near && is_open { Way::Here } else { Way::There }\n}", []],
    ["asked again after a while", composition, "fn waits(asks: impl Fn() -> bool) {\n    while !asks() {\n        std::thread::sleep(A_WHILE);\n    }\n}", ["waits: waits in a loop"]],
    ["asked again each time something moved", composition, "fn waits(state: &Mutex<State>, moved: &Condvar) {\n    let mut now = lock(state);\n    while !now.is_over {\n        now = moved.wait(now).unwrap_or_else(PoisonError::into_inner);\n    }\n}", ["waits: waits in a loop"]],
    ["one message after another, for as long as it takes", composition, "fn waits(told: &Receiver<bool>) {\n    while let Ok(is_over) = told.recv() {\n        if is_over {\n            return;\n        }\n    }\n}", ["waits: waits in a loop"]],
    ["a wait with another name", composition, "impl Tasks {\n    fn rests(&self) {\n        thread::sleep(A_WHILE);\n    }\n    fn waits(&self) {\n        loop {\n            if self.is_over() {\n                return;\n            }\n            self.rests();\n        }\n    }\n}", ["waits: waits in a loop"]],
    ["a wait in a closure that is called each time", composition, "fn waits(rx: &Receiver<bool>) {\n    let next = || rx.recv();\n    while let Ok(false) = next() {\n        ask_again();\n    }\n}", ["waits: waits in a loop"]],
    ["one that is called behind another, and in a function of its own", composition, "impl Tasks {\n    fn rests(&self) {\n        let rest = || thread::sleep(A_WHILE);\n        rest();\n    }\n    fn waits(&self) {\n        let is_over = || {\n            self.rests();\n            self.is_over()\n        };\n        loop {\n            if is_over() {\n                return;\n            }\n        }\n    }\n}", ["waits: waits in a loop"]],
    ["a closure that is built each time and waits once somebody calls it", composition, "fn waits(receivers: Vec<Receiver<bool>>, jobs: &mut Vec<Job>) {\n    for rx in receivers {\n        jobs.push(move || rx.recv());\n    }\n}", []],
    ["a wait for one thing, and a step that others go round by", composition, "fn is_over(state: &Mutex<State>, moved: &Condvar) -> bool {\n    moved.wait_while(lock(state), |now| now.goes_on).is_ok()\n}\nfn rests() {\n    thread::sleep(A_WHILE);\n}\nfn all(tasks: &[Task]) {\n    for task in tasks {\n        task.tell();\n    }\n}", []],
    ["one condition inside another", binding, state + "fn state(task: &Task) -> State {\n    if task.is_over {\n        if task.is_lost { State::Lost } else { State::Done }\n    } else {\n        State::Working\n    }\n}", ["state: TaskStateView by task.is_lost, task.is_over"]],
    ["with a return on the way", binding, state + "fn state(task: &Task) -> State {\n    match task.end {\n        End::Over => {\n            if task.is_lost {\n                return State::Lost;\n            }\n            State::Done\n        }\n        End::Open => State::Working,\n    }\n}", ["state: TaskStateView by task.end, task.is_lost"]],
    ["each on its own way out", binding, state + "fn state(task: &Task) -> State {\n    if task.is_over && task.is_lost {\n        return State::Lost;\n    }\n    if task.is_over {\n        return State::Done;\n    }\n    State::Working\n}", ["state: TaskStateView by task.is_lost, task.is_over"]],
    ["one that goes out where there is nothing to look at", binding, state + "fn state(task: Option<&Task>) -> State {\n    let Some(task) = task else { return State::Lost };\n    if task.is_over { State::Done } else { State::Working }\n}", ["state: TaskStateView by task, task.is_over"]],
    ["one that goes out before a name has its value", binding, state + "fn state(task: &Task) -> State {\n    let end = match task.end() {\n        Some(end) => end,\n        None => return State::Working,\n    };\n    if end.is_lost { State::Lost } else { State::Done }\n}", ["state: TaskStateView by end.is_lost, task"]],
    ["one answer, behind a way out that gives none", binding, state + "fn state(task: &Task) -> Option<State> {\n    if task.is_hidden {\n        return None;\n    }\n    match task.standing() {\n        Standing::Working => Some(State::Working),\n        Standing::Done => Some(State::Done),\n    }\n}", []],
    ["by what a pattern took out of the answer", binding, state + "fn state(task: &Task) -> State {\n    match &task.said {\n        Said::Words(words) if words.is_empty() => State::Working,\n        Said::Words(_) => State::Done,\n        Said::Nothing => State::Lost,\n    }\n}", []],
    ["a member of what a pattern took out", binding, state + "fn state(task: Option<&Task>) -> State {\n    match task {\n        Some(task) if task.is_lost => State::Lost,\n        Some(task) if task.is_over => State::Done,\n        _ => State::Working,\n    }\n}", ["state: TaskStateView by task, task.is_lost, task.is_over"]],
    ["one answer, whatever it took to ask for it", binding, state + "fn state(tasks: &Tasks, chat: &Chat, call: &Call) -> State {\n    match tasks.standing(chat, &call.id) {\n        Standing::Working => State::Working,\n        Standing::Done => State::Done,\n    }\n}", []],
  ] as Array<[string, string, string, string[]]>) {
    expect(foundIn({ [file]: code }), name).toEqual(expected.map(what => file + " " + what))
  }
})

test("G5: an answer counts for what it names alone, what is known is listed, and nothing joins either by itself", () => {
  const found = findingsOf(host({ "composition/login_shell.rs": LOGIN_SHELL, "bindings/conversation.rs": taskView(TASK_STATE) }))
  const [state, starts, drops] = found.map(nameOf) as [string, string, string]
  const none = { answers: [], unsettled: {}, observed: [] }
  const namesOf = (lists: Parameters<typeof sortLayers>[1]) => {
    const { enforced, unsettled, observed, answered, void: gone } = sortLayers(found, { ...none, ...lists })
    return { enforced: enforced.map(nameOf), unsettled: unsettled.map(nameOf), observed: observed.map(nameOf), answered: answered.map(nameOf), void: gone }
  }
  expect(namesOf({})).toEqual({ enforced: [state, starts, drops], unsettled: [], observed: [], answered: [], void: [] })
  const answer = { file: "composition/login_shell.rs", fn: "ask_with", found: "starts a thread", reason: "It is joined." }
  expect(namesOf({ answers: [answer] })).toEqual({ enforced: [state, drops], unsettled: [], observed: [], answered: [starts], void: [] })
  expect(namesOf({ unsettled: { "composition/login_shell.rs": ["ask_with: drops what the start of a thread says"] } }))
    .toEqual({ enforced: [state, starts], unsettled: [drops], observed: [], answered: [], void: [] })
  expect(namesOf({ observed: ["composition/login_shell.rs"] })).toEqual({ enforced: [state], unsettled: [], observed: [starts, drops], answered: [], void: [] })
  // One fact more, or less, is another choice: what was said of it is void, and it is found anew.
  const said = { file: "bindings/conversation.rs", fn: "task_view", found: "TaskStateView by task.connection, task.status", reason: "Two of five." }
  expect(namesOf({ answers: [said] })).toEqual({ enforced: [state, starts, drops], unsettled: [], observed: [], answered: [], void: [nameOf(said)] })
})

const real = readWorkspaceSources(join(resolve(import.meta.dir, "../.."), "codepuppy-desktop"))
test.if(real.size > 0)("G5: the application has nothing of the kind that is not on a list, each entry is there still, and what was repaired fails again where it stood", () => {
  const found = findingsOf(real)
  const { enforced, void: gone } = sortLayers(found)
  expect(enforced.map(nameOf)).toEqual([])
  expect(gone).toEqual([])
  const again: Array<[string, string, string]> = [
    ["composition/connector_apps.rs", "began: starts a thread", "fn began(name: &str, work: impl FnOnce() + Send + 'static) -> bool {\n    std::thread::Builder::new().name(name.to_owned()).spawn(work).is_ok()\n}"],
    ["composition/connector_apps.rs", "gives: ViewRefusal by whom", "fn gives(whom: Option<&[String]>) -> Result<(), codepuppy_permissions::connector_view::ViewRefusal> {\n    if !codepuppy_permissions::connector_view::is_for_views(whom) {\n        return Err(codepuppy_permissions::connector_view::ViewRefusal::NotForViews);\n    }\n    Ok(())\n}"],
    ["composition/connectors.rs", "again: waits in a loop", "fn again(here: &StartHere<'_>) {\n    while here.is_made() {\n        here.pause(Duration::from_millis(200));\n    }\n}"],
    ["composition/documents/office.rs", "again: waits in a loop", "fn again(documents: &Documents) {\n    let mut now = documents.now();\n    while now.who_tries().is_none() {\n        now = documents.moved.wait(now).unwrap_or_else(PoisonError::into_inner);\n    }\n}"],
    ["composition/login_shell.rs", "again: starts a thread", "fn again(work: impl FnOnce() + Send + 'static) -> bool {\n    std::thread::Builder::new().spawn(work).ok();\n    true\n}"],
    ["composition/login_shell.rs", "again: drops what the start of a thread says", ""],
    ["bindings/conversation.rs", "task_state: TaskStateView by task.cancel_requested, task.connection, task.end, task.is_lost, task.status", `fn task_state(task: &ConnectorTask) -> TaskStateView {\n    ${TASK_STATE}\n}`],
  ]
  const changed = again.reduce((tree, [file, , code]) => tree.set(SRC + file, `${tree.get(SRC + file)}\n${code}\n`), new Map(real))
  expect(sortLayers(findingsOf(changed)).enforced.map(nameOf).sort()).toEqual(again.map(([file, what]) => file + " " + what).sort())
})
