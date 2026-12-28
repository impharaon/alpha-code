//! A user with a chat over a real engine and a page of the settings beside it, and what the user is asked about
//! while the model works.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use codepuppy_contracts::layout::LayoutKey;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_permissions::protected::TOOL_POLICY_FOLDER;
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::components::{ApprovalTarget, SaveStatus, Select, SettingRow, Text};
use codepuppy_ui::host::{ElementInfo, Env, Runtime, WheelEvent};
use codepuppy_ui::{ChoiceLabel, Message, Node, list_item_key};
use feature_conversation::COMPOSER;
use feature_settings::allowed::{ALLOWED, ALLOWED_CONTENT};
use serde_json::{Value, json};

use crate::candidate::{ENGINE_PATIENCE, Machine};
use crate::entrypoints::*;
use crate::production::account_of;
use crate::support::*;

/// The account of the first user of a [`Run`].
pub const FIRST_ACCOUNT: &str = "acct_a";
const MODEL: &str = "DeepSeek V4 Flash";

/// The application on `machine`, with a window on the chat and one on the page of the tools.
pub struct Run<'a> {
    pub machine: &'a Machine,
    pub host: DesktopHost,
    pub chat: Runtime<WindowShell>,
    pub tools: Runtime<WindowShell>,
}

/// The computer of [`Run`], with a file in the folder of the project.
pub fn machine(name: &str) -> Machine {
    let machine = Machine::new(name);
    write(&Path::new(machine.world.directory().as_str()).join("notes.txt"), b"friday\n");
    machine
}

/// A window on the page of the tools, in the folder of the last chat, with every tool there.
pub fn tools_of(host: &DesktopHost) -> Runtime<WindowShell> {
    tools_in(host.open_window(Surface::Settings))
}

/// The same in the folder of `window`.
pub fn tools_in(window: WindowShell) -> Runtime<WindowShell> {
    let mut rt = opened(window.headless(VIEWPORT, Env::new(false, 2.0)));
    go(&mut rt, Surface::Settings);
    press(&mut rt, "settings/tab-tools");
    until_within(&mut rt, ENGINE_PATIENCE, "the tools", |rt| {
        element(rt, "settings/tool-row:tool:builtin::shell").is_some()
    });
    rt
}

/// What the card on the screen asks for: the command, the site or the folders, one below the other.
pub fn asks_for(rt: &Runtime<WindowShell>) -> Option<String> {
    let target = node(rt, &card("target"))?;
    <&ApprovalTarget>::try_from(&target).ok()?.target.clone()
}

/// What the page lists as allowed in this project.
pub fn allowed(rt: &Runtime<WindowShell>) -> Vec<String> {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    let rows = (0..).map_while(|at| page.component::<Text>(&list_item_key(ALLOWED_CONTENT, at)));
    let words = |row: &Text| match &row.words {
        ChoiceLabel::Text(words) => words.clone(),
        ChoiceLabel::Message(words) => panic!("{words}"),
    };
    rows.map(words).collect()
}

/// A tool the model calls, and with what.
pub type Call<'a> = (&'a str, Value);

fn shell(command: &str) -> Call<'static> {
    ("shell", json!({ "command": command, "description": "do it" }))
}

/// The user picks the model `name` of the platform.
fn picks(chat: &mut Runtime<WindowShell>, name: &str) {
    go(chat, Surface::Models);
    press(chat, "models/picker");
    until_within(chat, ENGINE_PATIENCE, "the models", |rt| offers(rt, "models/picker-option-platform", name).is_some());
    choose(chat, "models/picker-option-platform", name);
}

/// The user of `account` signs in, picks a model and is in the chat of the project.
fn enters(machine: &Machine, chat: &mut Runtime<WindowShell>, account: &str) {
    if account_of(host_of(chat)).as_deref() != Some(account) {
        go(chat, Surface::Account);
        sign_in(&machine.world, chat, "account/sign-in", account);
    }
    picks(chat, MODEL);
    go(chat, Surface::Workspace);
    // The next start opens it again by itself.
    if element(chat, "workspace/folder-input").is_some() {
        fill(chat, "workspace/folder-input", machine.world.directory().as_str());
        press(chat, "workspace/open-folder");
    }
    until_within(chat, ENGINE_PATIENCE, "the folder", |rt| element(rt, "workspace/files#notes.txt").is_some());
    go(chat, Surface::Conversation);
}

impl<'a> Run<'a> {
    pub fn start(machine: &'a Machine) -> Self {
        let (host, _) = machine.start();
        let mut chat = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
        let account = account_of(&host).unwrap_or_else(|| FIRST_ACCOUNT.to_owned());
        enters(machine, &mut chat, &account);
        let tools = tools_of(&host);
        Self { machine, host, chat, tools }
    }

    /// The user that is there signs out, and the one of `account` goes on in the same project.
    pub fn changes_to(&mut self, account: &str) {
        sign_out_by_menu(&mut self.chat);
        until(&mut self.chat, "the sign-out", |rt| {
            account_of(host_of(rt)).is_none() && host_of(rt).pending_background_jobs() == 0
        });
        enters(self.machine, &mut self.chat, account);
    }

    /// The user goes on with the model `name`.
    pub fn asks(&mut self, name: &str) {
        picks(&mut self.chat, name);
        go(&mut self.chat, Surface::Conversation);
    }

    /// Has the model ask for `call` as the call `name`, and answer `reply` to what comes of it. Without one
    /// nothing is to come of it.
    fn sends(&mut self, name: &str, (tool, input): &Call<'_>, reply: Option<&str>) {
        self.machine.gateway.calls_next(&format!("call_{name}"), tool, input);
        if let Some(reply) = reply {
            self.machine.gateway.says_next(reply);
        }
        fill(&mut self.chat, COMPOSER, &format!("do {name}"));
        press(&mut self.chat, "conversation/send");
    }

    /// Asks `question`, and the model answers `reply`.
    pub fn says(&mut self, question: &str, reply: &str) {
        self.machine.gateway.says_next(reply);
        fill(&mut self.chat, COMPOSER, question);
        press(&mut self.chat, "conversation/send");
        until_within(&mut self.chat, ENGINE_PATIENCE, reply, |rt| shows(rt, reply) && Self::is_idle(rt));
    }

    pub fn is_idle(rt: &Runtime<WindowShell>) -> bool {
        let host = host_of(rt);
        let session = host.chat(id_of(rt)).and_then(|chat| chat.session);
        let snapshot = host.session_snapshot();
        let timeline = session.and_then(|session| snapshot.timeline(&session));
        timeline.is_some_and(|timeline| timeline.status() == &ExecutionStatus::Idle)
    }

    /// Has the model run `command` as the call `name`. Every card that comes is answered with the next of
    /// `answers`. Returns what the cards asked for and what the model was told of the call.
    pub fn runs(&mut self, name: &str, command: &str, answers: &[&str]) -> (Vec<String>, String) {
        self.uses(name, &shell(command), answers)
    }

    /// The same of `call`.
    pub fn uses(&mut self, name: &str, call: &Call<'_>, answers: &[&str]) -> (Vec<String>, String) {
        let reply = format!("said after {name}");
        self.sends(name, call, Some(&reply));
        let is_over = |rt: &Runtime<WindowShell>| shows(rt, &reply) && Self::is_idle(rt);
        let mut asked: Vec<String> = Vec::new();
        loop {
            let last = asked.last().cloned();
            until_within(&mut self.chat, ENGINE_PATIENCE, &reply, |rt| {
                is_over(rt) || asks_for(rt).is_some_and(|now| Some(now) != last)
            });
            if is_over(&self.chat) {
                return (asked, self.machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap());
            }
            let now = asks_for(&self.chat).unwrap_or_else(|| panic!("the card of {name} went without an answer"));
            let answer = answers.get(asked.len()).unwrap_or_else(|| panic!("nobody expects {now:?} of {name}"));
            asked.push(now);
            press(&mut self.chat, &card(answer));
        }
    }

    /// The same up to the first card, which waits. Returns what it asks for.
    pub fn is_asked(&mut self, name: &str, command: &str) -> String {
        self.is_asked_unless(name, &shell(command), || false).unwrap()
    }

    /// The same of `call`, or nothing where it `is_done` without a card, at the end of that turn.
    pub fn is_asked_unless(&mut self, name: &str, call: &Call<'_>, is_done: impl Fn() -> bool) -> Option<String> {
        self.sends(name, call, None);
        until_within(&mut self.chat, ENGINE_PATIENCE, "the card", |rt| asks_for(rt).is_some() || is_done());
        let asked = asks_for(&self.chat);
        if asked.is_none() {
            until_within(&mut self.chat, ENGINE_PATIENCE, "the end of the turn", Self::is_idle);
        }
        asked
    }

    /// The user allows the card of the call `name` that waits by the button `allow`, and the call is carried out.
    pub fn allows(&mut self, name: &str, allow: &str) {
        let reply = format!("said after {name}");
        self.machine.gateway.says_next(&reply);
        press(&mut self.chat, &card(allow));
        until_within(&mut self.chat, ENGINE_PATIENCE, &reply, |rt| shows(rt, &reply) && Self::is_idle(rt));
    }

    /// The user refuses the card that waits, which ends the turn.
    pub fn refuses(&mut self) {
        press(&mut self.chat, &card("deny"));
        until_within(&mut self.chat, ENGINE_PATIENCE, "the end of the turn", |rt| {
            element(rt, &card("title")).is_none() && Self::is_idle(rt)
        });
    }

    /// Has a command of the model connect to `site`: what the cards asked for, and what the proxy said.
    pub fn connects(&mut self, name: &str, site: &str, answers: &[&str]) -> (Vec<String>, bool) {
        let command = format!("curl -s -m 20 -w 'proxy said %{{http_connect}}' https://{site}/");
        let (asked, told) = self.runs(name, &command, answers);
        assert!(told.contains("proxy said "), "{told}");
        (asked, told.contains("proxy said 200"))
    }

    /// The user takes back what the page lists at `at`.
    pub fn takes_back(&mut self, at: usize) {
        // The table is wider than the page, by the long name of the folder.
        let [x, y, width, height] = element(&self.tools, "settings/allowed:rows").unwrap().rect;
        self.tools.wheel_event(WheelEvent::new(-2000.0, 0.0).at(x + width / 2.0, y + height / 2.0));
        self.tools.frame(1.0 / 60.0);
        self.tools.settle_all();
        self.tools.frame(0.0);
        press(&mut self.tools, &list_item_key(ALLOWED, at));
    }

    pub fn quits(self) {
        let report = self.host.shutdown(PATIENCE);
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
    }
}

// ── the rules of the tools ──────────────────────────────────────────────────────────────────

pub fn row(rt: &Runtime<WindowShell>, rule: &str) -> Option<SettingRow> {
    let key = format!("settings/tool-row:{rule}");
    host_of(rt).page(id_of(rt)).unwrap().component::<SettingRow>(&key).cloned()
}

/// The control in the row of `rule`, with its key.
pub fn control(rt: &Runtime<WindowShell>, rule: &str) -> (String, Select) {
    fn select(node: &Node) -> Option<Select> {
        node.component::<Select>(node.key()).cloned().or_else(|| node.children().iter().find_map(select))
    }
    let row = node(rt, &format!("settings/tool-row:{rule}")).unwrap();
    let select = select(&row).unwrap();
    (select.key.as_str().to_owned(), select)
}

/// What the row of `rule` says that counts, and that it is about to be saved or was not.
pub fn shown(rt: &Runtime<WindowShell>, rule: &str) -> (Option<ChoiceLabel>, SaveStatus, bool) {
    let row = row(rt, rule).unwrap();
    (control(rt, rule).1.display, row.status, row.error.is_some())
}

/// The row of `rule` is saved and shows `state`.
pub fn is(state: Message) -> (Option<ChoiceLabel>, SaveStatus, bool) {
    (Some(state.into()), SaveStatus::Idle, false)
}

/// Opens the select `key` and presses the option that shows `text`.
#[track_caller]
pub fn pick(rt: &mut Runtime<WindowShell>, key: &str, text: &str) {
    press(rt, key);
    let of_it = |info: &ElementInfo| info.key.as_deref().is_some_and(|own| own.starts_with(&format!("{key}#")));
    let option = rt.elements().into_iter().find(|info| of_it(info) && info.label.as_deref() == Some(text));
    let option = option.and_then(|info| info.key).unwrap_or_else(|| panic!("{key} does not offer {text}"));
    press(rt, &option);
}

/// The documents of the rules, wherever they lie below the folder the extension reads them from.
pub fn documents(machine: &Machine) -> Vec<PathBuf> {
    fn files(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.path().is_dir() { files(&entry.path(), found) } else { found.push(entry.path()) }
        }
    }
    let data = machine.world.root.compose().layout.path(LayoutKey::Opencode).join("data/opencode");
    let mut found = Vec::new();
    files(&data.join(TOOL_POLICY_FOLDER), &mut found);
    found.retain(|file| file.extension().is_some_and(|kind| kind == "json"));
    found.sort();
    found
}

/// What the user chose, as the documents say it: the tool and its state.
pub fn chosen(machine: &Machine) -> Vec<(String, String)> {
    let read = |file: &PathBuf| serde_json::from_slice::<Value>(&std::fs::read(file).unwrap()).unwrap();
    let mut chosen = Vec::new();
    for document in documents(machine).iter().map(read) {
        for record in document["records"].as_array().unwrap() {
            let text = |value: &Value| value.as_str().unwrap().to_owned();
            chosen.push((text(&record["selector"]["canonical"]), text(&record["state"])));
        }
    }
    chosen.sort();
    chosen
}
