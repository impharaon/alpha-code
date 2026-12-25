//! Scenario (EP-04, EP-09, EP-11) over the engine of the packaged application, which runs in its own fence
//! (`tests/support/candidate.rs`): one question about several folders, what an account allowed once another one signs
//! in, and what only the proxy of the user leads to. Nothing is replaced for it but the model.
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
#[path = "../support/home.rs"]
mod home;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use asking::*;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_desktop::WindowShell;
use codepuppy_ui::components::Text;
use codepuppy_ui::host::{Runtime, WheelEvent};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message, list_item_key};
use entrypoints::*;
use feature_conversation::TIER_BUTTON;
use feature_settings::allowed::{ALLOWED, ALLOWED_CONTENT};
use support::*;

/// A command that was kept from writing in several folders asks for all of them in one question. The answer counts
/// for each of them or for none: refused, or while one of them is not the folder the card showed, nothing is
/// opened. Allowed, the engine that runs has them from its next command on, and what it started before has not.
#[test]
fn one_answer_opens_every_folder_a_command_was_refused_in_or_none() {
    // The temporary folders of a computer are open to every program: this one is not.
    let outside = TempRoot::under(Path::new("/Users/Shared"), "folders", BuildChannel::Dev);
    let machine = machine("candidate-folders");
    if machine.source != "candidate" {
        // From its sources the engine enters no fence, so it is refused nothing.
        return;
    }
    let folder = |name: &str| -> PathBuf {
        std::fs::create_dir_all(outside.path.join(name)).unwrap();
        outside.path.join(name).canonicalize().unwrap()
    };
    let (one, two, third) = (folder("one"), folder("two"), folder("third"));
    let writes = |files: &[&PathBuf]| {
        let lines = files.iter().map(|folder| format!("echo said >> '{}/note.txt'", folder.display()));
        lines.collect::<Vec<_>>().join("; ")
    };
    let is_written = |folder: &PathBuf| folder.join("note.txt").exists();
    let names = |asked: &str, folder: &PathBuf| asked.contains(&format!("{}/*", folder.display()));
    let both = writes(&[&one, &two]);
    let mut run = Run::start(&machine);
    let engines = machine.engine_processes();

    // It lives on in the fence it was started in, for two minutes at the most.
    let (go, done) = ("early-go", "early-done");
    let waits = format!(
        "for turn in \\$(seq 600); do [ -e {go} ] && break; sleep 0.2; done; {}; echo \\$? > {done}",
        writes(&[&one])
    );
    let (asked, _) = run.runs("early", &format!("nohup sh -c \"{waits}\" > /dev/null 2>&1 &"), &[]);
    assert_eq!(asked, [""; 0]);

    let asked = run.is_asked("refused", &both);
    assert!(names(&asked, &one) && names(&asked, &two), "one question about both: {asked}");
    run.refuses();
    assert!(!is_written(&one) && !is_written(&two));

    let asked = run.is_asked("changed", &both);
    assert!(names(&asked, &one) && names(&asked, &two), "a refusal is not kept: {asked}");
    // One made beside it first is certainly another folder.
    let beside = folder("two-new");
    std::fs::remove_dir(&two).unwrap();
    std::fs::rename(&beside, &two).unwrap();
    press(&mut run.chat, &card("allow-once"));
    let changed = I18nCatalog::new(Locale::EnUs).text(Message::ApprovalChanged);
    until(&mut run.chat, "what became of the answer", |rt| {
        rt.elements().iter().any(|info| info.text.as_deref() == Some(changed))
    });
    assert_eq!(text_of(&run.chat, &card("title")).as_deref(), Some(asked.as_str()), "it waits for another answer");
    run.refuses();
    let asked = run.is_asked("still-closed", &writes(&[&one]));
    assert!(names(&asked, &one), "the folder that did not change was not opened either: {asked}");
    run.refuses();

    let (asked, _) = run.runs("allowed", &both, &["allow-once"]);
    assert!(matches!(asked.as_slice(), [asked] if names(asked, &one) && names(asked, &two)), "{asked:?}");
    let (asked, told) = run.runs("again", &both, &[]);
    assert!(asked.is_empty() && is_written(&one) && is_written(&two), "{told}");
    let asked = run.is_asked("third", &writes(&[&third]));
    assert!(names(&asked, &third) && !names(&asked, &one), "no other folder came with them: {asked}");
    run.refuses();
    assert!(!is_written(&third));

    std::fs::remove_file(one.join("note.txt")).unwrap();
    let (asked, told) =
        run.runs("go", &format!("touch {go}; while [ ! -e {done} ]; do sleep 0.2; done; cat {done}"), &[]);
    assert!(asked.is_empty() && told.trim_end() != "0" && !is_written(&one), "it got no more than it had: {told}");
    assert_eq!(machine.engine_processes(), engines, "it is the engine that ran before");
    run.quits();
}

const ALLOWED_ROWS: &str = "settings/allowed:rows";

/// What the page lists as allowed in this project.
fn allowed(rt: &Runtime<WindowShell>) -> Vec<String> {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    let rows = (0..).map_while(|at| page.component::<Text>(&list_item_key(ALLOWED_CONTENT, at)));
    let words = |row: &Text| match &row.words {
        ChoiceLabel::Text(words) => words.clone(),
        ChoiceLabel::Message(words) => panic!("{words}"),
    };
    rows.map(words).collect()
}

/// What one account allowed for good lets nothing through under another one, and is there again when it comes
/// back. A card that waits goes with its account. Taken back on the page, a rule counts no more from the next call
/// on, and not after the next change of the account either.
#[test]
fn what_an_account_allowed_counts_for_no_other_and_no_longer_than_it_is_listed() {
    const FIRST: &str = "echo allowed-by-the-first";
    const SECOND: &str = "echo allowed-by-the-second";
    const OTHER_ACCOUNT: &str = "acct_b";
    let machine = machine("candidate-accounts");
    let mut run = Run::start(&machine);
    let asks = |run: &mut Run<'_>| {
        press(&mut run.chat, TIER_BUTTON);
        press(&mut run.chat, "conversation/tier-ask");
    };
    asks(&mut run);
    assert_eq!(run.runs("first", FIRST, &["allow-always"]).0.len(), 1);
    assert_eq!(run.runs("first-again", FIRST, &[]).0, [""; 0]);
    until(&mut run.tools, "the rule", |rt| allowed(rt) == [FIRST]);
    let project = PathBuf::from(machine.world.directory().as_str());
    run.is_asked("waits", "touch written-for-nobody");

    run.changes_to(OTHER_ACCOUNT);
    assert!(element(&run.chat, &card("title")).is_none(), "the card went with its account");
    asks(&mut run);
    until(&mut run.tools, "no rule", |rt| allowed(rt).is_empty());
    let (asked, _) = run.runs("not-allowed", FIRST, &["allow-once"]);
    assert_eq!(asked.len(), 1, "the other account allowed it");
    assert_eq!(run.runs("second", SECOND, &["allow-always"]).0.len(), 1);
    until(&mut run.tools, "its own rule", |rt| allowed(rt) == [SECOND]);

    run.changes_to(FIRST_ACCOUNT);
    asks(&mut run);
    until(&mut run.tools, "the rule of the first", |rt| allowed(rt) == [FIRST]);
    assert_eq!(run.runs("first-back", FIRST, &[]).0, [""; 0]);
    let (asked, _) = run.runs("second-gone", SECOND, &["allow-once"]);
    assert_eq!(asked.len(), 1, "that was the other one's");
    let engines = machine.engine_processes();
    // The table is wider than the page, by the long name of the folder.
    let [x, y, width, height] = element(&run.tools, ALLOWED_ROWS).unwrap().rect;
    run.tools.wheel_event(WheelEvent::new(-2000.0, 0.0).at(x + width / 2.0, y + height / 2.0));
    run.tools.frame(1.0 / 60.0);
    run.tools.settle_all();
    run.tools.frame(0.0);
    press(&mut run.tools, &list_item_key(ALLOWED, 0));
    until(&mut run.tools, "no rule any more", |rt| allowed(rt).is_empty());
    let (asked, _) = run.runs("taken-back", FIRST, &["allow-once"]);
    assert_eq!((asked.len(), machine.engine_processes()), (1, engines), "the engine that runs asks again");

    run.changes_to(OTHER_ACCOUNT);
    asks(&mut run);
    assert_eq!(run.runs("second-back", SECOND, &[]).0, [""; 0], "the other one's was not touched");
    run.changes_to(FIRST_ACCOUNT);
    asks(&mut run);
    let (asked, _) = run.runs("still-taken-back", FIRST, &["allow-once"]);
    assert_eq!(asked.len(), 1);
    assert!(!project.join("written-for-nobody").exists(), "nobody ever allowed it");
    run.quits();
}

/// A name nobody can look up: only the proxy of the user knows where it leads.
const INTRANET: &str = "wiki.only-by-proxy.test";
const PAGE: &str = "the page of the intranet";

/// Hands each connection to a port of this computer to `serve`, on a thread of its own. Returns the port.
fn listens(serve: impl Fn(TcpStream) + Clone + Send + 'static) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let serve = serve.clone();
            std::thread::spawn(move || serve(stream));
        }
    });
    port
}

/// The head of the request that comes in on `stream`.
fn head_of(stream: &TcpStream) -> Vec<String> {
    let lines = BufReader::with_capacity(1, stream).lines().map_while(Result::ok);
    lines.take_while(|line| !line.is_empty()).collect()
}

/// The server in the network of a company, and the proxy the user has set up, which leads there and nowhere else.
fn proxy_into_the_intranet() -> u16 {
    let server = listens(|mut stream| {
        head_of(&stream);
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", PAGE.len());
        stream.write_all(format!("{head}{PAGE}").as_bytes()).ok();
    });
    listens(move |mut client| {
        let head = head_of(&client);
        let words: Vec<&str> = head.first().map_or("", String::as_str).split(' ').collect();
        let (tunnel, plain) = (format!("{INTRANET}:80"), format!("http://{INTRANET}/"));
        let is_tunnel = match words.as_slice() {
            ["CONNECT", to, _] if *to == tunnel => true,
            ["GET", to, _] if *to == plain => false,
            _ => return drop(client.write_all(b"HTTP/1.1 502 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")),
        };
        let mut far = TcpStream::connect((Ipv4Addr::LOCALHOST, server)).unwrap();
        if is_tunnel {
            client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            let asked = head_of(&client).join("\r\n");
            far.write_all(format!("{asked}\r\n\r\n").as_bytes()).unwrap();
        } else {
            far.write_all(format!("{}\r\n\r\n", head.join("\r\n")).as_bytes()).unwrap();
        }
        std::io::copy(&mut far, &mut client).ok();
        client.shutdown(Shutdown::Both).ok();
    })
}

/// EP-09 (`proxyEnv`): what the user reaches only by their proxy, a command reaches once its chat is outside the
/// fence, encrypted or not. It gets the page. In the fence, and past the proxy, there is no way there.
#[test]
fn a_command_outside_the_fence_gets_a_page_only_the_proxy_of_the_user_leads_to() {
    const NAME: &str = "a_command_outside_the_fence_gets_a_page_only_the_proxy_of_the_user_leads_to";
    const BEHIND: &str = "CODEPUPPY_TEST_PROXY_OF_THE_USER";
    let Some(proxy) = std::env::var_os(BEHIND) else {
        // The application takes the proxy from the variables it was started with.
        let home = TempRoot::new("candidate-proxy-home", BuildChannel::Dev);
        std::fs::create_dir_all(&home.path).unwrap();
        let proxy = format!("http://127.0.0.1:{}", proxy_into_the_intranet());
        let mut program = Command::new(std::env::current_exe().unwrap());
        let ended = home::live_in(&mut program, &home.path.canonicalize().unwrap())
            .args([NAME, "--exact", "--nocapture", "--test-threads=1"])
            .envs([("HTTPS_PROXY", &proxy), (BEHIND, &proxy)])
            .env("NO_PROXY", "127.0.0.1,localhost")
            .stdin(Stdio::null())
            .status();
        assert!(ended.unwrap().success());
        return;
    };
    let machine = machine("candidate-proxy");
    if machine.source != "candidate" {
        // From its sources the engine enters no fence, so nothing leaves it.
        return;
    }
    let mut run = Run::start(&machine);
    let gets = |more: &str| format!("curl -s -m 10 {more} http://{INTRANET}/; echo \" ended=$?\"");
    let proxy = proxy.to_str().unwrap();
    let (_, told) = run.runs("fenced", &gets(&format!("-p -x {proxy}")), &[]);
    assert!(told.contains("ended=7") && !told.contains(PAGE), "the proxy of the user is shut for it: {told}");

    press(&mut run.chat, TIER_BUTTON);
    press(&mut run.chat, "conversation/tier-unsandboxed");
    let (asked, told) = run.runs("past-it", &gets("--noproxy '*'"), &[]);
    // A computer behind a VPN may have an address for every name, but no page there.
    assert!(asked.is_empty() && !told.contains("ended=0") && !told.contains(PAGE), "{told}");
    for (name, more) in [("plain", ""), ("tunnel", "-p")] {
        let (asked, told) = run.runs(name, &gets(more), &[]);
        assert!(asked.is_empty() && told.starts_with(&format!("{PAGE} ended=0")), "{name}: {told}");
    }
    run.quits();
}
