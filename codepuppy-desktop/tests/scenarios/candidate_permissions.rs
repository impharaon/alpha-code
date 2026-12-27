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
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::WindowShell;
use codepuppy_ui::components::Text;
use codepuppy_ui::host::{Runtime, WheelEvent};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message, list_item_key};
use entrypoints::*;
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
    let names = |asked: &str, folder: &PathBuf| asked.lines().any(|line| Path::new(line) == folder);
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
    assert_eq!(asks_for(&run.chat).as_deref(), Some(asked.as_str()), "it waits for another answer");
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
    let asks = |run: &mut Run<'_>| choose_tier(&mut run.chat, PermissionTier::Ask);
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

    choose_tier(&mut run.chat, PermissionTier::FullUnsandboxed);
    let (asked, told) = run.runs("past-it", &gets("--noproxy '*'"), &[]);
    // A computer behind a VPN may have an address for every name, but no page there.
    assert!(asked.is_empty() && !told.contains("ended=0") && !told.contains(PAGE), "{told}");
    for (name, more) in [("plain", ""), ("tunnel", "-p")] {
        let (asked, told) = run.runs(name, &gets(more), &[]);
        assert!(asked.is_empty() && told.starts_with(&format!("{PAGE} ended=0")), "{name}: {told}");
    }
    run.quits();
}

/// Matrix `sameRoot/ask-auto` (net:AC-15, four:AC-10): while an Ask-tier background command runs in Window 1,
/// Window 2 on the same chat switches to Auto and connects to `both.example.com`. Because the Ask background shell
/// is still alive in the same root, nothing goes out before the user answers the single approval card; once the
/// background command finishes, a later Auto connection goes out directly without asking.
#[test]
fn a_step_in_ask_tier_still_asks_for_connections_after_another_window_switches_the_chat_to_auto() {
    use candidate::ENGINE_PATIENCE;
    use codepuppy_contracts::entities::CanonicalDirectory;
    use codepuppy_desktop::application::approval_desk::ApprovalAsker;
    use codepuppy_session::timeline::ExecutionStatus;
    use codepuppy_storage::PolicyDocument;
    use codepuppy_ui::host::Env;
    use feature_conversation::COMPOSER;
    use serde_json::json;
    use std::collections::BTreeSet;

    let machine = machine("same-root-ask-auto");
    let mut run = Run::start(&machine);
    choose_tier(&mut run.chat, PermissionTier::Ask);

    let project = PathBuf::from(machine.world.directory().as_str());
    let [began, online, answered, end_bg, ended] =
        ["bg-began", "bg-online", "bg-answered", "bg-end", "bg-ended"].map(|name| project.join(name));
    let waits_for = |file: &Path| format!("until [ -e '{}' ]; do sleep 0.1; done", file.display());
    let curl_cmd = |site: &str| format!("curl -s -m 20 -w 'proxy said %{{http_connect}}' https://{site}/");
    let bg_cmd = format!(
        "touch '{began}'; {}; {} > '{answered}.part'; mv '{answered}.part' '{answered}'; {}; touch '{}'",
        waits_for(&online),
        curl_cmd("old.example.com"),
        waits_for(&end_bg),
        ended.display(),
        began = began.display(),
        answered = answered.display(),
    );
    // The model gives its next call the same name.
    let call = "call_1";
    machine.gateway.calls_next(
        call,
        "shell",
        &json!({ "command": bg_cmd, "description": "ask bg", "background": true }),
    );
    machine.gateway.says_next("bg launched");
    fill(&mut run.chat, COMPOSER, "start ask bg");
    press(&mut run.chat, "conversation/send");
    until_within(&mut run.chat, ENGINE_PATIENCE, "shell card for ask bg", |rt| asks_for(rt).is_some());
    press(&mut run.chat, &card("allow-once"));

    let is_chat_idle = |rt: &Runtime<WindowShell>| {
        let host = host_of(rt);
        let session = host.chat(id_of(rt)).and_then(|c| c.session);
        let snap = host.session_snapshot();
        session.and_then(|s| snap.timeline(&s)).is_some_and(|t| t.status() == &ExecutionStatus::Idle)
    };
    until_within(&mut run.chat, ENGINE_PATIENCE, "ask bg running and launch turn idle", |rt| {
        began.exists() && shows(rt, "bg launched") && is_chat_idle(rt)
    });
    let session = run.host.chat(id_of(&run.chat)).unwrap().session.unwrap();

    // Window 2 opens on the SAME chat and switches to Auto while the Ask background shell stays alive.
    let mut second =
        opened(run.host.open_window_in(machine.world.directory()).headless(VIEWPORT, Env::new(false, 2.0)));
    run.host.open_chat_session(id_of(&second), Some(session.clone())).unwrap();
    until_within(&mut second, ENGINE_PATIENCE, "window 2 joined same chat", |rt| {
        host_of(rt).chat(id_of(rt)).and_then(|c| c.session) == Some(session.clone()) && is_chat_idle(rt)
    });
    go_to_chat_alone(&mut second);
    choose_tier(&mut second, PermissionTier::Auto);

    let dialled_has =
        |needle: &str| machine.world.upstream.dialled.lock().unwrap().iter().any(|entry| entry.contains(needle));

    machine.gateway.calls_next(
        call,
        "shell",
        &json!({ "command": curl_cmd("both.example.com"), "description": "connect both" }),
    );
    machine.gateway.says_next("both finished");
    fill(&mut second, COMPOSER, "connect to both");
    press(&mut second, "conversation/send");

    until_within(&mut second, ENGINE_PATIENCE, "egress card or premature completion", |rt| {
        asks_for(rt).is_some() || shows(rt, "both finished")
    });
    assert!(!ended.exists(), "Ask background shell must still be alive");
    assert!(
        !dialled_has("both.example.com"),
        "connection to both.example.com must NOT go out before user answers the card"
    );
    let shown = asks_for(&second);
    assert!(
        shown.as_deref().is_some_and(|target| target.contains("both.example.com")),
        "expected egress card for both.example.com, got {shown:?}"
    );
    let questions = || {
        let asked = run.host.pending_approvals().into_iter().filter(|asked| asked.asker == ApprovalAsker::Egress);
        asked.map(|asked| asked.request).collect::<BTreeSet<_>>().len()
    };
    assert_eq!(questions(), 1, "exactly one question/request for the held connection");

    press(&mut second, &card("allow-once"));
    until_within(&mut second, ENGINE_PATIENCE, "both finished after allow-once", |rt| {
        shows(rt, "both finished") && is_chat_idle(rt)
    });
    assert!(dialled_has("both.example.com"), "connection passes after allow-once");

    // Another folder opens, so the extension says once more all that runs, now that a later step has a call of that name.
    let other = project.with_file_name("another-folder");
    std::fs::create_dir_all(&other).unwrap();
    let other = CanonicalDirectory::new(other.canonicalize().unwrap().to_str().unwrap()).unwrap();
    let mut third = opened(run.host.open_window_in(other).headless(VIEWPORT, Env::new(false, 2.0)));
    go_to_chat_alone(&mut third);
    machine.gateway.says_next("another folder answers");
    fill(&mut third, COMPOSER, "hello");
    press(&mut third, "conversation/send");
    until_within(&mut third, ENGINE_PATIENCE, "an answer in another folder", |rt| {
        shows(rt, "another folder answers") && is_chat_idle(rt)
    });

    // The old command goes online itself: it has the tier of its own step still.
    std::fs::write(&online, "").unwrap();
    until_within(&mut second, ENGINE_PATIENCE, "a card for the old command, or its answer", |rt| {
        asks_for(rt).is_some() || answered.exists()
    });
    assert!(!dialled_has("old.example.com"), "it is held until the user answers");
    let shown = asks_for(&second);
    assert!(shown.as_deref().is_some_and(|target| target.contains("old.example.com")), "{shown:?}");
    assert_eq!(questions(), 1);
    press(&mut second, &card("allow-once"));
    until_within(&mut second, ENGINE_PATIENCE, "the answer the old command got", |_| answered.exists());
    assert!(dialled_has("old.example.com"), "it reached whom it called");
    let said = std::fs::read_to_string(&answered).unwrap();
    assert!(said.contains("proxy said 200"), "{said}");

    let passes_path = machine.world.root.compose().policy.path(PolicyDocument::EgressPasses).to_path_buf();
    let passes_before = std::fs::read_to_string(&passes_path).unwrap_or_default();
    assert!(
        !passes_before.contains("both.example.com") && !passes_before.contains("old.example.com"),
        "card-approved connections must not record an AllowAll pass: {passes_before}"
    );

    // Finish the Ask background command: it wakes the session once; after it ends, Auto passes without asking.
    let turns_before = machine.gateway.turns().len();
    machine.gateway.says_next("bg finished");
    std::fs::write(&end_bg, "").unwrap();
    until_within(&mut second, ENGINE_PATIENCE, "ask bg finished and session idle", |rt| {
        ended.exists() && machine.gateway.turns().len() > turns_before && is_chat_idle(rt)
    });

    machine.gateway.calls_next(
        "call_after",
        "shell",
        &json!({ "command": curl_cmd("after.example.com"), "description": "connect after" }),
    );
    machine.gateway.says_next("after finished");
    fill(&mut second, COMPOSER, "connect after bg ended");
    press(&mut second, "conversation/send");
    until_within(&mut second, ENGINE_PATIENCE, "after finished without card", |rt| {
        asks_for(rt).is_some() || (shows(rt, "after finished") && is_chat_idle(rt))
    });
    assert_eq!(asks_for(&second), None, "finished Ask command must stop counting at once");
    assert!(dialled_has("after.example.com"));
    let passes_after = std::fs::read_to_string(&passes_path).unwrap_or_default();
    assert!(passes_after.contains("after.example.com"), "Auto alone records pass: {passes_after}");

    run.quits();
}
