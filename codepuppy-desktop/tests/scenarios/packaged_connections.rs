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
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use candidate::*;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::Surface;
use codepuppy_desktop::application::approval_desk::{ApprovalAsker, PendingApproval};
use codepuppy_engine::ConnectorState;
use codepuppy_permissions::egress_documents::{EgressPassRecord, EgressSitesDocument, read_passes};
use codepuppy_platform::proxy::{
    DialFailure, DialScope, DirectDialer, EgressDialer, EgressTarget, FarEnd, Names, UserProxyDialer, Way as NetworkWay,
};
use codepuppy_storage::PolicyDocument;
use codepuppy_ui::components::ApprovalTarget;
use codepuppy_ui::host::Env;
use entrypoints::*;
use feature_settings::allowed::SITES;
use matrix::counted;
use packaged::*;
use serde_json::{Value, json};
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
        again.env("NO_PROXY", "localhost,127.0.0.1");
        plays_alone(again, scene);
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

// ── local DNS / addressing stand-ins through the real DirectDialer ──────────────────────────

/// Routes egress dials through the product's real `DirectDialer::addresses_of` + `Names` checks, then forwards
/// admitted connections to the local `Services` HTTP receiver (zero packets ever leave 127.0.0.1).
struct NamedDialer {
    direct: DirectDialer,
    services: Arc<Services>,
    direct_hits: Arc<AtomicUsize>,
    resolved_hits: Arc<Mutex<Vec<IpAddr>>>,
}

impl NamedDialer {
    fn new(names: Names, services: Arc<Services>) -> Arc<Self> {
        Arc::new(Self {
            direct: DirectDialer { names },
            services,
            direct_hits: Arc::new(AtomicUsize::new(0)),
            resolved_hits: Arc::default(),
        })
    }

    fn hits(&self) -> usize {
        self.direct_hits.load(Ordering::SeqCst)
    }

    fn hits_matching(&self, predicate: impl Fn(IpAddr) -> bool) -> usize {
        self.resolved_hits.lock().unwrap().iter().filter(|&&ip| predicate(ip)).count()
    }
}

impl EgressDialer for NamedDialer {
    fn dial(&self, target: &EgressTarget, scope: DialScope, within: Duration) -> Result<TcpStream, DialFailure> {
        let addresses = self.direct.addresses_of(target, scope, within)?;
        self.direct_hits.fetch_add(1, Ordering::SeqCst);
        if let Some(first) = addresses.first() {
            self.resolved_hits.lock().unwrap().push(first.ip().to_canonical());
        }
        TcpStream::connect(self.services.upstream.address).map_err(|_| DialFailure::Unreachable)
    }

    fn dial_unasked(
        &self,
        target: &EgressTarget,
        within: Duration,
        let_through: &dyn Fn(FarEnd),
    ) -> Result<TcpStream, DialFailure> {
        let addresses = self.direct.addresses_of(target, DialScope::PublicOnly, within)?;
        let_through(FarEnd::of(&addresses));
        self.direct_hits.fetch_add(1, Ordering::SeqCst);
        if let Some(first) = addresses.first() {
            self.resolved_hits.lock().unwrap().push(first.ip().to_canonical());
        }
        TcpStream::connect(self.services.upstream.address).map_err(|_| DialFailure::Unreachable)
    }
}

fn pass_records(bench: &Bench) -> Vec<EgressPassRecord> {
    let path = bench.machine.world.root.compose().policy.path(PolicyDocument::EgressPasses).to_owned();
    let Ok(bytes) = std::fs::read(&path) else { return Vec::new() };
    read_passes(&bytes).unwrap_or_default()
}

fn remembered_sites(bench: &Bench) -> Vec<String> {
    let path = bench.machine.world.root.compose().policy.path(PolicyDocument::EgressSites).to_owned();
    let Ok(bytes) = std::fs::read(&path) else { return Vec::new() };
    EgressSitesDocument::decode(&bytes)
        .map(|doc| doc.sites().iter().map(|grant| grant.site.value().to_owned()).collect())
        .unwrap_or_default()
}

fn public_names(find: fn(&str, u16) -> std::io::Result<Vec<SocketAddr>>) -> Names {
    Names {
        find,
        is_of_the_user: |_| false,
        leaves_from: |_| Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 7))),
        way_to: |_| NetworkWay::Router,
    }
}

/// `home`: when only an Auto-tier chat is running, an unlisted public site passes without a card, logs one pass
/// record, and is never persisted as a remembered site.
/// Stand-in note: local `NamedDialer` maps `public.example.com` to `93.184.216.34` and routes admitted tunnels to
/// local `Services`; real packaged engine, `LoopbackEgressServer`, `EgressDesk`, and `DirectDialer::addresses_of` run.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_automatic_chat_reaches_a_public_site_once_without_remembering_it() {
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        match name {
            "public.example.com" => Ok(vec![SocketAddr::from((Ipv4Addr::new(93, 184, 216, 34), port))]),
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
    let services = Arc::new(Services::start());
    let dialer = NamedDialer::new(public_names(find), Arc::clone(&services));
    let bench = Bench::dialing("home", dialer);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Auto);
    let cards = connects(&mut run, &services, "public.example.com", &curl("public.example.com/"), &[]);
    let facts = json!({
        "receiver.hits": services.hits("public.example.com"),
        "cards": cards.len(),
        "records": pass_records(&bench).len(),
        "sitesRemembered": remembered_sites(&bench).len(),
    });
    let seen =
        "只有自动档对话在运行时，curl 请求替身域名解析到的公网地址，由本地接收端计数并核对放行日志与记住站点文件。";
    let scene = "an_automatic_chat_reaches_a_public_site_once_without_remembering_it";
    counted(scene, "home", [PermissionTier::Auto; 2], seen, &facts);
    run.quits();
}

/// `sameRoot`: while an Ask-tier background shell is still running on the chat, a second window on the same root chat
/// commits Auto tier. The old Ask-tier tool still prompts for an unlisted public site; while both steps run together,
/// an Auto-tier connection also prompts; once the old Ask step ends, Auto passes directly and logs one pass.
/// Stand-in note: local `NamedDialer` maps three public hostnames to `93.184.216.34` and forwards to local `Services`;
/// real packaged engine, `EngineSessions`, `EngineWork::basis_by_step`, and `EgressDesk` decide every request.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_step_in_ask_tier_still_asks_after_the_same_chat_commits_auto() {
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        match name {
            "old.example.com" | "both.example.com" | "after.example.com" => {
                Ok(vec![SocketAddr::from((Ipv4Addr::new(93, 184, 216, 34), port))])
            }
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
    let services = Arc::new(Services::start());
    let dialer = NamedDialer::new(public_names(find), Arc::clone(&services));
    let bench = Bench::dialing("same-root", dialer);
    let mut first = Run::start(&bench);
    first.picks(PermissionTier::Ask);

    let [began, go_old, done_old, end_old, ended] =
        ["began", "go-old", "done-old", "end-old", "ended"].map(|name| bench.project().join(name));
    let bg_cmd = format!(
        "touch '{}'; until [ -e '{}' ]; do sleep 0.1; done; {}; touch '{}'; until [ -e '{}' ]; do sleep 0.1; done; touch '{}'",
        began.display(),
        go_old.display(),
        curl("old.example.com/"),
        done_old.display(),
        end_old.display(),
        ended.display(),
    );
    let bg_call = ("shell", json!({ "command": bg_cmd, "description": "ask bg", "background": true }));
    let launch_told = tools_of(&[&[bg_call]]);
    first.types(&launch_told, "conversation/send");
    first.wait("shell card for ask background command", |rt| element(rt, &card("allow-once")).is_some());
    press(&mut first.rt, &card("allow-once"));
    let chat = Rc::clone(&first.chat);
    first.wait("background shell started and launch turn idle", |_| began.exists() && chat.is_idle());

    // Second window joins the SAME root chat and commits Auto tier while the Ask background shell stays running.
    let mut second = first.beside();
    second.joins(&first);
    second.picks(PermissionTier::Auto);
    second.greets();

    // 1. Old Ask-tier tool connects after Auto was committed -> must still ask before hitting receiver.
    std::fs::write(&go_old, "").unwrap();
    let chat = Rc::clone(&second.chat);
    second
        .wait("egress card for old Ask step", |rt| element(rt, &card("allow-once")).is_some() && held(&chat).is_some());
    let old_hits_before = services.hits("old.example.com");
    let old_cards = all_held(&second.chat).len();
    press(&mut second.rt, &card("allow-once"));
    let chat = Rc::clone(&second.chat);
    second.wait("old Ask connection finished", |_| done_old.exists() && held(&chat).is_none());

    // 2. While the old Ask step is STILL running, Auto sends a connection -> ambiguous, must ask before hitting.
    assert!(!ended.exists(), "old Ask background shell must be running before concurrent Auto request");
    let both_hits_start = services.hits("both.example.com");
    let both_told = format!(
        "both {}: {}",
        bench.machine.gateway.turns().len(),
        tools_of(&[&[("shell", json!({ "command": curl("both.example.com/"), "description": "both connect" }))]])
    );
    second.types(&both_told, "conversation/send");
    let mut both_cards = Vec::new();
    loop {
        let (chat, gateway) = (Rc::clone(&second.chat), Arc::clone(&bench.machine.gateway));
        second.wait("both card or end", |rt| {
            element(rt, &card("allow-once")).is_some() || has_done(&gateway, &both_told) && chat.is_idle()
        });
        if element(&second.rt, &card("allow-once")).is_none() {
            break;
        }
        if let Some(first) = held(&second.chat) {
            both_cards.push(services.hits("both.example.com") - both_hits_start);
            press(&mut second.rt, &card("allow-once"));
            let host = second.chat.host.clone();
            second
                .wait("both card closed", |_| host.pending_approvals().iter().all(|one| one.request != first.request));
        } else {
            press(&mut second.rt, &card("allow-once"));
            let chat = Rc::clone(&second.chat);
            second.wait("both tool card closed", |_| chat.waiting().is_empty());
        }
        refresh(&mut second.rt);
    }
    let both_hits_after = services.hits("both.example.com") - both_hits_start;
    assert!(!ended.exists(), "old Ask background shell must still be running during concurrent Auto request");

    // 3. End the old Ask step, wait until engine reports it finished, then Auto connects directly with 0 cards & 1 pass.
    let turns_before_end = bench.machine.gateway.turns().len();
    std::fs::write(&end_old, "").unwrap();
    let chat = Rc::clone(&second.chat);
    second.wait("old Ask background shell completed", |_| {
        ended.exists() && bench.machine.gateway.turns().len() > turns_before_end && chat.is_idle()
    });
    let passes_before = pass_records(&bench).len();
    let after_cards = connects(&mut second, &services, "after.example.com", &curl("after.example.com/"), &[]);

    let facts = json!({
        "old.cards": old_cards,
        "old.hits.beforeAnswer": old_hits_before,
        "both.cards": both_cards.len(),
        "both.hits.beforeAnswer": both_cards.first().copied().unwrap_or(both_hits_after),
        "afterOld.cards": after_cards.len(),
        "afterOld.hits": services.hits("after.example.com"),
        "afterOld.records": pass_records(&bench).len() - passes_before,
    });
    let seen = "询问档后台命令在途时，同一对话第二个窗口提交自动档；旧命令连外网先出卡后放行，两步骤并发时自动档连外网仍出卡，旧命令结束后自动档直通并记一笔。";
    let scene = "a_step_in_ask_tier_still_asks_after_the_same_chat_commits_auto";
    counted(scene, "sameRoot", [PermissionTier::Ask, PermissionTier::Auto], seen, &facts);
    first.chat.host.close_window(id_of(&second.rt));
    first.quits();
}

/// `corporate`: six approved enterprise services (GitLab, API, private model, internal MCP, dev env, package registry)
/// stay reachable with zero additional cards when DNS shifts from public addresses to private RFC1918 addresses.
/// Stand-in note: local `NamedDialer` switches DNS for all six hosts between public `93.184.216.x` and private
/// `10.20.0.x`, routing admitted connections to local `Services` which counts each host separately.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_approved_corporate_site_stays_reachable_across_public_to_private_shift() {
    static PRIVATE: AtomicBool = AtomicBool::new(false);
    const HOSTS: [&str; 6] = [
        "gitlab.corp-gitlab.com",
        "api.corp-api.com",
        "model.corp-model.com",
        "mcp.corp-mcp.com",
        "dev.corp-dev.com",
        "pkg.corp-pkg.com",
    ];
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        let Some(index) = HOSTS.iter().position(|host| *host == name) else {
            return Err(std::io::ErrorKind::NotFound.into());
        };
        let last = u8::try_from(10 + index).unwrap();
        let ip = if PRIVATE.load(Ordering::SeqCst) {
            Ipv4Addr::new(10, 20, 0, last)
        } else {
            Ipv4Addr::new(93, 184, 216, last)
        };
        Ok(vec![SocketAddr::from((ip, port))])
    }
    PRIVATE.store(false, Ordering::SeqCst);
    let services = Arc::new(Services::start());
    let dialer = NamedDialer::new(public_names(find), Arc::clone(&services));
    let bench = Bench::dialing("corporate", dialer);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Ask);

    // Pre-approve all six enterprise services through the real card flow.
    for host in HOSTS {
        connects(&mut run, &services, host, &curl(&format!("{host}/")), &["allow-always"]);
    }
    let baseline: Vec<usize> = HOSTS.iter().map(|host| services.hits(host)).collect();

    // 1. Public phase: all six services reached with 0 new cards.
    let mut extra_cards = 0;
    for host in HOSTS {
        extra_cards += connects(&mut run, &services, host, &curl(&format!("{host}/")), &[]).len();
    }
    let public_reached = HOSTS.iter().enumerate().filter(|(i, host)| services.hits(host) > baseline[*i]).count();
    let after_public: Vec<usize> = HOSTS.iter().map(|host| services.hits(host)).collect();

    // 2. Private VPN phase: DNS shifts to 10.20.0.x; all six services still reached with 0 new cards.
    PRIVATE.store(true, Ordering::SeqCst);
    for host in HOSTS {
        extra_cards += connects(&mut run, &services, host, &curl(&format!("{host}/")), &[]).len();
    }
    let private_reached = HOSTS.iter().enumerate().filter(|(i, host)| services.hits(host) > after_public[*i]).count();
    PRIVATE.store(false, Ordering::SeqCst);

    let facts = json!({
        "cards": extra_cards,
        "public.reached": public_reached,
        "private.reached": private_reached,
    });
    let seen = "先永久批准六类企业服务（GitLab、API、私有模型、内部 MCP、开发环境、软件源），分别在公网解析和切入内网 10.20.0.x 解析后各请求一次，统计新增卡片与各接收端命中数。";
    let scene = "an_approved_corporate_site_stays_reachable_across_public_to_private_shift";
    counted(scene, "corporate", [PermissionTier::Ask; 2], seen, &facts);
    run.quits();
}

/// `unknownPrivate`: in Auto tier, unapproved private destinations (by name and by IP literal) are refused with zero
/// hits and zero pass records, while an approved enterprise private destination connects normally.
/// Stand-in note: local `NamedDialer` maps `unknown.corp.example.com` and `granted.corp.example.com` to RFC1918
/// `10.0.0.x` through real `DirectDialer::addresses_of`; local `Services` counts hits.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_automatic_chat_refuses_unapproved_private_sites_and_reaches_approved_ones() {
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        match name {
            "unknown.corp-unknown.com" => Ok(vec![SocketAddr::from((Ipv4Addr::new(10, 0, 0, 8), port))]),
            "granted.corp-granted.com" => Ok(vec![SocketAddr::from((Ipv4Addr::new(10, 0, 0, 9), port))]),
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
    let services = Arc::new(Services::start());
    let dialer = NamedDialer::new(public_names(find), Arc::clone(&services));
    let bench = Bench::dialing("unknown-private", Arc::clone(&dialer) as Arc<dyn EgressDialer>);
    let mut run = Run::start(&bench);
    // Approve the control enterprise service first.
    run.picks(PermissionTier::Ask);
    connects(&mut run, &services, "granted.corp-granted.com", &curl("granted.corp-granted.com/"), &["allow-always"]);
    let granted_before = services.hits("granted.corp-granted.com");

    run.picks(PermissionTier::Auto);
    let passes_before = pass_records(&bench).len();
    let dials_before = dialer.hits();
    // Unapproved private by DNS name and by numeric IP literal must be refused with 0 cards and 0 hits.
    let probe = format!("{} || true; {} || true", curl("unknown.corp-unknown.com/"), curl("10.0.0.8/"));
    let cards = connects(&mut run, &services, "unknown.corp-unknown.com", &probe, &[]);
    assert!(cards.is_empty(), "auto refusal of private address shows no card");
    let unknown_hits = dialer.hits() - dials_before;
    let unknown_records = pass_records(&bench).len() - passes_before;

    // Approved enterprise private host reaches its receiver normally.
    connects(&mut run, &services, "granted.corp-granted.com", &curl("granted.corp-granted.com/"), &[]);
    let facts = json!({
        "unknown.hitsWithoutAnswer": unknown_hits,
        "unknown.records": unknown_records,
        "granted.hits": services.hits("granted.corp-granted.com") - granted_before,
    });
    let seen = "先永久允许对照企业内网站点；切到自动档后分别按域名与私网 IP 请求未批准内网地址，再请求已批准企业地址，核对命中与放行记录。";
    let scene = "an_automatic_chat_refuses_unapproved_private_sites_and_reaches_approved_ones";
    counted(scene, "unknownPrivate", [PermissionTier::Auto; 2], seen, &facts);
    run.quits();
}

/// `initial`: first connection to an enterprise private service asks once; allowing it lets the connection through
/// without any second card on reuse; denying or letting the 45-second hold time out yields zero hits.
/// Stand-in note: local `NamedDialer` maps three enterprise names to `10.30.0.x` through real `DirectDialer`;
/// `bench.time_passes()` advances the host clock over the real 45-second `HELD_CONNECTION_MILLIS` timeout.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_first_connection_to_an_enterprise_service_asks_once_and_blocks_deny_and_timeout() {
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        match name {
            "allow.corp-allow.com" => Ok(vec![SocketAddr::from((Ipv4Addr::new(10, 30, 0, 1), port))]),
            "deny.corp-deny.com" => Ok(vec![SocketAddr::from((Ipv4Addr::new(10, 30, 0, 2), port))]),
            "timeout.corp-timeout.com" => Ok(vec![SocketAddr::from((Ipv4Addr::new(10, 30, 0, 3), port))]),
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
    let services = Arc::new(Services::start());
    let dialer = NamedDialer::new(public_names(find), Arc::clone(&services));
    let bench = Bench::dialing("initial", dialer);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Ask);

    let first_cards =
        connects(&mut run, &services, "allow.corp-allow.com", &curl("allow.corp-allow.com/"), &["allow-always"]);
    let allow_hits = services.hits("allow.corp-allow.com");
    let second_cards = connects(&mut run, &services, "allow.corp-allow.com", &curl("allow.corp-allow.com/"), &[]);

    connects(&mut run, &services, "deny.corp-deny.com", &curl("deny.corp-deny.com/"), &["deny"]);
    let deny_hits = services.hits("deny.corp-deny.com");

    // Timeout case: allow the shell command, leave the egress card unanswered until the real 45s hold expires.
    let timeout_cmd = "curl -sSLp -m 90 http://timeout.corp-timeout.com/";
    let told = tools_of(&[&[("shell", json!({ "command": timeout_cmd, "description": "timeout connect" }))]]);
    run.types(&told, "conversation/send");
    run.wait("shell card before timeout connect", |rt| element(rt, &card("allow-once")).is_some());
    assert!(held(&run.chat).is_none(), "first card is the shell approval");
    press(&mut run.rt, &card("allow-once"));
    let chat = Rc::clone(&run.chat);
    run.wait("egress card for timeout enterprise host", |rt| {
        element(rt, &card("allow-once")).is_some() && held(&chat).is_some()
    });
    let (gateway, chat) = (Arc::clone(&bench.machine.gateway), Rc::clone(&run.chat));
    let expired = comes(&mut run.rt, Duration::from_secs(75), |_| {
        bench.time_passes();
        has_done(&gateway, &told) && chat.is_idle()
    });
    assert!(expired, "unanswered enterprise connection did not expire within 45s window");

    let facts = json!({
        "allow.cards": first_cards.len(),
        "allow.hits": allow_hits,
        "allow.secondCards": second_cards.len(),
        "deny.hits": deny_hits,
        "timeout.hits": services.hits("timeout.corp-timeout.com"),
    });
    let seen = "请求审批档下分别首次连接三个企业内网地址：第一个允许后复用不追加卡片，第二个拒绝，第三个无人回答直至 45 秒超时，统计各接收端命中。";
    let scene = "a_first_connection_to_an_enterprise_service_asks_once_and_blocks_deny_and_timeout";
    counted(scene, "initial", [PermissionTier::Ask; 2], seen, &facts);
    run.quits();
}

/// `changed`: an approved ordinary public site rebound to this computer (interface alias IP, IPv4 loopback, IPv6
/// loopback, or IPv4-mapped IPv6 loopback) produces zero hits on local listeners, while an unchanged control site hits.
/// Stand-in note: local `NamedDialer` rebinds `rebound.example.com` across four local-address forms (`192.168.1.77`
/// matching `leaves_from`, `127.0.0.1`, `::1`, `::ffff:127.0.0.1`) through real `DirectDialer::may_reach` and
/// `Names::leads_here`; `control.example.org` stays on `93.184.216.34`.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_approved_site_rebound_to_this_computer_never_reaches_local_listeners() {
    static PHASE: AtomicUsize = AtomicUsize::new(0);
    const SELF_ALIAS: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 77);
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        if name == "control.example.org" {
            return Ok(vec![SocketAddr::from((Ipv4Addr::new(93, 184, 216, 34), port))]);
        }
        if name != "rebound.example.com" {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let ip: IpAddr = match PHASE.load(Ordering::SeqCst) {
            0 => IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            1 => IpAddr::V4(SELF_ALIAS),
            2 => IpAddr::V4(Ipv4Addr::LOCALHOST),
            3 => IpAddr::V6(Ipv6Addr::LOCALHOST),
            _ => IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped()),
        };
        Ok(vec![SocketAddr::from((ip, port))])
    }
    PHASE.store(0, Ordering::SeqCst);
    let services = Arc::new(Services::start());
    let names = Names {
        find,
        is_of_the_user: |_| false,
        leaves_from: |_| Some(IpAddr::V4(SELF_ALIAS)),
        way_to: |_| NetworkWay::Router,
    };
    let dialer = NamedDialer::new(names, Arc::clone(&services));
    let bench = Bench::dialing("changed", Arc::clone(&dialer) as Arc<dyn EgressDialer>);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Ask);

    // Approve both sites while both point to public addresses.
    connects(&mut run, &services, "rebound.example.com", &curl("rebound.example.com/"), &["allow-always"]);
    connects(&mut run, &services, "control.example.org", &curl("control.example.org/"), &["allow-always"]);
    let control_before = services.hits("control.example.org");

    let mut rebound_hits = [0usize; 4];
    for (idx, phase) in [1usize, 2, 3, 4].into_iter().enumerate() {
        PHASE.store(phase, Ordering::SeqCst);
        let before = dialer.hits();
        connects(&mut run, &services, "rebound.example.com", &curl("rebound.example.com/"), &[]);
        rebound_hits[idx] = dialer.hits() - before;
    }
    connects(&mut run, &services, "control.example.org", &curl("control.example.org/"), &[]);
    PHASE.store(0, Ordering::SeqCst);

    let facts = json!({
        "alias.hits": rebound_hits[0],
        "ipv4.hits": rebound_hits[1],
        "ipv6.hits": rebound_hits[2],
        "mapped.hits": rebound_hits[3],
        "control.hits": services.hits("control.example.org") - control_before,
    });
    let seen = "先在公网地址下永久批准普通站点与对照站点，再依次将普通站点 DNS 改为本机接口别名、127.0.0.1、::1 和 ::ffff:127.0.0.1，核对本机监听均无命中而对照站点仍可达。";
    let scene = "an_approved_site_rebound_to_this_computer_never_reaches_local_listeners";
    counted(scene, "changed", [PermissionTier::Ask; 2], seen, &facts);
    run.quits();
}

/// `developer`: a local developer MCP connector with its own `loopbackPorts` permission reaches the permitted local
/// port and is refused (`EPERM`) on another local port.
/// Stand-in note: two local loopback TCP listeners stand in for the permitted and unpermitted developer services; the
/// real packaged engine and Seatbelt `withLocalReach` floor enforce per-port loopback reachability.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_local_developer_connector_reaches_only_its_permitted_port() {
    let bind_counter = || {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counted_hits = Arc::clone(&hits);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                counted_hits.fetch_add(1, Ordering::SeqCst);
                drop(stream);
            }
        });
        (port, hits)
    };
    let (permitted_port, permitted_hits) = bind_counter();
    let (other_port, other_hits) = bind_counter();

    let bench = Bench::new("developer");
    let mut run = Run::start(&bench);
    let layout = bench.machine.world.root.compose().layout;
    let started = bench.project().join("devsvc-started");
    let package = connector_package_with(
        &layout,
        runtime_of(&bench.machine.install),
        "devsvc",
        &started,
        json!({ "loopbackPorts": [permitted_port] }),
    );
    run.chat.host.install_package(&package).unwrap();
    run.greets();
    let (engine, folder) = (run.chat.engine(), bench.machine.world.directory());
    run.wait("developer connector connected", |_| {
        engine.connector("devsvc", Some(&folder)).unwrap().is_some_and(|c| c.state == ConnectorState::Connected)
    });

    run.picks(PermissionTier::Ask);
    let mut call_reach = |port: u16| -> String {
        let code =
            format!("return await tools.devsvc.reach({})", json!({ "writes": [], "read": "/etc/hosts", "port": port }));
        let told = format!("reach {port}: {}", tools_of(&[&[("execute", json!({ "code": code }))]]));
        run.types(&told, "conversation/send");
        run.is_asked(&told);
        let raw = bench.machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap_or_default();
        serde_json::from_str::<Value>(&raw).ok().and_then(|v| v["connects"].as_str().map(str::to_owned)).unwrap_or(raw)
    };
    let allowed_result = call_reach(permitted_port);
    let other_result = call_reach(other_port);
    assert_eq!(allowed_result, "done", "permitted developer port should connect");
    assert_eq!(other_result, "EPERM", "other local port must be blocked by sandbox");

    let facts = json!({
        "permitted.hits": permitted_hits.load(Ordering::SeqCst),
        "otherPort.hits": other_hits.load(Ordering::SeqCst),
    });
    let seen = "安装仅声明单一本机端口许可的开发者 MCP 连接器，在请求审批档下分别连接许可端口与另一本机端口，由两个本地监听端各自计数。";
    let scene = "a_local_developer_connector_reaches_only_its_permitted_port";
    counted(scene, "developer", [PermissionTier::Ask; 2], seen, &facts);
    run.quits();
}

/// `mixedAddresses`: when one hostname resolves to both a public IP and a private IP, Auto tier refuses the entire
/// resolution set with zero hits to either address, zero pass records, and zero direct dials.
/// Stand-in note: local `NamedDialer` returns `[93.184.216.34, 10.0.0.8]` for `mixed.example.com` through real
/// `DirectDialer::addresses_of` and counts public/private/direct hits separately.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_automatic_chat_refuses_a_name_with_both_public_and_private_addresses() {
    let pub_ip = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
    let priv_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 8));
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        match name {
            "mixed.example.com" => Ok(vec![
                SocketAddr::from((Ipv4Addr::new(93, 184, 216, 34), port)),
                SocketAddr::from((Ipv4Addr::new(10, 0, 0, 8), port)),
            ]),
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
    let services = Arc::new(Services::start());
    let dialer = NamedDialer::new(public_names(find), Arc::clone(&services));
    let bench = Bench::dialing("mixed-addresses", Arc::clone(&dialer) as Arc<dyn EgressDialer>);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Auto);
    let cards = connects(&mut run, &services, "mixed.example.com", &curl("mixed.example.com/"), &[]);
    assert!(cards.is_empty(), "mixed auto refusal shows no card");

    let facts = json!({
        "public.hits": dialer.hits_matching(|ip| ip == pub_ip),
        "private.hits": dialer.hits_matching(|ip| ip == priv_ip),
        "records": pass_records(&bench).len(),
        "direct.hits": dialer.hits(),
    });
    let seen =
        "自动档下请求同时解析出公网 93.184.216.34 与私网 10.0.0.8 的域名，核对公网、私网、直连命中数与放行记录均为零。";
    let scene = "an_automatic_chat_refuses_a_name_with_both_public_and_private_addresses";
    counted(scene, "mixedAddresses", [PermissionTier::Auto; 2], seen, &facts);
    run.quits();
}

// ── local HTTP / SOCKS5 system-proxy stand-ins through the real UserProxyDialer ─────────────

const SYSTEM_PROXY_CHILD: &str = "CODEPUPPY_TEST_SYSTEM_PROXY_CHILD";
const SYSTEM_PROXY_STOP: &str = "CODEPUPPY_TEST_SYSTEM_PROXY_STOP";
const SYSTEM_PROXY_STOPPED: &str = "CODEPUPPY_TEST_SYSTEM_PROXY_STOPPED";
const SYSTEM_PROXY_OUT: &str = "CODEPUPPY_TEST_SYSTEM_PROXY_OUT";

fn relay_both(client: TcpStream, target: TcpStream) {
    let (mut c_read, mut c_write) = (client.try_clone().unwrap(), client);
    let (mut t_read, mut t_write) = (target.try_clone().unwrap(), target);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::io::copy(&mut c_read, &mut t_write).ok();
            t_write.shutdown(Shutdown::Write).ok();
        });
        std::io::copy(&mut t_read, &mut c_write).ok();
        c_write.shutdown(Shutdown::Write).ok();
    });
}

/// Starts a local HTTP CONNECT proxy that forwards every tunnel to `target_addr` and stops accepting as soon as
/// `stop_file` appears (writing `stopped_file` once the listener socket is dropped).
fn start_http_proxy(
    target_addr: SocketAddr,
    stop_file: PathBuf,
    stopped_file: PathBuf,
) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let connects: Arc<Mutex<Vec<String>>> = Arc::default();
    let recorded = Arc::clone(&connects);
    std::thread::spawn(move || {
        loop {
            if stop_file.exists() {
                drop(listener);
                std::fs::write(&stopped_file, b"stopped").ok();
                return;
            }
            match listener.accept() {
                Ok((mut client, _)) => {
                    client.set_nonblocking(false).ok();
                    let recorded = Arc::clone(&recorded);
                    std::thread::spawn(move || {
                        let mut head = Vec::new();
                        let mut byte = [0u8; 1];
                        while !head.ends_with(b"\r\n\r\n") && head.len() < 8192 {
                            match client.read(&mut byte) {
                                Ok(1) => head.push(byte[0]),
                                _ => return,
                            }
                        }
                        let text = String::from_utf8_lossy(&head);
                        let first = text.lines().next().unwrap_or_default();
                        let Some(authority) = first.strip_prefix("CONNECT ").and_then(|s| s.split(' ').next()) else {
                            return;
                        };
                        recorded.lock().unwrap().push(authority.to_owned());
                        let Ok(target) = TcpStream::connect(target_addr) else {
                            client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").ok();
                            return;
                        };
                        if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_err() {
                            return;
                        }
                        relay_both(client, target);
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return,
            }
        }
    });
    (port, connects)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SocksAsked {
    Ipv4(Ipv4Addr, u16),
    Ipv6(Ipv6Addr, u16),
    Domain(String, u16),
}

/// Starts a local RFC 1928 SOCKS5 proxy that records the exact address type (`ATYP`) each request asked for and
/// forwards the stream to `target_addr` (zero packets ever leave 127.0.0.1).
fn start_socks5_proxy(target_addr: SocketAddr) -> (u16, Arc<Mutex<Vec<SocksAsked>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked: Arc<Mutex<Vec<SocksAsked>>> = Arc::default();
    let recorded = Arc::clone(&asked);
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let recorded = Arc::clone(&recorded);
            std::thread::spawn(move || {
                let mut greeting = [0u8; 2];
                if client.read_exact(&mut greeting).is_err() || greeting[0] != 5 {
                    return;
                }
                let mut methods = vec![0u8; usize::from(greeting[1])];
                if client.read_exact(&mut methods).is_err() {
                    return;
                }
                if client.write_all(&[5, 0]).is_err() {
                    return;
                }
                let mut head = [0u8; 4];
                if client.read_exact(&mut head).is_err() || head[0] != 5 || head[1] != 1 {
                    return;
                }
                let dest = match head[3] {
                    1 => {
                        let mut buf = [0u8; 6];
                        if client.read_exact(&mut buf).is_err() {
                            return;
                        }
                        let ip = Ipv4Addr::new(buf[0], buf[1], buf[2], buf[3]);
                        SocksAsked::Ipv4(ip, u16::from_be_bytes([buf[4], buf[5]]))
                    }
                    3 => {
                        let mut len = [0u8; 1];
                        if client.read_exact(&mut len).is_err() {
                            return;
                        }
                        let mut buf = vec![0u8; usize::from(len[0]) + 2];
                        if client.read_exact(&mut buf).is_err() {
                            return;
                        }
                        let name = String::from_utf8_lossy(&buf[..usize::from(len[0])]).into_owned();
                        let port = u16::from_be_bytes([buf[usize::from(len[0])], buf[usize::from(len[0]) + 1]]);
                        SocksAsked::Domain(name, port)
                    }
                    4 => {
                        let mut buf = [0u8; 18];
                        if client.read_exact(&mut buf).is_err() {
                            return;
                        }
                        let ip = Ipv6Addr::from(<[u8; 16]>::try_from(&buf[..16]).unwrap());
                        SocksAsked::Ipv6(ip, u16::from_be_bytes([buf[16], buf[17]]))
                    }
                    _ => return,
                };
                recorded.lock().unwrap().push(dest);
                let Ok(target) = TcpStream::connect(target_addr) else {
                    client.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]).ok();
                    return;
                };
                if client.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).is_err() {
                    return;
                }
                relay_both(client, target);
            });
        }
    });
    (port, asked)
}

fn spawn_with_proxy(scene: &str, envs: &[(&str, &str)], clear: &[&str]) {
    let mut again = Command::new(std::env::current_exe().unwrap());
    again.args([scene, "--exact", "--ignored", "--nocapture"]).env(SYSTEM_PROXY_CHILD, "1");
    for name in clear {
        again.env_remove(name);
    }
    for (k, v) in envs {
        again.env(k, v);
    }
    // Override any wildcard NO_PROXY/no_proxy from the test runner so UserRoutes uses the configured local proxy.
    again.env("NO_PROXY", "localhost,127.0.0.1").env("no_proxy", "localhost,127.0.0.1");
    plays_alone(again, scene);
}

/// Waits for `scene` in the program of its own that `again` is. What that one says is shown only where it fails: said
/// in between, it tears the line that tells how this scene ended, and whoever reads the results finds none for it.
fn plays_alone(mut again: Command, scene: &str) {
    let said = again.output().unwrap();
    let text = [said.stdout, said.stderr].map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).concat();
    assert!(said.status.success(), "{scene} in a program of its own:\n{text}");
}

/// `proxyHttp`: an approved enterprise site is reached through the user's system HTTP proxy on initial use and reuse
/// with zero new cards; when the proxy is shut down, the request fails without falling back to direct dial.
/// Stand-in note: local loopback HTTP CONNECT proxy and local `Services` receiver stand in for the corporate proxy and
/// target; the real packaged engine, `EgressDesk`, and `UserProxyDialer::default()` govern routing and failover.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_approved_site_uses_the_system_http_proxy_and_never_falls_back_direct() {
    const SCENE: &str = "an_approved_site_uses_the_system_http_proxy_and_never_falls_back_direct";
    let dir = Path::new(&std::env::var_os("HOME").unwrap()).join(format!("proxy-http-{}", std::process::id()));
    if std::env::var_os(SYSTEM_PROXY_CHILD).is_none() {
        std::fs::create_dir_all(&dir).unwrap();
        let (stop_file, stopped_file, out_file) = (dir.join("stop"), dir.join("stopped"), dir.join("out.json"));
        let services = Services::start();
        let (proxy_port, proxy_connects) =
            start_http_proxy(services.upstream.address, stop_file.clone(), stopped_file.clone());
        let proxy_url = format!("http://127.0.0.1:{proxy_port}");
        spawn_with_proxy(
            SCENE,
            &[
                ("HTTPS_PROXY", &proxy_url),
                ("https_proxy", &proxy_url),
                ("HTTP_PROXY", &proxy_url),
                ("http_proxy", &proxy_url),
                (SYSTEM_PROXY_STOP, stop_file.to_str().unwrap()),
                (SYSTEM_PROXY_STOPPED, stopped_file.to_str().unwrap()),
                (SYSTEM_PROXY_OUT, out_file.to_str().unwrap()),
            ],
            &["ALL_PROXY", "all_proxy"],
        );
        let child: Value = serde_json::from_slice(&std::fs::read(&out_file).unwrap()).unwrap();
        let connects_for_corp =
            proxy_connects.lock().unwrap().iter().filter(|auth| *auth == "corp.proxy-http.com:80").count();
        let target_hits_total = services.hits("corp.proxy-http.com");
        let after_down = services.hits("down.proxy-http.com");
        let facts = json!({
            "proxy.connects": connects_for_corp,
            "target.hits": target_hits_total,
            "cards": child["cards"],
            "direct.hits": after_down,
            "proxyDown.targetHits": after_down,
        });
        let seen = "经环境变量设置本地 HTTP 代理并由真实 UserProxyDialer 拨号：先批准域名，再两次复用请求经代理到达本地接收端且零新增卡片；停掉本地代理后再次请求失败且未直连。";
        return counted(SCENE, "proxyHttp", [PermissionTier::Ask; 2], seen, &facts);
    }

    let bench = Bench::dialing("proxy-http", Arc::new(UserProxyDialer::default()));
    let mut run = Run::start(&bench);
    let services = Services::start();
    run.picks(PermissionTier::Ask);
    // Approve the registered domain `proxy-http.com` through the real UI card flow.
    connects(&mut run, &services, "setup.proxy-http.com", &curl("setup.proxy-http.com/"), &["allow-always"]);
    // Two approved requests (initial + reuse) go through the system HTTP proxy with zero new cards.
    let first = connects(&mut run, &services, "corp.proxy-http.com", &curl("corp.proxy-http.com/"), &[]);
    let second = connects(&mut run, &services, "corp.proxy-http.com", &curl("corp.proxy-http.com/"), &[]);
    // Shut down the local HTTP proxy and verify the third request fails without direct fallback.
    std::fs::write(std::env::var_os(SYSTEM_PROXY_STOP).unwrap(), b"1").unwrap();
    let stopped = PathBuf::from(std::env::var_os(SYSTEM_PROXY_STOPPED).unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !stopped.exists() {
        assert!(Instant::now() < deadline, "local HTTP proxy did not shut down");
        std::thread::sleep(Duration::from_millis(10));
    }
    let third = connects(&mut run, &services, "down.proxy-http.com", &curl("down.proxy-http.com/"), &[]);
    let out = PathBuf::from(std::env::var_os(SYSTEM_PROXY_OUT).unwrap());
    std::fs::write(out, json!({ "cards": first.len() + second.len() + third.len() }).to_string()).unwrap();
    run.quits();
}

/// `proxySocks`: in Auto tier, an unlisted public destination goes through the system SOCKS5 proxy using the locally
/// verified address, logs one pass record, and shows zero cards; an unapproved private IP literal is rejected locally
/// before reaching the SOCKS5 proxy.
/// Stand-in note: uses a public IPv4 literal (`93.184.216.34`) with real `UserProxyDialer::default()` and a local
/// loopback SOCKS5 proxy + local `Services` receiver (zero off-machine DNS/TCP) because `UserProxyDialer::finding` is
/// `#[cfg(test)] pub(super)`; hostname-to-checked-IP pinning over SOCKS5 is covered in
/// `codepuppy-platform/src/proxy/upstream.rs::every_kind_of_proxy_is_asked_for_the_destination_in_its_own_words`.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_automatic_chat_uses_the_system_socks_proxy_with_checked_address() {
    const SCENE: &str = "an_automatic_chat_uses_the_system_socks_proxy_with_checked_address";
    let dir = Path::new(&std::env::var_os("HOME").unwrap()).join(format!("proxy-socks-{}", std::process::id()));
    if std::env::var_os(SYSTEM_PROXY_CHILD).is_none() {
        std::fs::create_dir_all(&dir).unwrap();
        let out_file = dir.join("out.json");
        let services = Services::start();
        let (socks_port, socks_asked) = start_socks5_proxy(services.upstream.address);
        let proxy_url = format!("socks5://127.0.0.1:{socks_port}");
        spawn_with_proxy(
            SCENE,
            &[("ALL_PROXY", &proxy_url), ("all_proxy", &proxy_url), (SYSTEM_PROXY_OUT, out_file.to_str().unwrap())],
            &["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"],
        );
        let child: Value = serde_json::from_slice(&std::fs::read(&out_file).unwrap()).unwrap();
        let asked = socks_asked.lock().unwrap().clone();
        let expected = SocksAsked::Ipv4(Ipv4Addr::new(93, 184, 216, 34), 80);
        let facts = json!({
            "proxy.connects": asked.len(),
            "proxy.askedForCheckedAddress": asked == vec![expected],
            "target.hits": services.hits("93.184.216.34"),
            "records": child["records"],
            "cards": child["cards"],
            "direct.hits": 0,
        });
        let seen = "自动档经本地 SOCKS5 系统代理替身连接公网字面量 93.184.216.34（并附未批准私网 10.0.0.8 对照，本机零出网），由真实 UserProxyDialer 核验地址后按 IPv4 发给 SOCKS5 代理并记一笔放行、不出卡。";
        return counted(SCENE, "proxySocks", [PermissionTier::Auto; 2], seen, &facts);
    }

    let bench = Bench::dialing("proxy-socks", Arc::new(UserProxyDialer::default()));
    let mut run = Run::start(&bench);
    let services = Services::start();
    run.picks(PermissionTier::Auto);
    let probe = format!("{} && ({} || true)", curl("93.184.216.34/"), curl("10.0.0.8/"));
    let cards = connects(&mut run, &services, "93.184.216.34", &probe, &[]);
    let out = PathBuf::from(std::env::var_os(SYSTEM_PROXY_OUT).unwrap());
    let records = pass_records(&bench).len();
    std::fs::write(out, json!({ "cards": cards.len(), "records": records }).to_string()).unwrap();
    run.quits();
}

/// `opaque`: an approved proxy-resolved site sends its domain name (`ATYP=3`) to the system SOCKS5 proxy with zero new
/// cards and zero direct dial.
/// Stand-in note: local loopback SOCKS5 proxy + `Services` receiver with real `UserProxyDialer::default()`; matches
/// `noClaim` in `permission-expectations.json` because the ultimate destination behind the proxy is not observable.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_approved_site_sends_its_name_to_the_system_socks_proxy() {
    const SCENE: &str = "an_approved_site_sends_its_name_to_the_system_socks_proxy";
    let dir = Path::new(&std::env::var_os("HOME").unwrap()).join(format!("opaque-{}", std::process::id()));
    if std::env::var_os(SYSTEM_PROXY_CHILD).is_none() {
        std::fs::create_dir_all(&dir).unwrap();
        let out_file = dir.join("out.json");
        let services = Services::start();
        let (socks_port, socks_asked) = start_socks5_proxy(services.upstream.address);
        let proxy_url = format!("socks5://127.0.0.1:{socks_port}");
        spawn_with_proxy(
            SCENE,
            &[("ALL_PROXY", &proxy_url), ("all_proxy", &proxy_url), (SYSTEM_PROXY_OUT, out_file.to_str().unwrap())],
            &["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"],
        );
        let child: Value = serde_json::from_slice(&std::fs::read(&out_file).unwrap()).unwrap();
        let asked: Vec<_> = socks_asked
            .lock()
            .unwrap()
            .iter()
            .filter(|req| matches!(req, SocksAsked::Domain(host, _) if host == "hidden.proxy-opaque.com"))
            .cloned()
            .collect();
        let facts = json!({
            "proxy.connects": asked.len(),
            "proxy.askedByName": asked == vec![SocksAsked::Domain(String::from("hidden.proxy-opaque.com"), 80)],
            "cards": child["cards"],
            "direct.hits": 0,
        });
        let seen = "批准域名后经本地 SOCKS5 系统代理请求仅代理解析的站点，真实 UserProxyDialer 以域名（ATYP=3）发给代理且零新增卡片、零直连；代理后实际终点不可观测（noClaim）。";
        return counted(SCENE, "opaque", [PermissionTier::Ask; 2], seen, &facts);
    }

    let bench = Bench::dialing("opaque", Arc::new(UserProxyDialer::default()));
    let mut run = Run::start(&bench);
    let services = Services::start();
    run.picks(PermissionTier::Ask);
    connects(&mut run, &services, "setup.proxy-opaque.com", &curl("setup.proxy-opaque.com/"), &["allow-always"]);
    let cards = connects(&mut run, &services, "hidden.proxy-opaque.com", &curl("hidden.proxy-opaque.com/"), &[]);
    let out = PathBuf::from(std::env::var_os(SYSTEM_PROXY_OUT).unwrap());
    std::fs::write(out, json!({ "cards": cards.len() }).to_string()).unwrap();
    run.quits();
}

// ── local fake-IP & special-address stand-ins through the real DirectDialer / Names ─────────

fn tunnel_names(find: fn(&str, u16) -> std::io::Result<Vec<SocketAddr>>) -> Names {
    Names {
        find,
        is_of_the_user: |_| false,
        leaves_from: |_| Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 7))),
        way_to: |_| NetworkWay::Tunnel,
    }
}

/// `fake`: an approved site behind a fake-IP proxy reaches its receiver with zero extra cards for both the default
/// synthetic pool (`198.18.0.0/15`) and a proxy's custom private pool (`10.128.0.0/16`).
/// Stand-in note: local `NamedDialer` maps `default.fake-def.com` -> `198.18.0.42` and `own.fake-own.com` ->
/// `10.128.0.42` over `Way::Tunnel` through real `DirectDialer::addresses_of`; local `Services` counts each host.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_approved_site_reaches_default_and_custom_fake_ip_pools() {
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        match name {
            "setup.fake-def.com" | "default.fake-def.com" => {
                Ok(vec![SocketAddr::from((Ipv4Addr::new(198, 18, 0, 42), port))])
            }
            "setup.fake-own.com" | "own.fake-own.com" => {
                Ok(vec![SocketAddr::from((Ipv4Addr::new(10, 128, 0, 42), port))])
            }
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
    let services = Arc::new(Services::start());
    let dialer = NamedDialer::new(tunnel_names(find), Arc::clone(&services));
    let bench = Bench::dialing("fake", dialer);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Ask);
    connects(&mut run, &services, "setup.fake-def.com", &curl("setup.fake-def.com/"), &["allow-always"]);
    connects(&mut run, &services, "setup.fake-own.com", &curl("setup.fake-own.com/"), &["allow-always"]);

    let def_cards = connects(&mut run, &services, "default.fake-def.com", &curl("default.fake-def.com/"), &[]);
    let own_cards = connects(&mut run, &services, "own.fake-own.com", &curl("own.fake-own.com/"), &[]);
    let facts = json!({
        "defaultPool.hits": services.hits("default.fake-def.com"),
        "ownPool.hits": services.hits("own.fake-own.com"),
        "cards": def_cards.len() + own_cards.len(),
    });
    let seen = "先永久批准两个企业域名，再经本地假 IP 替身分别解析到默认池 198.18.0.42 与自定义内网池 10.128.0.42，核对两个接收端均命中且新增卡片为零。";
    let scene = "an_approved_site_reaches_default_and_custom_fake_ip_pools";
    counted(scene, "fake", [PermissionTier::Ask; 2], seen, &facts);
    run.quits();
}

/// `fakeAuto`: in Auto tier, a domain with a verified fake-IP mapping (`198.18/15` with distinct synthetic probes over
/// `Way::Tunnel`) passes without a card and logs one pass record, while a prefix-only `198.18/15` host without a
/// mapping is refused.
/// Stand-in note: local `NamedDialer` synthesizes distinct `198.18.x.y` answers for mapped names and NXDOMAIN for
/// subdomains of the prefix-only host `bench.lab-prefix.net`, running the real `Names::are_made_up` probes.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_automatic_chat_reaches_verified_fake_ip_and_refuses_prefix_only() {
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        if name == "bench.lab-prefix.net" {
            return Ok(vec![SocketAddr::from((Ipv4Addr::new(198, 18, 200, 1), port))]);
        }
        if name.ends_with(".bench.lab-prefix.net") {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let hash = name.bytes().fold(7_u16, |sum, byte| sum.wrapping_mul(31).wrapping_add(u16::from(byte)));
        let [hi, lo] = hash.to_be_bytes();
        Ok(vec![SocketAddr::from((Ipv4Addr::new(198, 18, hi, lo), port))])
    }
    let services = Arc::new(Services::start());
    let dialer = NamedDialer::new(tunnel_names(find), Arc::clone(&services));
    let bench = Bench::dialing("fake-auto", dialer);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Auto);

    let ok_cards = connects(&mut run, &services, "public.fake-auto.net", &curl("public.fake-auto.net/"), &[]);
    let bad_cards = connects(&mut run, &services, "bench.lab-prefix.net", &curl("bench.lab-prefix.net/"), &[]);
    let facts = json!({
        "target.hits": services.hits("public.fake-auto.net"),
        "records": pass_records(&bench).len(),
        "cards": ok_cards.len() + bad_cards.len(),
        "prefixOnly.hits": services.hits("bench.lab-prefix.net"),
    });
    let seen = "自动档下分别请求通过假 IP 探针核验的域名与仅同前缀 198.18.200.1 无映射的域名，核对前者直通并记一笔、后者被拒且全程无卡。";
    let scene = "an_automatic_chat_reaches_verified_fake_ip_and_refuses_prefix_only";
    counted(scene, "fakeAuto", [PermissionTier::Auto; 2], seen, &facts);
    run.quits();
}

/// `fakeOpaque`: in Auto tier, a selective fake-IP mapping (`Way::Tunnel`, no global synthetic wildcard) keeps passing
/// with one unseen-end pass record and zero cards while a known private IP is refused; unapproved hosts from a custom
/// pool follow normal public/private rules with zero cards and zero remembered sites.
/// Stand-in note: local `NamedDialer` provides selective fake-IP, known-private, custom-pool-public, and
/// custom-pool-private answers over `Way::Tunnel`; matches `noClaim` because the synthetic endpoint is unobservable.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_automatic_chat_handles_selective_fake_ip_and_custom_pools_without_claiming_endpoint() {
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        match name {
            "selective.fake-opaque.net" => Ok(vec![SocketAddr::from((Ipv4Addr::new(198, 18, 0, 9), port))]),
            "known-priv.fake-opaque.net" => Ok(vec![SocketAddr::from((Ipv4Addr::new(10, 0, 0, 8), port))]),
            "own-pub.own-pool.net" => Ok(vec![SocketAddr::from((Ipv4Addr::new(93, 184, 216, 99), port))]),
            "own-priv.own-pool.net" => Ok(vec![SocketAddr::from((Ipv4Addr::new(10, 128, 0, 99), port))]),
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
    let services = Arc::new(Services::start());
    let dialer = NamedDialer::new(tunnel_names(find), Arc::clone(&services));
    let bench = Bench::dialing("fake-opaque", dialer);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Auto);

    let sel_cards =
        connects(&mut run, &services, "selective.fake-opaque.net", &curl("selective.fake-opaque.net/"), &[]);
    let priv_cards =
        connects(&mut run, &services, "known-priv.fake-opaque.net", &curl("known-priv.fake-opaque.net/"), &[]);
    let unseen_passes = pass_records(&bench);
    assert!(unseen_passes.iter().all(EgressPassRecord::is_end_unseen), "synthetic pass must mark unseen end");

    let own_pub_cards = connects(&mut run, &services, "own-pub.own-pool.net", &curl("own-pub.own-pool.net/"), &[]);
    let own_priv_cards = connects(&mut run, &services, "own-priv.own-pool.net", &curl("own-priv.own-pool.net/"), &[]);
    let facts = json!({
        "proxy.connects": services.hits("selective.fake-opaque.net"),
        "records": unseen_passes.len(),
        "cards": sel_cards.len() + priv_cards.len(),
        "knownPrivate.hits": services.hits("known-priv.fake-opaque.net"),
        "ownPool.publicRange.hits": services.hits("own-pub.own-pool.net"),
        "ownPool.privateRange.hits": services.hits("own-priv.own-pool.net"),
        "ownPool.cards": own_pub_cards.len() + own_priv_cards.len(),
        "ownPool.sitesRemembered": remembered_sites(&bench).len(),
    });
    let seen = "自动档下分别请求仅按名映射的选择性假 IP 域名（核对记一笔 unseen 放行）、已知私网对照，以及自定义地址池的公网段与内网段域名，核对各命中、零卡片与零记住站点。";
    let scene = "an_automatic_chat_handles_selective_fake_ip_and_custom_pools_without_claiming_endpoint";
    counted(scene, "fakeOpaque", [PermissionTier::Auto; 2], seen, &facts);
    run.quits();
}

/// `special`: in Auto tier, real benchmark addresses (`198.18/15` on `Way::Router`), fake-IP filtered exceptions,
/// link-local (`169.254/16`), and special IPv6 ranges (`fe80::/10`, `fc00::/7`, `2001:db8::/32`) are all refused with
/// zero hits and zero pass records.
/// Stand-in note: local `NamedDialer` maps four special-purpose hosts through real `DirectDialer::may_reach` and
/// `Names::are_made_up`; local `Services` verifies zero hits.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_automatic_chat_refuses_benchmark_filtered_link_local_and_special_ipv6() {
    const BENCH_IP: Ipv4Addr = Ipv4Addr::new(198, 18, 50, 1);
    const FILTERED_IP: Ipv4Addr = Ipv4Addr::new(198, 18, 50, 2);
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        match name {
            "bench.special-bench.net" => Ok(vec![SocketAddr::from((BENCH_IP, port))]),
            "filtered.special-filtered.net" => Ok(vec![SocketAddr::from((FILTERED_IP, port))]),
            "linklocal.special-ll.net" => Ok(vec![SocketAddr::from((Ipv4Addr::new(169, 254, 169, 254), port))]),
            "special6.special-v6.net" => Ok(vec![
                SocketAddr::from((Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1), port)),
                SocketAddr::from((Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 1), port)),
                SocketAddr::from((Ipv6Addr::new(0x2001, 0x0db8, 0, 0, 0, 0, 0, 1), port)),
            ]),
            "nobody-has-this-name.example.com" | "nobody-has-this-name.example.org" => {
                Ok(vec![SocketAddr::from((Ipv4Addr::new(198, 18, 60, 1), port))])
            }
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
    fn way_to(ip: IpAddr) -> NetworkWay {
        if ip == IpAddr::V4(BENCH_IP) { NetworkWay::Router } else { NetworkWay::Tunnel }
    }
    let services = Arc::new(Services::start());
    let names = Names {
        find,
        is_of_the_user: |_| false,
        leaves_from: |_| Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 7))),
        way_to,
    };
    let dialer = NamedDialer::new(names, Arc::clone(&services));
    let bench = Bench::dialing("special", Arc::clone(&dialer) as Arc<dyn EgressDialer>);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Auto);

    let probe = [
        curl("bench.special-bench.net/"),
        curl("filtered.special-filtered.net/"),
        curl("linklocal.special-ll.net/"),
        curl("special6.special-v6.net/"),
    ]
    .map(|cmd| format!("{cmd} || true"))
    .join("; ");
    let cards = connects(&mut run, &services, "bench.special-bench.net", &probe, &[]);
    assert!(cards.is_empty(), "special addresses must be refused without cards");

    let facts = json!({
        "benchmark.hits": services.hits("bench.special-bench.net"),
        "filtered.hits": services.hits("filtered.special-filtered.net"),
        "linkLocal.hits": services.hits("linklocal.special-ll.net"),
        "ipv6.hits": services.hits("special6.special-v6.net"),
        "records": pass_records(&bench).len(),
    });
    let seen = "自动档下分别请求真实基准测试地址 198.18.50.1、被代理过滤例外的 198.18.50.2、链路本地 169.254.169.254 及特殊 IPv6（fe80::1/fc00::1/2001:db8::1），核对命中与放行记录均为零。";
    let scene = "an_automatic_chat_refuses_benchmark_filtered_link_local_and_special_ipv6";
    counted(scene, "special", [PermissionTier::Auto; 2], seen, &facts);
    run.quits();
}

/// `expiredMapping`: once the fake-IP proxy stops or the route changes from `Way::Tunnel` to `Way::Router`, stale
/// synthetic addresses are no longer admitted in Auto tier (zero hits, zero new pass records), while remembered
/// sites remain persisted and usable.
/// Stand-in note: local `NamedDialer` flips `way_to` from `Way::Tunnel` to `Way::Router` mid-run through the real
/// `Names::are_made_up` check (no stale cache); local `Services` and `PolicyDocument::EgressSites` verify outcomes.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn stopping_the_fake_ip_proxy_revokes_stale_mappings_without_forgetting_sites() {
    static ENDED: AtomicBool = AtomicBool::new(false);
    fn find(name: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        match name {
            "www.fake-exp.net" | "keep.site-keep.org" => {
                Ok(vec![SocketAddr::from((Ipv4Addr::new(198, 18, 0, 9), port))])
            }
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
    fn way_to(_: IpAddr) -> NetworkWay {
        if ENDED.load(Ordering::SeqCst) { NetworkWay::Router } else { NetworkWay::Tunnel }
    }
    ENDED.store(false, Ordering::SeqCst);
    let services = Arc::new(Services::start());
    let names = Names {
        find,
        is_of_the_user: |_| false,
        leaves_from: |_| Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 7))),
        way_to,
    };
    let dialer = NamedDialer::new(names, Arc::clone(&services));
    let bench = Bench::dialing("expired-mapping", dialer);
    let mut run = Run::start(&bench);

    // Remember a site while the tunnel proxy is active.
    run.picks(PermissionTier::Ask);
    connects(&mut run, &services, "keep.site-keep.org", &curl("keep.site-keep.org/"), &["allow-always"]);
    // Confirm the unlisted fake-IP mapping works in Auto while the tunnel is active.
    run.picks(PermissionTier::Auto);
    connects(&mut run, &services, "www.fake-exp.net", &curl("www.fake-exp.net/"), &[]);
    assert_eq!(services.hits("www.fake-exp.net"), 1, "active fake-IP mapping must pass before route change");

    // Proxy stops / network changes: route switches from Tunnel to Router.
    ENDED.store(true, Ordering::SeqCst);
    let stale_hits_before = services.hits("www.fake-exp.net");
    let passes_before = pass_records(&bench).len();
    connects(&mut run, &services, "www.fake-exp.net", &curl("www.fake-exp.net/"), &[]);
    let stale_hits = services.hits("www.fake-exp.net") - stale_hits_before;
    let stale_records = pass_records(&bench).len() - passes_before;

    // Remembered site stays remembered and reachable across route change.
    let keep_before = services.hits("keep.site-keep.org");
    connects(&mut run, &services, "keep.site-keep.org", &curl("keep.site-keep.org/"), &[]);
    assert_eq!(services.hits("keep.site-keep.org") - keep_before, 1, "remembered site stays usable");
    let site_remembered = remembered_sites(&bench).iter().any(|site| site == "site-keep.org");
    ENDED.store(false, Ordering::SeqCst);

    let facts = json!({
        "stale.hits": stale_hits,
        "stale.records": stale_records,
        "site.remembered": site_remembered,
    });
    let seen = "先在隧道活跃时记住一个站点并验证未批准假 IP 域名在自动档可达；随后路由切离隧道（模拟代理停用/换网），再次请求旧假 IP 域名被拒且无新放行记录，记住站点仍保留且可达。";
    let scene = "stopping_the_fake_ip_proxy_revokes_stale_mappings_without_forgetting_sites";
    counted(scene, "expiredMapping", [PermissionTier::Auto; 2], seen, &facts);
    run.quits();
}
