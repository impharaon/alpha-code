//! Scenario (EP-02): the page of the tools over the engine of this repository. What the user chooses there is
//! written by the desktop and read by the engine's extension, which goes by it from the next call of a tool on.
//! Nothing is replaced for it but the model.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/asking.rs"]
mod asking;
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
use std::process::Command;

use asking::*;
use candidate::{ENGINE_PATIENCE, Machine};
use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::WindowShell;
use codepuppy_permissions::protected::TOOL_POLICY_FOLDER;
use codepuppy_ui::components::{SaveStatus, Select, SettingRow, Text};
use codepuppy_ui::host::{ElementInfo, Env, Key, Mods, Runtime};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message, Node, list_item_key};
use entrypoints::*;
use feature_conversation::{COMPOSER, SEND};
use feature_settings::allowed::SITES;
use serde_json::Value;
use support::*;

const SHELL: &str = "tool:builtin::shell";
const READ: &str = "tool:builtin::read";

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

/// Opens the select `key` and presses the option that shows `text`.
#[track_caller]
fn pick(rt: &mut Runtime<WindowShell>, key: &str, text: &str) {
    press(rt, key);
    let of_it = |info: &ElementInfo| info.key.as_deref().is_some_and(|own| own.starts_with(&format!("{key}#")));
    let option = rt.elements().into_iter().find(|info| of_it(info) && info.label.as_deref() == Some(text));
    let option = option.and_then(|info| info.key).unwrap_or_else(|| panic!("{key} does not offer {text}"));
    press(rt, &option);
}

/// Has `git` do `step` in `folder`.
fn git(folder: &Path, step: &[&str]) {
    let user = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
    assert!(Command::new("git").current_dir(folder).args(user).args(step).status().unwrap().success());
}

impl Run<'_> {
    /// The user chooses `state` for `rule`, and the page has it back from the engine.
    fn chooses(&mut self, rule: &str, state: &str, shows: Message) {
        let key = control(&self.tools, rule).0;
        pick(&mut self.tools, &key, state);
        until_within(&mut self.tools, ENGINE_PATIENCE, "the choice", |rt| shown(rt, rule) == is(shows));
    }

    /// Has the model run a command that writes `file`, and says whether the user was asked. They allow it once.
    /// The model hears what came of it.
    fn writes(&mut self, file: &str) -> (bool, String) {
        let (asked, told) = self.runs(file, &format!("echo written > {file}"), &["allow-once"]);
        (!asked.is_empty(), told)
    }

    fn is_there(&self, file: &str) -> bool {
        Path::new(self.machine.world.directory().as_str()).join(file).exists()
    }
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
    pick(&mut run.tools, &key, &inherited);
    until_within(&mut run.tools, ENGINE_PATIENCE, "the end of the choice", |rt| {
        shown(rt, SHELL) == is(Message::SettingsToolsStateEnabled)
    });
    assert_eq!(chosen(&machine), []);
    assert!(!run.writes("five.txt").0 && run.is_there("five.txt"));
    run.quits();
}

/// A project without a rule of its own goes by those of every place. Its page says what the engine does there, and
/// not what holds where nobody has chosen anything.
#[test]
fn a_project_says_and_does_what_every_place_has_chosen_until_it_has_a_rule_of_its_own() {
    const OWN: &str = "class:builtin";
    let machine = machine("tool-rules-everywhere");
    for step in [&["init", "--quiet"][..], &["commit", "--quiet", "--allow-empty", "-m", "first"]] {
        git(Path::new(machine.world.directory().as_str()), step);
    }
    let mut run = Run::start(&machine);
    let turns_to = |rt: &mut Runtime<WindowShell>, at: usize| press(rt, &list_item_key("settings/tool-scope", at));
    assert_eq!(shown(&run.tools, OWN), is(Message::SettingsToolsStateEnabled));
    turns_to(&mut run.tools, 0);
    until_within(&mut run.tools, ENGINE_PATIENCE, "the rules of every place", |rt| row(rt, OWN).is_some());
    run.chooses(OWN, "Disable", Message::SettingsToolsStateDisabled);

    turns_to(&mut run.tools, 1);
    until_within(&mut run.tools, ENGINE_PATIENCE, "the rules of the project", |rt| {
        row(rt, SHELL).is_some() && shown(rt, SHELL) == is(Message::SettingsToolsStateDisabled)
    });
    assert_eq!(shown(&run.tools, OWN), is(Message::SettingsToolsStateDisabled), "the kind says what its tools go by");
    assert!(!run.writes("one.txt").0 && !run.is_there("one.txt"), "nothing runs there");

    run.chooses(OWN, "Ask", Message::SettingsToolsStateAsk);
    assert!(run.writes("two.txt").0 && run.is_there("two.txt"), "the project has a rule of its own now");
    run.quits();
}

/// "Always in this project" is said of a folder. The engine calls a new repository by its folder, then by its first
/// commit, then by its remote, which every copy has as well: what the user allowed and switched off there counts until
/// they take it back there, and in no copy.
#[test]
fn what_is_said_of_a_new_repository_outlives_every_name_of_it_and_counts_in_no_copy() {
    const COMMANDS: [&str; 2] = ["echo allowed-when-it-was-new", "echo allowed-after-a-commit"];
    const TOOLS: [&str; 2] = [READ, "tool:builtin::glob"];
    /// How often the user is asked about each of the commands, and which of the tools are switched off.
    fn counts(run: &mut Run<'_>, now: &str) -> (Vec<usize>, Vec<bool>) {
        choose_tier(&mut run.chat, PermissionTier::Ask);
        let mut asks =
            |(at, command): (usize, &&str)| run.runs(&format!("{now}-{at}"), command, &["allow-once"]).0.len();
        let asked = COMMANDS.iter().enumerate().map(&mut asks).collect();
        (asked, TOOLS.iter().map(|tool| shown(&run.tools, tool) == is(Message::SettingsToolsStateDisabled)).collect())
    }
    let machine = machine("tool-rules-names");
    let project = PathBuf::from(machine.world.directory().as_str());
    let copy = TempRoot::new("tool-rules-copy", BuildChannel::Dev);
    std::fs::create_dir_all(&copy.path).unwrap();
    let copy_at = copy.path.canonicalize().unwrap();
    let allows = |run: &mut Run<'_>, at: usize| {
        assert_eq!(run.runs(&format!("allows-{at}"), COMMANDS[at], &["allow-always"]).0, [COMMANDS[at]]);
        run.chooses(TOOLS[at], "Disable", Message::SettingsToolsStateDisabled);
    };

    git(&project, &["init", "--quiet"]);
    let mut run = Run::start(&machine);
    choose_tier(&mut run.chat, PermissionTier::Ask);
    allows(&mut run, 0);
    run.quits();

    git(&project, &["commit", "--quiet", "--allow-empty", "-m", "first"]);
    let mut run = Run::start(&machine);
    let mut seen = vec![counts(&mut run, "committed")];
    allows(&mut run, 1);
    run.quits();

    git(&copy_at, &["init", "--quiet"]);
    for folder in [&project, &copy_at] {
        git(folder, &["remote", "add", "origin", "https://git.example.test/acme/notes.git"]);
    }
    let mut run = Run::start(&machine);
    seen.push(counts(&mut run, "remote"));
    let mut listed = allowed(&run.tools);
    let first = listed.iter().position(|rule| *rule == COMMANDS[0]).unwrap();
    run.takes_back(first);
    until(&mut run.tools, "the end of the first rule", |rt| !allowed(rt).contains(&COMMANDS[0].to_owned()));
    seen.push(counts(&mut run, "taken-back"));

    let copy_at = CanonicalDirectory::new(copy_at.to_str().unwrap()).unwrap();
    let host = run.host.clone();
    let mut chat = opened(host.open_window_in(copy_at.clone()).headless(VIEWPORT, Env::new(false, 2.0)));
    go_to_chat_alone(&mut chat);
    let tools = tools_in(host.open_window_in(copy_at));
    let mut in_the_copy = Run { machine: &machine, host, chat, tools };
    seen.push(counts(&mut in_the_copy, "copy"));
    assert_eq!(allowed(&in_the_copy.tools), [""; 0]);
    drop(in_the_copy);
    run.quits();

    listed.sort();
    let [yes, no] = [true, false];
    assert_eq!(
        (listed, seen),
        (
            Vec::from([COMMANDS[1].to_owned(), COMMANDS[0].to_owned()]),
            vec![
                (vec![0, 1], vec![yes, no]),
                (vec![0, 0], vec![yes, yes]),
                (vec![1, 0], vec![yes, yes]),
                (vec![1, 1], vec![no, no]),
            ]
        )
    );
}

/// Two windows change two rows of what both read before: both changes are kept, and both windows show them. A
/// change that cannot be written is said to be missing in its row, and what was there before stays and counts.
#[test]
fn no_change_of_two_windows_is_lost_and_one_that_is_not_written_says_so() {
    let machine = machine("tool-rules-two");
    let mut run = Run::start(&machine);
    let mut other = asking::tools_of(&run.host);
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
    pick(&mut run.tools, &key, "Disable");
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

/// A damaged document turns every tool off. The reset moves it away and keeps it, and what was allowed for good goes
/// with it: the engine goes by what holds without a choice, and the user is asked again.
#[test]
fn a_damaged_document_is_put_aside_with_what_was_allowed_for_good() {
    const COMMAND: &str = "echo written > one.txt";
    let machine = machine("tool-rules-damaged");
    let mut run = Run::start(&machine);
    run.chooses(READ, "Ask", Message::SettingsToolsStateAsk);
    choose_tier(&mut run.chat, PermissionTier::Ask);
    assert_eq!(run.runs("first", COMMAND, &["allow-always"]).0, [COMMAND]);
    assert_eq!(run.runs("again", COMMAND, &[]).0, [""; 0]);

    let document = documents(&machine).pop().unwrap();
    write(&document, b"{");
    press(&mut run.tools, "settings/tab-general");
    press(&mut run.tools, "settings/tab-tools");
    until_within(&mut run.tools, ENGINE_PATIENCE, "the damage", |rt| element(rt, "settings/tools-reset").is_some());
    let (asked, told) = run.runs("off", COMMAND, &[]);
    assert!(asked.is_empty() && !told.is_empty(), "{told}");

    press(&mut run.tools, "settings/tools-reset");
    until_within(&mut run.tools, ENGINE_PATIENCE, "the reset", |rt| {
        element(rt, "settings/tools-damaged").is_none() && shown(rt, READ) == is(Message::SettingsToolsStateEnabled)
    });
    assert_eq!(chosen(&machine), []);
    let beside = std::fs::read_dir(document.parent().unwrap()).unwrap().map(|entry| entry.unwrap().path());
    assert_eq!(beside.map(|file| std::fs::read(file).unwrap()).collect::<Vec<_>>(), [b"{"], "it is kept");
    assert_eq!(run.runs("asked", COMMAND, &["allow-once"]).0, [COMMAND]);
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

    choose_tier(&mut run.chat, PermissionTier::Ask);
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

/// BR-09 and AC-18 (`deny`, `private`): `curl` keeps to itself what a proxy says, and the model is told all the same
/// why its command got nowhere and where the user can allow it. Nobody is asked a second time.
#[test]
fn the_model_reads_why_a_connection_was_refused_and_where_to_allow_it() {
    let machine = machine("tool-rules-refused");
    let mut run = Run::start(&machine);
    let command = |site: &str| format!("curl -s -m 20 https://{site}/; echo \"ended=$?\"");
    let (asked, told) = run.runs("private", &command("10.0.0.9"), &[]);
    assert!(asked.is_empty() && told.starts_with("ended=56"), "{told}");
    assert!(told.contains("Code Puppy 的联网保护") && told.contains("改为「请求审批」后再访问"), "{told}");

    choose_tier(&mut run.chat, PermissionTier::Ask);
    let (asked, told) = run.runs("denied", &command("www.denied.test"), &["allow-once", "deny"]);
    assert_eq!(asked.last().map(String::as_str), Some("www.denied.test:443"));
    assert_eq!(asked.len(), 2, "the command and its connection, and no more: {asked:?}");
    assert!(told.starts_with("ended=56") && told.contains("用户拒绝了这次联网"), "{told}");
    assert!(told.contains("再访问，对话里会重新询问"), "{told}");
    run.quits();
}

/// AC-15 (`steps`, `sameRoot`): the user changes the tier while a command of a step that asks is at work. What it
/// connects to is still asked about, and the next step goes out by itself.
#[test]
fn a_command_at_work_is_asked_about_after_its_chat_was_given_the_automatic_tier() {
    let machine = machine("tool-rules-steps");
    let mut run = Run::start(&machine);
    choose_tier(&mut run.chat, PermissionTier::Ask);
    let waits =
        "while [ ! -e go ]; do sleep 0.1; done; curl -s -m 20 -w 'proxy said %{http_connect}' https://late.test/";
    run.is_asked("late", waits);
    press(&mut run.chat, &card("allow-once"));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the command", |rt| element(rt, &card("title")).is_none());

    choose_tier(&mut run.chat, PermissionTier::Auto);
    fill(&mut run.chat, COMPOSER, "go on by yourself");
    key(&mut run.chat, Key::Enter, Mods::NONE);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the queue", |rt| waiting(rt) == ["go on by yourself"]);
    for said in ["it got nowhere", "said after both"] {
        machine.gateway.says_next(said);
    }
    write(&Path::new(machine.world.directory().as_str()).join("go"), b"");
    until_within(&mut run.chat, ENGINE_PATIENCE, "a card, or the end of it", |rt| {
        asks_for(rt).is_some() || shows(rt, "said after both")
    });
    assert_eq!(asks_for(&run.chat).as_deref(), Some("late.test:443"), "it still asks");
    press(&mut run.chat, &card("deny"));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the answer", |rt| {
        shows(rt, "said after both") && element(rt, SEND).is_some()
    });
    assert_eq!(run.connects("next", "next.test", &[]), (Vec::new(), true), "the next step works by itself");
    run.quits();
}
