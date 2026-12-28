//! With a driver of the test in place of the real one, which would act on the screen of whoever runs this. It answers
//! in the shape of the real one: the results are those of `cua-driver-rs-v0.73.7` as
//! `packages/ui-mac/src/main/fixtures/cua-mcp/wire-samples.json` has them, where their origin is noted.
#![cfg(target_os = "macos")]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

/// `serve` listens until its input ends, `mcp` answers. What is asked for in the file `script.json` of the folder it
/// keeps decides how: `{"<tool>": <result>}`, where `"exit"` ends it and `"wait"` says nothing. It writes every start
/// and every call into `log.jsonl` there.
const STAND_IN: &str = r#"#!/usr/bin/perl
use strict; use warnings; use JSON::PP; use IO::Socket::UNIX; use IO::Select;
$| = 1;
my $home = $ENV{CUA_DRIVER_RS_HOME};
my $json = JSON::PP->new->canonical;
sub note { open(my $log, '>>', "$home/log.jsonl") or die; syswrite($log, $json->encode({ pid => $$, @_ }) . "\n"); close $log }
sub script { open(my $file, '<', "$home/script.json") or return {}; local $/; return decode_json(<$file>) }
my ($kind, @rest) = @ARGV;
my ($socket) = map { $rest[$_] eq '--socket' ? $rest[$_ + 1] : () } 0 .. $#rest;
note(kind => $kind, arguments => \@ARGV, environment => { map { $_ => $ENV{$_} } keys %ENV });
if ($kind eq 'serve') {
    my $listens = IO::Socket::UNIX->new(Local => $socket, Listen => 5) or die $!;
    my $ends = IO::Select->new(\*STDIN, $listens);
    while (1) {
        for my $ready ($ends->can_read) {
            if ($ready == $listens) { $listens->accept }
            elsif (!sysread(STDIN, my $said, 1024)) { exit 0 }
        }
    }
}
while (my $line = <STDIN>) {
    my $asked = decode_json($line);
    next unless defined $asked->{id};
    my $result = { serverInfo => { name => 'stand-in' } };
    if ($asked->{method} eq 'tools/call') {
        my $tool = $asked->{params}{name};
        note(kind => 'call', name => $tool, arguments => $asked->{params}{arguments});
        $result = script()->{$tool} // { content => [{ type => 'text', text => "ok $tool" }] };
        exit 3 if $result eq 'exit';
        next if $result eq 'wait';
    }
    print $json->encode({ jsonrpc => '2.0', id => $asked->{id}, result => $result }), "\n";
}
"#;

const NOTES: &str = include_str!("../../../packages/ext/host/shared/computer-use-service.ts");

struct Bench {
    place: PathBuf,
    host: Arc<ComputerDriver>,
    is_on: Arc<AtomicBool>,
    shown: Arc<Mutex<Vec<ScreenAccess>>>,
    identity: LaunchIdentity,
    socket: PathBuf,
    token: String,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let granted: Vec<_> = lock(&self.host.now).granted.keys().cloned().collect();
        assert_eq!(self.host.take_back(&granted).tell_all(), EndState::Ended);
        fs::remove_dir_all(&self.place).ok();
    }
}

fn start_of(attempt: &str) -> LaunchIdentity {
    LaunchIdentity { directory: "/work".into(), server: "codepuppy-computer-use".into(), attempt: attempt.into() }
}

impl Bench {
    fn new(name: &str) -> Self {
        let place = std::env::temp_dir().join(format!("cp-driver-{name}-{}", std::process::id()));
        fs::remove_dir_all(&place).ok();
        for folder in ["cua-driver", "cua-mcp", "keeps", "home"] {
            fs::create_dir_all(place.join(folder)).unwrap();
        }
        fs::write(place.join(DRIVER), STAND_IN).unwrap();
        fs::set_permissions(place.join(DRIVER), fs::Permissions::from_mode(0o755)).unwrap();
        let tools = ["click", "run_steps", "get_window_state", PERMISSIONS].map(|name| json!({ "name": name }));
        fs::write(place.join(OFFERED), json!({ "tools": tools }).to_string()).unwrap();
        let mut plan = DriverPlan::of(place.clone(), place.join("keeps"), Some(place.join("home")));
        plan.application = Some("app.example".into());
        let (is_on, shown) = (Arc::new(AtomicBool::new(true)), Arc::<Mutex<Vec<_>>>::default());
        let (on, shows) = (Arc::clone(&is_on), Arc::clone(&shown));
        let shows: ShowsAccess = Arc::new(move |access| lock(&shows).push(access));
        let host = ComputerDriver::new(plan, move || on.load(Ordering::SeqCst), Some(shows));
        let identity = start_of("1");
        let (socket, token) = Self::granted(&host, &identity);
        Self { place, host, is_on, shown, identity, socket, token }
    }

    fn granted(host: &Arc<ComputerDriver>, identity: &LaunchIdentity) -> (PathBuf, String) {
        let grant = serde_json::to_value(host.grant(identity).unwrap()).unwrap();
        let socket = grant["endpoint"].as_str().unwrap().strip_prefix("unix://").unwrap().to_owned();
        assert_eq!(grant["unixSockets"], json!([socket]));
        (socket.into(), grant["token"].as_str().unwrap().to_owned())
    }

    fn answers(&self, tools: &Value) {
        fs::write(self.place.join("keeps/script.json"), tools.to_string()).unwrap();
    }

    fn line(&self, session: &str, name: &str, arguments: &Value) -> Value {
        json!({ "schema": SCHEMA, "token": self.token, "op": "call_tool", "sessionID": session, "name": name,
            "arguments": arguments })
    }

    fn sends(&self, line: &Value) -> UnixStream {
        let mut stream = UnixStream::connect(&self.socket).unwrap();
        writeln!(stream, "{line}").unwrap();
        stream
    }

    fn asks(&self, line: &Value) -> Value {
        let mut said = String::new();
        BufReader::new(self.sends(line)).read_line(&mut said).unwrap();
        serde_json::from_str(&said).unwrap()
    }

    fn calls(&self, session: &str, name: &str) -> Value {
        self.asks(&self.line(session, name, &json!({})))
    }

    /// What the driver was started for and asked, of `kind`.
    fn log(&self, kind: &str) -> Vec<Value> {
        let log = fs::read_to_string(self.place.join("keeps/log.jsonl")).unwrap_or_default();
        let lines = log.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
        lines.filter(|line| line["kind"] == kind).collect()
    }

    fn running(&self) -> usize {
        let runs = |line: &Value| {
            let pid = line["pid"].to_string();
            std::process::Command::new("/bin/kill").args(["-0", &pid]).output().unwrap().status.success()
        };
        [self.log("serve"), self.log("mcp")].concat().iter().filter(|line| runs(line)).count()
    }
}

fn refused(code: &str, message: &str) -> Value {
    json!({ "ok": false, "code": code, "message": message })
}

fn wire(code: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": "private prose" }], "isError": true, "structuredContent": code_of(code) })
}

fn code_of(code: &str) -> Value {
    json!({ "code": code, "detail": "private detail" })
}

fn permissions(accessibility: bool, recording: bool) -> Value {
    let said = json!({ "accessibility": accessibility, "screen_recording": recording,
        "screen_recording_capturable": null });
    json!({ "content": [{ "type": "text", "text": "as it is" }], "structuredContent": said })
}

#[test]
fn nothing_runs_before_the_first_call_and_nothing_after_the_last_start_is_taken_back() {
    let bench = Bench::new("life");
    let folder = bench.socket.parent().unwrap().to_owned();
    let mut other = bench.line("a", "click", &json!({}));
    other["token"] = json!("0".repeat(64));
    assert_eq!(bench.asks(&other), refused("unauthorized", "invalid computer-use token"));
    other["token"] = json!(bench.token);
    other["more"] = json!(1);
    assert_eq!(bench.asks(&other), refused("unauthorized", "invalid request"));
    assert_eq!(bench.calls("a", "install_extension"), refused("tool_not_allowed", "Unknown tool: install_extension"));
    assert!(bench.log("serve").is_empty());

    let ok = json!({ "ok": true, "result": { "content": [{ "type": "text", "text": "ok click" }] } });
    assert_eq!(
        [bench.calls("a", "click"), bench.calls("b", "click"), bench.calls("a", "click")],
        [ok.clone(), ok.clone(), ok]
    );
    assert_eq!((bench.log("serve").len(), bench.log("mcp").len(), bench.running()), (1, 2, 3));

    // The service of another folder is still there when the first one ends.
    let second = start_of("2");
    assert_eq!(Bench::granted(&bench.host, &second).0, bench.socket);
    assert_eq!(bench.host.take_back([&bench.identity]).tell_all(), EndState::Ended);
    assert_eq!((bench.running(), folder.exists()), (3, true));
    assert_eq!(bench.calls("a", "click"), refused("unauthorized", "invalid computer-use token"));
    assert_eq!(bench.host.take_back([&second]).tell_all(), EndState::Ended);
    assert_eq!((bench.running(), folder.exists()), (0, false));
}

/// Nobody can tell whether something the driver let go of has ended. Whoever takes the last start back hears that as often
/// as they ask, until it has, also when the driver itself is long gone.
#[test]
fn what_the_driver_let_go_of_is_there_until_it_is_known_to_have_ended() {
    let bench = Bench::new("unended");
    assert_eq!(bench.calls("a", "click")["ok"], true);
    let is_over = Arc::new(AtomicBool::new(false));
    let over = Arc::clone(&is_over);
    bench.host.lets_go(move || if over.load(Ordering::SeqCst) { EndState::Ended } else { EndState::Unknown });
    let asks = || bench.host.take_back([&bench.identity]).tell_all();
    let still = [asks(), asks()];
    assert_eq!((still, bench.running()), ([EndState::Unknown; 2], 0));
    is_over.store(true, Ordering::SeqCst);
    assert_eq!((asks(), bench.host.over.is_empty()), (EndState::Ended, true));
}

#[test]
fn the_driver_measures_nothing_and_writes_no_file_it_is_asked_for() {
    let bench = Bench::new("spec");
    let steps = json!({ "observe": { "screenshot_out_file": "/x", "pid": 1 },
        "steps": [{ "tool": "get_window_state", "args": { "tree_out_file": "/y", "window_id": 2 } }] });
    bench.asks(&bench.line("a", "run_steps", &steps));
    let asked =
        json!({ "observe": { "pid": 1 }, "steps": [{ "tool": "get_window_state", "args": { "window_id": 2 } }] });
    assert_eq!(bench.log("call")[0]["arguments"], asked);
    let (serve, session) = (bench.log("serve").remove(0), bench.log("mcp").remove(0));
    let socket = bench.socket.with_file_name("d-1.sock");
    let runs = ["serve", "--socket", socket.to_str().unwrap(), "--permission-mode", "standard"];
    let runs = [&runs[..], &["--no-permissions-gate", "--grant", "existing-profile"]].concat();
    assert_eq!(serve["arguments"], json!(runs));
    assert_eq!(session["arguments"], json!(["mcp", "--embedded", "--socket", socket]));
    let keeps = bench.place.join("keeps");
    for started in [&serve["environment"], &session["environment"]] {
        for name in ["CUA_DRIVER_RS_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME"] {
            assert_eq!(started[name], json!(keeps), "{name}");
        }
        for (name, value) in [
            ("CUA_DRIVER_EMBEDDED", "1"),
            ("CUA_DRIVER_PARENT_LIVENESS_STDIN", "1"),
            ("DO_NOT_TRACK", "1"),
            ("CUA_TELEMETRY", "0"),
            ("CUA_DRIVER_RS_UPDATE_CHECK", "0"),
            ("CUA_DRIVER_HOST_BUNDLE_ID", "app.example"),
        ] {
            assert_eq!(started[name], value, "{name}");
        }
        assert_eq!(started["HOME"], json!(bench.place.join("home")));
        assert!(started.get("CARGO_MANIFEST_DIR").is_none(), "nothing else of this process");
    }
}

#[test]
fn a_call_that_breaks_off_is_not_made_again_and_one_nobody_waits_for_ends() {
    let bench = Bench::new("broken");
    bench.answers(&json!({ "click": "exit", "run_steps": "wait" }));
    assert_eq!(bench.calls("a", "click"), refused("daemon_error", INTERRUPTED));
    assert_eq!(bench.log("call").len(), 1);
    assert_eq!(bench.calls("a", "get_window_state")["ok"], true);
    assert_eq!((bench.log("serve").len(), bench.log("mcp").len()), (1, 2));

    let asker = bench.sends(&bench.line("a", "run_steps", &json!({})));
    let deadline = Instant::now() + Duration::from_secs(10);
    let until = |what: &str, done: &dyn Fn() -> bool| {
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    until("the call", &|| bench.log("call").len() == 3);
    assert_eq!(bench.running(), 2);
    drop(asker);
    until("the end of the session", &|| bench.running() == 1);
}

#[test]
fn what_the_user_has_to_switch_on_is_shown_once_and_known_by_the_next_driver() {
    let bench = Bench::new("access");
    bench.answers(&json!({ "click": wire("permission_required"), PERMISSIONS: permissions(false, false) }));
    let told = refused("permission_required", NO_ACCESSIBILITY);
    assert_eq!(bench.calls("a", "click"), told);
    let probe = bench.log("call").pop().unwrap();
    assert_eq!((&probe["name"], &probe["arguments"]), (&json!(PERMISSIONS), &json!({ "prompt": false })));
    let both = [ScreenAccess::Accessibility, ScreenAccess::Recording];
    assert_eq!(*lock(&bench.shown), both);
    assert_eq!(bench.calls("a", "click"), told);
    assert_eq!(bench.log("serve").len(), 1, "it was started just now");
    thread::sleep(KNOWS_FOR);
    bench.answers(&json!({ "click": wire("screen_recording_permission_denied") }));
    assert_eq!(bench.calls("a", "click"), refused("permission_required", NO_RECORDING));
    assert_eq!((bench.log("serve").len(), bench.running()), (2, 2));
    assert_eq!(*lock(&bench.shown), both, "once");

    // Its own report is told as it is, and a refusal for another reason is not taken for one of the system.
    bench.answers(&json!({ PERMISSIONS: permissions(true, true), "click": wire("permission_denied"),
        "run_steps": wire("background_unavailable") }));
    let said = json!({ "ok": true, "result": permissions(true, true) });
    assert_eq!(bench.calls("a", PERMISSIONS), said);
    for (tool, code) in [("click", "permission_denied"), ("run_steps", "background_unavailable")] {
        assert_eq!(bench.calls("a", tool), json!({ "ok": true, "result": wire(code) }), "{tool}");
    }
}

#[test]
fn a_package_that_is_switched_off_answers_nothing_and_the_words_are_those_of_the_extension() {
    let bench = Bench::new("off");
    bench.is_on.store(false, Ordering::SeqCst);
    assert_eq!(bench.calls("a", "click"), refused("package_disabled", SWITCHED_OFF));
    assert!(bench.log("serve").is_empty());
    let words = NOTES.replace("\\\"", "\"");
    for note in [NO_ACCESSIBILITY, NO_RECORDING, NOT_ALLOWED, INTERRUPTED, SWITCHED_OFF] {
        assert!(words.contains(note), "{note}");
    }
}
