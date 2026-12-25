//! Scenario (EP-02): the page of the tools over the engine of this repository. What the user chooses there is
//! written by the desktop and read by the engine's extension, which goes by it from the next call of a tool on.
//! Nothing is replaced for it but the model.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use candidate::*;
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_permissions::protected::TOOL_POLICY_FOLDER;
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::components::{SaveStatus, Select, SettingRow, Text};
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message, Node, approval_part_key, list_item_key};
use entrypoints::*;
use feature_conversation::{COMPOSER, TIER_BUTTON};
use feature_settings::allowed::SITES;
use production::account_of;
use serde_json::{Value, json};
use support::*;

const SHELL: &str = "tool:builtin::shell";
const READ: &str = "tool:builtin::read";

/// The application on `machine`, with a window on the chat and one on the page of the tools.
struct Run<'a> {
    machine: &'a Machine,
    host: DesktopHost,
    chat: Runtime<WindowShell>,
    tools: Runtime<WindowShell>,
}

/// A window on the page of the tools, in the folder of the last chat, with every tool there.
fn tools_of(host: &DesktopHost) -> Runtime<WindowShell> {
    let mut rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
    press(&mut rt, "settings/tab-tools");
    until_within(&mut rt, ENGINE_PATIENCE, "the tools", |rt| row(rt, SHELL).is_some());
    rt
}

fn row(rt: &Runtime<WindowShell>, rule: &str) -> Option<SettingRow> {
    let key = format!("settings/tool-row:{rule}");
    host_of(rt).page(id_of(rt)).unwrap().component::<SettingRow>(&key).cloned()
}

/// The control in the row of `rule`, with its key.
fn control(rt: &Runtime<WindowShell>, rule: &str) -> (String, Select) {
    fn select(node: &Node) -> Option<Select> {
        node.component::<Select>(node.key()).cloned().or_else(|| node.children().iter().find_map(select))
    }
    let row = node(rt, &format!("settings/tool-row:{rule}")).unwrap();
    let select = select(&row).unwrap();
    (select.key.as_str().to_owned(), select)
}

/// What the row of `rule` says that counts, and that it is about to be saved or was not.
fn shown(rt: &Runtime<WindowShell>, rule: &str) -> (Option<ChoiceLabel>, SaveStatus, bool) {
    let row = row(rt, rule).unwrap();
    (control(rt, rule).1.display, row.status, row.error.is_some())
}

/// The row of `rule` is saved and shows `state`.
fn is(state: Message) -> (Option<ChoiceLabel>, SaveStatus, bool) {
    (Some(state.into()), SaveStatus::Idle, false)
}

impl<'a> Run<'a> {
    fn start(machine: &'a Machine) -> Self {
        let (host, _) = machine.start();
        let mut chat = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
        if account_of(&host).is_none() {
            go(&mut chat, Surface::Account);
            sign_in(&machine.world, &mut chat, "account/sign-in", "acct_a");
        }
        go(&mut chat, Surface::Models);
        press(&mut chat, "models/picker");
        let offered = |rt: &Runtime<WindowShell>| offers(rt, "models/picker-option-platform", "DeepSeek V4 Flash");
        until_within(&mut chat, ENGINE_PATIENCE, "the models", |rt| offered(rt).is_some());
        choose(&mut chat, "models/picker-option-platform", "DeepSeek V4 Flash");
        go(&mut chat, Surface::Workspace);
        // The next start opens it again by itself.
        if element(&chat, "workspace/folder-input").is_some() {
            fill(&mut chat, "workspace/folder-input", machine.world.directory().as_str());
            press(&mut chat, "workspace/open-folder");
        }
        until_within(&mut chat, ENGINE_PATIENCE, "the folder", |rt| {
            offers(rt, "workspace/file", "notes.txt").is_some()
        });
        go(&mut chat, Surface::Conversation);
        let tools = tools_of(&host);
        Self { machine, host, chat, tools }
    }

    /// The user chooses `state` for `rule`, and the page has it back from the engine.
    fn chooses(&mut self, rule: &str, state: &str, shows: Message) {
        let key = control(&self.tools, rule).0;
        choose_in(&mut self.tools, &key, state);
        until_within(&mut self.tools, ENGINE_PATIENCE, "the choice", |rt| shown(rt, rule) == is(shows));
    }

    /// Has the model run `command` as the call `name`. Every card that comes is answered with the next of
    /// `answers`. Returns what the cards asked for and what the model was told of the call.
    fn runs(&mut self, name: &str, command: &str, answers: &[&str]) -> (Vec<String>, String) {
        let input = json!({ "command": command, "description": "do it" });
        self.machine.gateway.calls_next(&format!("call_{name}"), "shell", &input);
        let reply = format!("said after {name}");
        self.machine.gateway.says_next(&reply);
        fill(&mut self.chat, COMPOSER, &format!("do {name}"));
        press(&mut self.chat, "conversation/send");
        let card = |part: &str| approval_part_key("conversation/approval", part);
        let is_over = |rt: &Runtime<WindowShell>| {
            let host = host_of(rt);
            let session = host.chat(id_of(rt)).and_then(|chat| chat.session);
            let snapshot = host.session_snapshot();
            let timeline = session.and_then(|session| snapshot.timeline(&session));
            shows(rt, &reply) && timeline.is_some_and(|timeline| timeline.status() == &ExecutionStatus::Idle)
        };
        let mut asked: Vec<String> = Vec::new();
        loop {
            let title = |rt: &Runtime<WindowShell>| text_of(rt, &card("title"));
            let last = asked.last().cloned();
            until_within(&mut self.chat, ENGINE_PATIENCE, &reply, |rt| {
                is_over(rt) || title(rt).is_some_and(|title| Some(title) != last)
            });
            if is_over(&self.chat) {
                return (asked, self.machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap());
            }
            let answer = answers.get(asked.len()).unwrap_or_else(|| panic!("nobody expects {:?}", title(&self.chat)));
            asked.push(title(&self.chat).unwrap());
            press(&mut self.chat, &card(answer));
        }
    }

    /// Has the model run a command that writes `file`, and says whether the user was asked. They allow it once.
    /// The model hears what came of it.
    fn writes(&mut self, file: &str) -> (bool, String) {
        let (asked, told) = self.runs(file, &format!("echo written > {file}"), &["allow-once"]);
        (!asked.is_empty(), told)
    }

    /// Has a command of the model connect to `site`: what the cards asked for, and what the proxy said.
    fn connects(&mut self, name: &str, site: &str, answers: &[&str]) -> (Vec<String>, bool) {
        let command = format!("curl -s -m 20 -w 'proxy said %{{http_connect}}' https://{site}/");
        let (asked, told) = self.runs(name, &command, answers);
        assert!(told.contains("proxy said "), "{told}");
        (asked, told.contains("proxy said 200"))
    }

    fn is_there(&self, file: &str) -> bool {
        Path::new(self.machine.world.directory().as_str()).join(file).exists()
    }

    fn quits(self) {
        let report = self.host.shutdown(PATIENCE);
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
    }
}

fn machine(name: &str) -> Machine {
    let machine = Machine::new(name);
    write(&Path::new(machine.world.directory().as_str()).join("notes.txt"), b"friday\n");
    machine
}

/// The documents of the rules, wherever they lie below the folder the extension reads them from.
fn documents(machine: &Machine) -> Vec<PathBuf> {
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
fn chosen(machine: &Machine) -> Vec<(String, String)> {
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

fn both(shell: &str, read: &str) -> Vec<(String, String)> {
    let own = |tool: &str, state: &str| (format!("builtin::{tool}"), state.to_owned());
    vec![own("read", read), own("shell", shell)]
}

/// The engine that runs asks, refuses and lets through as the user chose on the page, from the next call on, and
/// so does the next engine.
#[test]
fn the_engine_goes_by_the_rule_of_a_tool_at_once_and_after_a_restart() {
    let machine = machine("tool-rules");
    let mut run = Run::start(&machine);
    assert_eq!(shown(&run.tools, SHELL), is(Message::SettingsToolsStateEnabled));
    assert!(!run.writes("one.txt").0 && run.is_there("one.txt"), "a chat works by itself unless the user says so");
    let engines = machine.engine_processes();

    run.chooses(SHELL, "Ask", Message::SettingsToolsStateAsk);
    assert!(run.writes("two.txt").0 && run.is_there("two.txt"), "now the user is asked");
    run.chooses(SHELL, "Disable", Message::SettingsToolsStateDisabled);
    let (was_asked, told) = run.writes("three.txt");
    assert!(!was_asked && !run.is_there("three.txt"), "nothing runs and nobody is asked: {told}");
    assert_eq!(machine.engine_processes(), engines, "it is the engine that ran before");
    assert_eq!(chosen(&machine), [("builtin::shell".to_owned(), "disabled".to_owned())]);
    run.quits();

    let mut run = Run::start(&machine);
    assert_eq!(shown(&run.tools, SHELL), is(Message::SettingsToolsStateDisabled));
    assert!(!run.writes("four.txt").0 && !run.is_there("four.txt"), "the next engine goes by it too");
    // The last entry of the list says what counts without a choice.
    let (key, select) = control(&run.tools, SHELL);
    let words = I18nCatalog::new(Locale::EnUs);
    let ChoiceLabel::Text(inherited) = select.items.last().unwrap().label.clone() else { panic!("{select:?}") };
    assert!(inherited.contains(words.text(Message::SettingsToolsStateEnabled)), "{inherited}");
    choose_in(&mut run.tools, &key, &inherited);
    until_within(&mut run.tools, ENGINE_PATIENCE, "the end of the choice", |rt| {
        shown(rt, SHELL) == is(Message::SettingsToolsStateEnabled)
    });
    assert_eq!(chosen(&machine), []);
    assert!(!run.writes("five.txt").0 && run.is_there("five.txt"));
    run.quits();
}

/// Two windows change two rows of what both read before: both changes are kept, and both windows show them. A
/// change that cannot be written is said to be missing in its row, and what was there before stays and counts.
#[test]
fn no_change_of_two_windows_is_lost_and_one_that_is_not_written_says_so() {
    let machine = machine("tool-rules-two");
    let mut run = Run::start(&machine);
    let mut other = tools_of(&run.host);
    // Neither window has heard of the other one's change when it sends its own.
    let at = |rt: &Runtime<WindowShell>, rule: &str| control(rt, rule).0;
    let (first, second) = (at(&run.tools, SHELL), at(&other, READ));
    press_only(&mut run.tools, &first);
    press_only(&mut other, &second);
    let option = |key: &str, index: usize| format!("{key}#{index}");
    press_only(&mut run.tools, &option(&first, 2));
    press_only(&mut other, &option(&second, 1));
    for rt in [&mut run.tools, &mut other] {
        until_within(rt, ENGINE_PATIENCE, "both changes", |rt| {
            let both = [is(Message::SettingsToolsStateDisabled), is(Message::SettingsToolsStateAsk)];
            [shown(rt, SHELL), shown(rt, READ)] == both
        });
    }
    assert_eq!(chosen(&machine), both("disabled", "ask"));

    let document = documents(&machine).pop().unwrap();
    let (folder, before) = (document.parent().unwrap().to_owned(), std::fs::read(&document).unwrap());
    let may = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
    may(0o500);
    let key = at(&run.tools, READ);
    choose_in(&mut run.tools, &key, "Disable");
    until_within(&mut run.tools, ENGINE_PATIENCE, "the refusal", |rt| shown(rt, READ).2);
    may(0o700);
    let ask = Some(ChoiceLabel::from(Message::SettingsToolsStateAsk));
    assert_eq!(shown(&run.tools, READ).0, ask, "what counts is shown");
    assert_eq!(row(&run.tools, READ).unwrap().error, Some(Message::SettingsToolsNotSaved.into()));
    assert_eq!(std::fs::read(&document).unwrap(), before);
    assert_eq!(shown(&other, READ), is(Message::SettingsToolsStateAsk), "the other window did nothing");

    press(&mut run.tools, &format!("settings/tool-row:{READ}:retry"));
    until_within(&mut run.tools, ENGINE_PATIENCE, "the change", |rt| {
        shown(rt, READ) == is(Message::SettingsToolsStateDisabled)
    });
    assert_eq!(chosen(&machine), both("disabled", "disabled"));
    run.quits();
}

/// The tier of a chat decides whether its connections are asked about (EP-09): in the automatic one nobody is
/// asked, and the page says where they went. Where the user is asked, a site they allow for good is on the page,
/// and is asked about again as soon as it is taken back there (EP-05).
#[test]
fn a_tier_says_whether_a_connection_is_asked_about_and_the_page_takes_a_site_back() {
    let machine = machine("tool-rules-sites");
    let mut run = Run::start(&machine);
    let (free, asked_about) = ("www.free.test", "www.asked.test");
    assert_eq!(run.connects("free", free, &[]), (Vec::new(), true), "nobody is asked in the automatic tier");
    let place = |site: &str| format!("{site}:443");
    let lists = |rt: &Runtime<WindowShell>, key: &str| {
        let page = host_of(rt).page(id_of(rt)).unwrap();
        page.component::<Text>(&list_item_key(key, 0)).map(|text| text.words.clone())
    };
    until(&mut run.tools, "where it went", |rt| lists(rt, "settings/pass") == Some(place(free).into()));

    press(&mut run.chat, TIER_BUTTON);
    press(&mut run.chat, "conversation/tier-ask");
    let (asked, is_through) = run.connects("asked", asked_about, &["allow-once", "allow-always"]);
    assert_eq!((asked.last(), is_through), (Some(&place(asked_about)), true));
    until(&mut run.tools, "the site", |rt| lists(rt, "settings/site") == Some("asked.test".to_owned().into()));
    let (asked, is_through) = run.connects("again", "docs.asked.test", &["allow-once"]);
    assert_eq!((asked.len(), is_through), (1, true), "a name of the site is not asked about: {asked:?}");

    press(&mut run.tools, &list_item_key(SITES, 0));
    until(&mut run.tools, "no site", |rt| lists(rt, "settings/site").is_none());
    let (asked, is_through) = run.connects("after", asked_about, &["allow-once", "deny"]);
    assert_eq!((asked.last(), is_through), (Some(&place(asked_about)), false), "the site is asked about again");
    run.quits();
}
