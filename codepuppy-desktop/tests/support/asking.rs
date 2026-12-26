//! A user with a chat over a real engine and a page of the settings beside it, and what the user is asked about
//! while the model works.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::components::ApprovalTarget;
use codepuppy_ui::host::{Env, Runtime};
use feature_conversation::COMPOSER;
use serde_json::json;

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
    let mut rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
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

/// The user of `account` signs in, picks a model and is in the chat of the project.
fn enters(machine: &Machine, chat: &mut Runtime<WindowShell>, account: &str) {
    if account_of(host_of(chat)).as_deref() != Some(account) {
        go(chat, Surface::Account);
        sign_in(&machine.world, chat, "account/sign-in", account);
    }
    go(chat, Surface::Models);
    press(chat, "models/picker");
    until_within(chat, ENGINE_PATIENCE, "the models", |rt| {
        offers(rt, "models/picker-option-platform", MODEL).is_some()
    });
    choose(chat, "models/picker-option-platform", MODEL);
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

    /// Has the model ask for `command` as the call `name`, and answer `reply` to what comes of it. Without one
    /// nothing is to come of it.
    fn sends(&mut self, name: &str, command: &str, reply: Option<&str>) {
        let input = json!({ "command": command, "description": "do it" });
        self.machine.gateway.calls_next(&format!("call_{name}"), "shell", &input);
        if let Some(reply) = reply {
            self.machine.gateway.says_next(reply);
        }
        fill(&mut self.chat, COMPOSER, &format!("do {name}"));
        press(&mut self.chat, "conversation/send");
    }

    fn is_idle(rt: &Runtime<WindowShell>) -> bool {
        let host = host_of(rt);
        let session = host.chat(id_of(rt)).and_then(|chat| chat.session);
        let snapshot = host.session_snapshot();
        let timeline = session.and_then(|session| snapshot.timeline(&session));
        timeline.is_some_and(|timeline| timeline.status() == &ExecutionStatus::Idle)
    }

    /// Has the model run `command` as the call `name`. Every card that comes is answered with the next of
    /// `answers`. Returns what the cards asked for and what the model was told of the call.
    pub fn runs(&mut self, name: &str, command: &str, answers: &[&str]) -> (Vec<String>, String) {
        let reply = format!("said after {name}");
        self.sends(name, command, Some(&reply));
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
            let answer =
                answers.get(asked.len()).unwrap_or_else(|| panic!("nobody expects {:?}", asks_for(&self.chat)));
            asked.push(asks_for(&self.chat).unwrap());
            press(&mut self.chat, &card(answer));
        }
    }

    /// The same up to the first card, which waits. Returns what it asks for.
    pub fn is_asked(&mut self, name: &str, command: &str) -> String {
        self.sends(name, command, None);
        until_within(&mut self.chat, ENGINE_PATIENCE, "the card", |rt| asks_for(rt).is_some());
        asks_for(&self.chat).unwrap()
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

    pub fn quits(self) {
        let report = self.host.shutdown(PATIENCE);
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
    }
}
