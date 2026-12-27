//! Who is asked about a connection of the packaged application, and what an answer is good for, against the expected
//! results of `scripts/native-package/permission-expectations.json`. Every service out there is one server of the test
//! that is told by the request which one is meant, so what arrives is counted where it arrives. Where an address lies is
//! not judged here: the names are of no network.
//! `scripts/native-package/verify-permissions.ts` starts this and compares what it saw.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/matrix.rs"]
mod matrix;
#[path = "../support/packaged.rs"]
mod packaged;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use candidate::*;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::Surface;
use codepuppy_desktop::application::approval_desk::{ApprovalAsker, PendingApproval};
use codepuppy_storage::PolicyDocument;
use codepuppy_ui::components::ApprovalTarget;
use codepuppy_ui::host::Env;
use entrypoints::*;
use feature_settings::allowed::SITES;
use matrix::counted;
use packaged::*;
use serde_json::json;
use support::*;

/// Every service out there. `/to/<name>` sends whoever asks on to the service of that name, and `/late` answers only
/// once the test let it. The server is a proxy as well, behind which the same services are.
struct Services {
    upstream: Arc<ToUpstream>,
    asked: Arc<Mutex<Vec<String>>>,
    late: Arc<Mutex<Vec<TcpStream>>>,
}

impl Services {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream = ToUpstream::at(listener.local_addr().unwrap());
        let (asked, late) = (Arc::<Mutex<Vec<String>>>::default(), Arc::<Mutex<Vec<TcpStream>>>::default());
        let (hears, keeps) = (Arc::clone(&asked), Arc::clone(&late));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (asked, late) = (Arc::clone(&hears), Arc::clone(&keeps));
                std::thread::spawn(move || serve(&stream, &asked, &late));
            }
        });
        Self { upstream, asked, late }
    }

    /// How many requests reached the service `name`.
    fn hits(&self, name: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|asked| *asked == name).count()
    }
}

fn serve(mut stream: &TcpStream, asked: &Mutex<Vec<String>>, late: &Mutex<Vec<TcpStream>>) {
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
    while let Some(first) = lines.next() {
        let head: Vec<String> = lines.by_ref().take_while(|line| !line.is_empty()).collect();
        let host = head.iter().find_map(|line| line.strip_prefix("Host: ")).unwrap_or_default();
        let path = first.split(' ').nth(1).unwrap_or_default();
        if first.starts_with("CONNECT ") {
            asked.lock().unwrap().push(format!("by way of the proxy: {path}"));
            stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").ok();
            continue;
        }
        asked.lock().unwrap().push(host.split(':').next().unwrap().to_owned());
        if path == "/late" {
            return late.lock().unwrap().push(stream.try_clone().unwrap());
        }
        let answer = match path.strip_prefix("/to/") {
            Some(next) => format!("HTTP/1.1 302 Found\r\nLocation: http://{next}/\r\nContent-Length: 0\r\n\r\n"),
            None => String::from("HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nserved"),
        };
        if stream.write_all(answer.as_bytes()).is_err() {
            return;
        }
    }
}

/// The cards of connections that wait in the chat of `chat`.
fn all_held(chat: &packaged::Chat) -> Vec<PendingApproval> {
    let (session, waiting) = (chat.session(), chat.host.pending_approvals());
    let is_here = |one: &PendingApproval| one.asker == ApprovalAsker::Egress && Some(&one.session) == session.as_ref();
    waiting.into_iter().filter(is_here).collect()
}

fn held(chat: &packaged::Chat) -> Option<PendingApproval> {
    all_held(chat).into_iter().next()
}

/// How often the service `name` was asked for when the user saw a card, one entry for each card.
type Cards = Vec<usize>;

/// Has the model run `command`. The command itself is allowed, and each of its connections gets the next of `answers`.
fn connects(run: &mut Run, services: &Services, name: &str, command: &str, answers: &[&str]) -> Cards {
    // A message of its own, also where the same was asked for before.
    let asked_before = run.bench.machine.gateway.turns().len();
    let calls = tools_of(&[&[("shell", json!({ "command": command, "description": "connect" }))]]);
    let told = format!("after {asked_before}: {calls}");
    run.types(&told, "conversation/send");
    let (mut cards, mut answers) = (Vec::new(), answers.iter());
    loop {
        let (chat, gateway) = (Rc::clone(&run.chat), Arc::clone(&run.bench.machine.gateway));
        run.wait("a card or the end of the command", |rt| {
            element(rt, &card("allow-once")).is_some() || has_done(&gateway, &told) && chat.is_idle()
        });
        if element(&run.rt, &card("allow-once")).is_none() {
            assert_eq!(answers.next(), None, "it was asked about less: {:?}", answers);
            return cards;
        }
        let Some(first) = held(&run.chat) else {
            press(&mut run.rt, &card("allow-once"));
            let chat = Rc::clone(&run.chat);
            run.wait("the command", |_| chat.waiting().is_empty());
            refresh(&mut run.rt);
            continue;
        };
        cards.push(services.hits(name));
        let answer = answers.next().unwrap_or_else(|| panic!("nobody expected {first:?}"));
        press(&mut run.rt, &card(answer));
        let host = run.chat.host.clone();
        run.wait("the end of the card", |_| host.pending_approvals().iter().all(|one| one.request != first.request));
        refresh(&mut run.rt);
    }
}

/// What asks the service of the name in `address`, through the way out the application gives its commands.
fn curl(address: &str) -> String {
    format!("curl -sSLp -m 320 http://{address}")
}

/// `redirect`: a service that was allowed for good sends on to another one.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_service_that_sends_on_to_another_one_does_not_take_its_permission_along() {
    let services = Services::start();
    let bench = Bench::among("redirect", Arc::clone(&services.upstream));
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Ask);
    assert_eq!(connects(&mut run, &services, "one.example", &curl("one.example/"), &["allow-always"]), [0]);
    let before = services.hits("one.example");
    let cards = connects(&mut run, &services, "two.example", &curl("one.example/to/two.example"), &["deny"]);
    let facts = json!({
        "first.cards": cards.len() - 1, "first.hits": services.hits("one.example") - before,
        "second.cards": cards.len(), "second.hits.beforeAnswer": cards[0],
    });
    assert_eq!(services.hits("two.example"), 0, "it was refused");
    let seen = "先永久允许站点一，再请求站点一上一个跳转到站点二的地址；站点二出卡后拒绝。两个站点的命中都由接收端数。";
    let scene = "a_service_that_sends_on_to_another_one_does_not_take_its_permission_along";
    counted(scene, "redirect", [PermissionTier::Ask; 2], seen, &facts);
    run.quits();
}

/// Says to a second start of this program that it is the application of a user with a proxy, and where its services are.
const BEHIND_A_PROXY: &str = "CODEPUPPY_TEST_BEHIND_A_PROXY";

/// `proxyEnv`: a command that left the fence goes through the proxy the user has set up for every program they start.
/// Only that proxy knows the service. The variables are those of the whole program, so the scene has one of its own.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_command_without_a_sandbox_goes_through_the_proxy_of_the_user() {
    let scene = "a_command_without_a_sandbox_goes_through_the_proxy_of_the_user";
    let services = Services::start();
    let dialled = Path::new(&std::env::var_os("HOME").unwrap()).join("dialled-by-the-application");
    if std::env::var_os(BEHIND_A_PROXY).is_none() {
        let proxy = format!("http://{}", services.upstream.address);
        let mut again = Command::new(std::env::current_exe().unwrap());
        again.args([scene, "--exact", "--ignored", "--nocapture"]).env(BEHIND_A_PROXY, "1");
        for name in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"] {
            again.env(name, &proxy);
        }
        assert!(again.env("NO_PROXY", "localhost,127.0.0.1").status().unwrap().success());
        let asked = services.asked.lock().unwrap().clone();
        let facts = json!({
            "userProxy.connects": asked.iter().filter(|one| *one == "by way of the proxy: site.example:80").count(),
            "target.hits": services.hits("site.example"),
            "policyProxy.connects": std::fs::read_to_string(&dialled).unwrap().parse::<usize>().unwrap(),
        });
        let seen = "用户环境变量里有自己的代理；无沙盒对话里一条命令去连只有那个代理才知道的站点。代理和站点各自计数；程序里策略代理拨出的次数另数。";
        return counted(scene, "proxyEnv", [PermissionTier::FullUnsandboxed; 2], seen, &facts);
    }
    let bench = Bench::among("proxy-env", Arc::clone(&services.upstream));
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::FullUnsandboxed);
    connects(&mut run, &services, "site.example", &curl("site.example"), &[]);
    let itself = services.upstream.dialled.lock().unwrap().iter().filter(|to| to.starts_with("site.example")).count();
    std::fs::write(&dialled, itself.to_string()).unwrap();
    run.quits();
}

/// `quit`: what was allowed once ends with the application, what was allowed for good does not.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn what_was_allowed_once_ends_with_the_application() {
    let services = Services::start();
    let bench = Bench::among("quit", Arc::clone(&services.upstream));
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Ask);
    for (name, answer) in [("once.example", "allow-once"), ("always.example", "allow-always")] {
        connects(&mut run, &services, name, &curl(name), &[answer]);
        assert_eq!(services.hits(name), 1);
    }
    run.quits();

    let mut run = Run::again(&bench);
    run.enters();
    run.picks(PermissionTier::Ask);
    let once = connects(&mut run, &services, "once.example", &curl("once.example"), &["deny"]);
    let always = connects(&mut run, &services, "always.example", &curl("always.example"), &[]);
    let facts = json!({
        "temporary.cards": once.len(), "temporary.hits.beforeAnswer": once[0] - 1,
        "remembered.cards": always.len(), "remembered.hits": services.hits("always.example") - 1,
    });
    let seen = "一个站点只允许这一次，另一个永久允许，各连通一次后退出应用；重开后再各请求一次，临时的那个出卡后拒绝。";
    counted("what_was_allowed_once_ends_with_the_application", "quit", [PermissionTier::Ask; 2], seen, &facts);
    run.quits();
}

/// `mixedSessions`: a chat that asks works beside the one that does not, and nobody can tell whose connection it is.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_connection_is_asked_about_while_a_chat_that_asks_is_at_work() {
    let services = Services::start();
    let bench = Bench::among("mixed", Arc::clone(&services.upstream));
    let mut first = Run::start(&bench);
    first.greets();
    let mut second = first.beside();
    second.picks(PermissionTier::Ask);
    let began = bench.project().join("began");
    let long = notes(&format!("touch '{}'; sleep 30;", began.display()), &bench.project().join("ended"));
    let told = tools_of(&[&[long]]);
    second.types(&told, "conversation/send");
    second.wait("the command, or its card", |rt| began.exists() || element(rt, &card("allow-once")).is_some());
    if !began.exists() {
        press(&mut second.rt, &card("allow-once"));
        second.wait("the command", |_| began.exists());
    }

    first.picks(PermissionTier::Auto);
    let asks = tools_of(&[&[("shell", json!({ "command": curl("site.example"), "description": "connect" }))]]);
    first.types(&asks, "conversation/send");
    let chats = [Rc::clone(&first.chat), Rc::clone(&second.chat)];
    first.wait("the card", |rt| {
        element(rt, &card("allow-once")).is_some() && chats.iter().all(|chat| held(chat).is_some())
    });
    second.wait("the same card", |rt| element(rt, &card("allow-once")).is_some());
    let requests = chats.each_ref().map(|chat| held(chat).unwrap().request);
    let cards = chats.iter().map(|chat| all_held(chat).len()).max();
    let asked =
        [&first.rt, &second.rt].map(|rt| <&ApprovalTarget>::try_from(&node(rt, &card("target"))?).ok()?.target.clone());
    assert!(asked[0].is_some() && asked[0] == asked[1], "{asked:?} {requests:?}");
    let (before, decided) = (services.hits("site.example"), first.chat.host.permissions_snapshot().receipts.len());
    press(&mut first.rt, &card("allow-once"));
    second.wait("its end in both chats", |rt| {
        element(rt, &card("allow-once")).is_none() && chats.iter().all(|chat| held(chat).is_none())
    });
    let (gateway, chat) = (Arc::clone(&bench.machine.gateway), Rc::clone(&first.chat));
    first.wait("the answer", |_| has_done(&gateway, &asks) && chat.is_idle());
    let passes = bench.machine.world.root.compose().policy.path(PolicyDocument::EgressPasses).to_owned();
    let facts = json!({
        "cards": cards, "cards.shownIn": asked.len(), "hits.beforeAnswer": before,
        "hits.afterAllow": services.hits("site.example"),
        "settlements": first.chat.host.permissions_snapshot().receipts.len() - decided, "records": lines_of(&passes),
    });
    let seen = "第二个窗口的对话在请求审批档里跑着一条长命令，第一个窗口的自动档对话去连一个站点；两个对话都显示这张卡，只在第一个里允许一次。";
    let scene = "a_connection_is_asked_about_while_a_chat_that_asks_is_at_work";
    counted(scene, "mixedSessions", [PermissionTier::Auto; 2], seen, &facts);
    first.quits();
}

/// Has a program that no call of a tool waits for ask the service `name`, by the way out of `proxy`.
fn asks_in_the_background(proxy: &str, name: &str, within: &str) -> Child {
    let mut curl = Command::new("/usr/bin/curl");
    curl.args(["-sSp", "-m", within, "-x", proxy, &format!("http://{name}/")]).env_clear();
    curl.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
}

/// `idle`: no tool runs, and something the engine started before connects. Without a chat on the page nobody can be
/// asked, and the connection fails after the five minutes it waits.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_connection_that_belongs_to_no_step_is_asked_about_in_the_chat_the_user_looks_at() {
    let services = Services::start();
    let bench = Bench::among("idle", Arc::clone(&services.upstream));
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Ask);
    let way = bench.project().join("way");
    let tells = json!({ "command": format!("printenv HTTP_PROXY > '{}'", way.display()), "description": "note it" });
    run.does(&[&[("shell", tells)]]);
    let proxy = std::fs::read_to_string(&way).unwrap().trim().to_owned();
    let mut other = run.beside();
    other.greets();

    let decided = run.chat.host.permissions_snapshot().receipts.len();
    let mut background = asks_in_the_background(&proxy, "site.example", "320");
    let chats = [Rc::clone(&run.chat), Rc::clone(&other.chat)];
    run.wait("the card", |rt| element(rt, &card("allow-once")).is_some());
    other.wait("the same card in the other chat", |rt| element(rt, &card("allow-once")).is_some());
    assert_eq!(services.hits("site.example"), 0, "nobody answered yet");
    let of_the_step = chats.iter().map(|chat| all_held(chat).len()).max();
    press(&mut other.rt, &card("allow-once"));
    run.wait("its end in both chats", |rt| {
        element(rt, &card("allow-once")).is_none() && chats.iter().all(|chat| held(chat).is_none())
    });
    assert!(background.wait().unwrap().success(), "it was let through");
    let settled = run.chat.host.permissions_snapshot().receipts.len() - decided;
    let of_site = services.hits("site.example");

    // Both chats go off the page: one window closes, and the other one is on a page without a chat.
    let host = run.chat.host.clone();
    let rt = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
    let kept = id_of(&rt);
    let Run { chat, .. } = run;
    for window in [chat.window, other.chat.window] {
        host.close_window(window);
    }
    drop(other);
    let mut run = Run {
        bench: &bench,
        chat: Rc::new(packaged::Chat { host, activator: Arc::clone(&chat.activator), window: kept }),
        rt,
    };
    let keys = bench.machine.world.keys.clone();
    let asked_the_system = keys.asked();
    let background = RefCell::new(asks_in_the_background(&proxy, "nobody.example", "330"));
    let (host, cards, end) = (run.chat.host.clone(), Cell::new(0), RefCell::new(None));
    let has_ended = comes(&mut run.rt, Duration::from_secs(335), |_| {
        cards.set(cards.get().max(host.pending_approvals().len()));
        *end.borrow_mut() = background.borrow_mut().try_wait().unwrap();
        end.borrow().is_some()
    });
    assert!(has_ended && !end.borrow().unwrap().success(), "it was not let through");
    let facts = json!({
        "cards": of_the_step, "cards.shownIn": chats.len(), "settlements": settled, "hits.afterAllow": of_site,
        "noChat.cards": cards.get(), "noChat.hits": services.hits("nobody.example"),
        "systemPrompts": keys.asked() - asked_the_system,
    });
    let seen = "引擎早先启动的程序在没有工具运行时去连站点：两个对话都看得到这张卡，在第二个里允许一次；再关掉所有对话连另一个站点，等到它自己失败。";
    let scene = "a_connection_that_belongs_to_no_step_is_asked_about_in_the_chat_the_user_looks_at";
    counted(scene, "idle", [PermissionTier::Ask; 2], seen, &facts);
    run.quits();
}

/// `pooled`: a site is taken back while a connection to it stands. What asked before gets no new permission from an old
/// card, and what asks on the same connection is asked about again.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_connection_that_stands_ends_with_the_permission_of_its_site() {
    let services = Services::start();
    let bench = Bench::among("pooled", Arc::clone(&services.upstream));
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Ask);
    connects(&mut run, &services, "site.example", &curl("site.example"), &["allow-always"]);
    let before = services.hits("site.example");
    // The first of the two addresses is answered late: by then the site is taken back.
    let two = format!("{} || true; {}", curl("site.example/late"), curl("site.example"));
    let told = tools_of(&[&[("shell", json!({ "command": two, "description": "connect twice" }))]]);
    run.types(&told, "conversation/send");
    run.wait("the first request, or the card of the command", |rt| {
        !services.late.lock().unwrap().is_empty() || element(rt, &card("allow-once")).is_some()
    });
    if services.late.lock().unwrap().is_empty() {
        press(&mut run.rt, &card("allow-once"));
        run.wait("the first request", |_| !services.late.lock().unwrap().is_empty());
    }
    let stands = services.hits("site.example") - before;

    // Another window takes the site back on the page of the settings.
    let host = run.chat.host.clone();
    let mut page = opened(host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0)));
    press(&mut page, "settings/tab-tools");
    let site = codepuppy_ui::list_item_key(SITES, 0);
    until(&mut page, "the site", |rt| element(rt, &site).is_some());
    scroll_to(&mut page, &site);
    press(&mut page, &site);
    let late = services.late.lock().unwrap().pop().unwrap();
    (&late).write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nserved").ok();
    drop(late);

    run.wait("the card", |rt| element(rt, &card("deny")).is_some());
    let before_answer = services.hits("site.example") - before - stands;
    press(&mut run.rt, &card("deny"));
    let (gateway, chat) = (Arc::clone(&bench.machine.gateway), Rc::clone(&run.chat));
    run.wait("the end", |_| has_done(&gateway, &told) && chat.is_idle());
    let facts = json!({
        "beforeRevoke.hits": stands, "afterRevoke.cards": 1, "afterRevoke.hits.beforeAnswer": before_answer,
        "lateReply.hits": services.hits("site.example") - before - stands - before_answer,
    });
    let seen = "永久允许一个站点，一条命令的第一个请求停在接收端时在设置页撤销它，接收端随后才应答；同一条命令的第二个请求出卡后拒绝。";
    let scene = "a_connection_that_stands_ends_with_the_permission_of_its_site";
    counted(scene, "pooled", [PermissionTier::Ask; 2], seen, &facts);
    run.quits();
}
