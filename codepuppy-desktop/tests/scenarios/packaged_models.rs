//! The three ways to a model of the packaged application: over the platform, with a key of the user for a provider it
//! knows, and to an endpoint of the user's own. What a service reports of an answer is what the page shows of it, and a
//! key that is gone or not taken any more costs nothing on the platform (AC-03).
//! `scripts/native-package/verify-scenes.ts --only models` runs this on a candidate. The last scene asks real providers
//! instead of the services of the test: `scripts/native-sdk-probe/live/packaged.ts` runs that one.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/live.rs"]
mod live;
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

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use candidate::*;
use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::bindings::sidebar::{NEW_CHAT_KEY, chat_key};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{Surface, WindowShell};
use codepuppy_ui::components::ApprovalTarget;
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use feature_conversation::{COMPOSER, INFO_BUTTON, INFO_FIGURES, SEND, STOP};
use live::{Live, Sent, letters};
use packaged::*;
use serde_json::{Value, json};
use support::*;

/// Names the folder with the certificate of the user's services to the program that runs a scene.
const TRUSTING: &str = "CODEPUPPY_SCENE_TRUSTS";
/// A provider the application knows, and the endpoint only the user knows: where each is, and the key for it.
const DEEPSEEK: (&str, &str) = ("api.deepseek.com", "sk-own-0001");
const LAB: (&str, &str) = ("lab.example.test", "sk-lab-0001");
const LAB_MODEL: &str = "lab-large";

/// What the user is told of a model whose key is not there.
const KEY_MISSING: &str = "Its key is missing and it is paused. Enter it in Models and providers.";

/// Plays `scene` on a computer with the user's two services, in a program of its own: an engine passes on which
/// certificates its application was told to trust as it started.
fn among_services(name: &str, scene: impl FnOnce(&Bench)) {
    let Some(folder) = std::env::var_os(TRUSTING) else {
        let folder = TempRoot::new("trust", BuildChannel::Dev);
        std::fs::create_dir_all(&folder.path).unwrap();
        let mut program = Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(TRUSTING, &folder.path)
            .env("NODE_EXTRA_CA_CERTS", folder.path.join("certificate.pem"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // Whoever reads the results of this program finds one of each scene.
        for line in BufReader::new(program.stdout.take().unwrap()).lines() {
            println!("  scene: {}", line.unwrap());
        }
        assert!(program.wait().unwrap().success(), "{name}");
        return;
    };
    let bench = Bench::new("models");
    let (machine, hosts) = (&bench.machine, [DEEPSEEK.0, LAB.0]);
    let services = FarEnd::start(Path::new(&folder), runtime_of(&machine.install), &machine.gateway, &hosts);
    machine.egress_dialer.set(ToUpstream::at(services.address)).ok().unwrap();
    scene(&bench);
}

// ── the models ──────────────────────────────────────────────────────────────────────────────

/// One way to a model.
struct Route {
    /// How the list of the models calls it, and its model there.
    kind: &'static str,
    model: &'static str,
    /// Where that is and with which key. `None` for the platform, which is asked for the account.
    service: Option<(&'static str, &'static str)>,
    /// What it reports of a turn that comes to its end, and of the first step of one that does not.
    whole: Reported,
    begun: Reported,
}

/// What a service counted in one answer: what it was sent, how much of that it had kept, what it wrote and how much of
/// that it only thought. And how the page has to say that.
struct Reported {
    counted: [u64; 4],
    shown: Foot,
}

/// How much an answer took and how much of what was sent for it had been kept, as the page says it.
type Foot = (Option<&'static str>, Option<&'static str>);

/// The page counts what was sent anew and what was written, as the versions before it do.
const ROUTES: [Route; 3] = [
    Route {
        kind: "platform",
        model: FLASH,
        service: None,
        whole: Reported { counted: [913, 640, 57, 21], shown: (Some("330 tokens"), Some("Cache hit 70%")) },
        begun: Reported { counted: [431, 320, 29, 8], shown: (Some("140 tokens"), Some("Cache hit 74%")) },
    },
    Route {
        kind: "byok",
        model: "deepseek-flash",
        service: Some(DEEPSEEK),
        whole: Reported { counted: [805, 512, 44, 13], shown: (Some("337 tokens"), Some("Cache hit 64%")) },
        begun: Reported { counted: [523, 384, 31, 0], shown: (Some("170 tokens"), Some("Cache hit 73%")) },
    },
    Route {
        kind: "custom",
        model: LAB_MODEL,
        service: Some(LAB),
        whole: Reported { counted: [702, 128, 31, 0], shown: (Some("605 tokens"), Some("Cache hit 18%")) },
        begun: Reported { counted: [388, 0, 17, 0], shown: (Some("405 tokens"), None) },
    },
];
/// What was sent anew and what was written, thoughts aside, in all of [`ROUTES`].
const IN_ALL: &str = "\nInput usage  1,778\nOutput usage  167\n";

fn piece(delta: &Value, finish: Option<&str>) -> Value {
    json!({
        "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "candidate",
        "choices": [{ "index": 0, "delta": delta, "logprobs": null, "finish_reason": finish }], "usage": null,
    })
}

impl Route {
    /// The end of an answer with what was `counted`. DeepSeek, behind the platform as well, says it with the reason of
    /// the end (docs/verification/2026-08-27-req138-1144-real-model-chain/results/unfenced-pro-refusal.json), others
    /// say it afterwards (packages/ai/test/fixtures/recordings/venice-chat/deepseek-v4-flash-preserves-reasoning-
    /// through-a-tool-loop-and-follow-up.json). Nothing is counted in the pieces before.
    fn ends(&self, reason: &str, counted: [u64; 4]) -> Vec<Value> {
        let [prompt, cached, completion, reasoning] = counted;
        let mut usage = json!({
            "prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion,
            "prompt_tokens_details": { "cached_tokens": cached },
        });
        let mut last = piece(&json!({ "content": "" }), Some(reason));
        if self.kind == "custom" {
            let mut after = piece(&json!({}), None);
            (after["choices"], after["usage"]) = (json!([]), usage);
            return vec![last, after];
        }
        usage["completion_tokens_details"] = json!({ "reasoning_tokens": reasoning });
        usage["prompt_cache_hit_tokens"] = json!(cached);
        usage["prompt_cache_miss_tokens"] = json!(prompt - cached);
        last["usage"] = usage;
        vec![last]
    }

    /// The last request to a model went to where this one is, for whoever pays there.
    fn was_asked(&self, bench: &Bench) {
        let asked = bench.machine.gateway.turns().pop().unwrap();
        let platform = format!("127.0.0.1:{}", bench.machine.gateway.port());
        let (host, bearer) = (asked.host.as_str(), asked.bearer.as_deref());
        match self.service {
            Some((address, key)) => assert_eq!((host, bearer), (address, Some(key))),
            None => assert!(host == platform && ![DEEPSEEK.1, LAB.1].contains(&bearer.unwrap()), "{host} {bearer:?}"),
        }
    }
}

/// Opens the list of the models.
fn opens_the_models(run: &mut Run) {
    go(&mut run.rt, Surface::Models);
    press(&mut run.rt, "models/picker");
}

/// Has the chat work with the model `name` of `kind`.
fn picks_model(run: &mut Run, kind: &str, name: &str) {
    opens_the_models(run);
    let list = format!("models/picker-option-{kind}");
    run.wait("the model", |rt| offers(rt, &list, name).is_some());
    choose(&mut run.rt, &list, name);
    go(&mut run.rt, Surface::Conversation);
}

/// The user types `key` for the provider the application knows.
fn types_the_key(run: &mut Run, key: &str) {
    opens_the_models(run);
    let row = |rt: &Runtime<WindowShell>| {
        ["models/byok-missing", "models/byok-configured"].iter().find_map(|list| offers(rt, list, "deepseek"))
    };
    run.wait("the provider", |rt| row(rt).is_some());
    let row = row(&run.rt).unwrap();
    press(&mut run.rt, &format!("{row}:edit"));
    fill(&mut run.rt, "models/custom-key", key);
    press(&mut run.rt, "models/byok-save");
    run.wait("the key", |rt| {
        element(rt, "models/custom-key").is_none() && offers(rt, "models/byok-configured", "deepseek").is_some()
    });
    press(&mut run.rt, "models/picker");
    go(&mut run.rt, Surface::Conversation);
}

/// The user types `key` for the endpoint of their own, which is there already.
fn types_the_key_of_the_endpoint(run: &mut Run, key: &str) {
    opens_the_models(run);
    let list = "models/custom-enabled";
    run.wait("the endpoint", |rt| offers(rt, list, "Lab").is_some());
    let row = offers(&run.rt, list, "Lab").unwrap();
    press(&mut run.rt, &format!("{row}:edit"));
    fill(&mut run.rt, "models/custom-key", key);
    press(&mut run.rt, "models/custom-save");
    run.wait("the key", |rt| element(rt, "models/custom-save").is_none());
    press(&mut run.rt, "models/picker");
    go(&mut run.rt, Surface::Conversation);
}

/// The user brings both: the key for the provider and the endpoint with its key, which has the model `lab_model`.
fn brings_both(run: &mut Run, lab_model: &str) {
    types_the_key(run, DEEPSEEK.1);
    opens_the_models(run);
    press(&mut run.rt, "models/custom-add");
    let address = format!("https://{}/v1", LAB.0);
    for (field, text) in [("id", "my-lab"), ("name", "Lab"), ("url", &address), ("model", lab_model), ("key", LAB.1)] {
        fill(&mut run.rt, &format!("models/custom-{field}"), text);
    }
    press(&mut run.rt, "models/custom-save");
    run.wait("the endpoint", |rt| offers(rt, "models/picker-option-custom", lab_model).is_some());
    press(&mut run.rt, "models/picker");
    go(&mut run.rt, Surface::Conversation);
}

// ── what an answer took ─────────────────────────────────────────────────────────────────────

/// What stands under the answers of the chat, from the first turn to the last.
fn feet(rt: &Runtime<WindowShell>) -> Vec<(Option<String>, Option<String>)> {
    let keys = rt.elements().into_iter().filter(|info| !info.exiting).filter_map(|info| info.key);
    let feet: Vec<String> =
        keys.filter(|key| key.starts_with("conversation/turn-") && key.ends_with(":foot")).collect();
    let of = |foot: &String| {
        let read = reads(rt, foot).unwrap();
        let took = read.split("  ").find(|word| word.ends_with(" tokens")).map(str::to_owned);
        (took, label_of(rt, &format!("{foot}:kept")))
    };
    feet.iter().map(of).collect()
}

/// The page shows `expected` under its answers, and the figures of the chat are [`IN_ALL`] of it.
fn shows_what_was_reported(run: &mut Run, expected: &[Foot]) {
    let owned = |shown: Option<&str>| shown.map(str::to_owned);
    let expected: Vec<_> = expected.iter().map(|(took, kept)| (owned(*took), owned(*kept))).collect();
    run.wait("the end of every turn", |rt| feet(rt).len() == expected.len());
    assert_eq!(feet(&run.rt), expected);
    press(&mut run.rt, INFO_BUTTON);
    run.wait("the figures", |rt| reads(rt, INFO_FIGURES).is_some_and(|figures| figures.contains("Output usage")));
    let figures = reads(&run.rt, INFO_FIGURES).unwrap();
    assert!(figures.contains(IN_ALL), "{figures}");
    press(&mut run.rt, INFO_BUTTON);
}

/// Asks `question`, has the model say `text` and leave it at that, and stops it.
fn is_stopped(run: &mut Run, question: &str, text: &str) {
    let held = run.bench.machine.gateway.holds_next();
    run.types(question, SEND);
    // The step that reports may come first.
    let is_stoppable = |rt: &Runtime<WindowShell>| node(rt, STOP).is_some();
    run.wait("the turn", is_stoppable);
    held.give(&piece(&json!({ "role": "assistant", "content": text }), None));
    run.wait(text, |rt| shows(rt, text) && is_stoppable(rt));
    press_only(&mut run.rt, STOP);
    let chat = Rc::clone(&run.chat);
    run.wait("the stop", |rt| node(rt, STOP).is_none() && chat.is_idle());
    run.wait("the end of the request to the model", |_| held.hung_up());
}

/// Every way to a model reports in the shape its service has. The page shows those numbers under the answer and for the
/// chat as a whole. A turn that is stopped shows what the step before had reported, and nothing where nothing was. The
/// next start of the application shows the same, and asks no model for it.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn what_a_service_counted_is_what_the_page_shows_whoever_is_asked() {
    among_services("what_a_service_counted_is_what_the_page_shows_whoever_is_asked", |bench| {
        let gateway = &bench.machine.gateway;
        let mut run = Run::start(bench);
        brings_both(&mut run, LAB_MODEL);
        let notes = bench.project().join("notes.txt");
        std::fs::write(&notes, "friday\n").unwrap();
        let mut expected: Vec<Foot> = Vec::new();
        for route in &ROUTES {
            picks_model(&mut run, route.kind, route.model);
            let said = format!("over {}", route.kind);
            let mut answer = vec![
                piece(&json!({ "role": "assistant", "content": null, "reasoning_content": "well" }), None),
                piece(&json!({ "content": said }), None),
            ];
            answer.extend(route.ends("stop", route.whole.counted));
            gateway.answers_next(&answer);
            run.types(&format!("ask {}", route.kind), SEND);
            expected.push(route.whole.shown);
            let (chat, count) = (Rc::clone(&run.chat), expected.len());
            run.wait("the answer", |rt| shows(rt, &said) && chat.is_idle() && feet(rt).len() == count);
            route.was_asked(bench);

            // Its first step looks at a file and is counted, the next one is stopped in the middle.
            let call = json!({ "name": "read", "arguments": json!({ "path": notes }).to_string() });
            let call =
                json!({ "index": 0, "id": format!("call_{}", route.kind), "type": "function", "function": call });
            let mut step = vec![piece(&json!({ "role": "assistant", "content": null, "tool_calls": [call] }), None)];
            step.extend(route.ends("tool_calls", route.begun.counted));
            gateway.answers_next(&step);
            is_stopped(&mut run, &format!("look with {}", route.kind), &format!("half of {}", route.kind));
            route.was_asked(bench);
            expected.push(route.begun.shown);

            is_stopped(&mut run, &format!("again {}", route.kind), &format!("begun by {}", route.kind));
            route.was_asked(bench);
            expected.push((None, None));
        }
        shows_what_was_reported(&mut run, &expected);
        let asked = gateway.calls();
        run.quits();

        let mut run = Run::again(bench);
        run.opens_the_last_chat();
        shows_what_was_reported(&mut run, &expected);
        assert_eq!(gateway.calls(), asked);
        run.quits();
    });
}

// ── a key that is gone ──────────────────────────────────────────────────────────────────────

/// The requests to a model that went to the platform.
fn paid(bench: &Bench) -> usize {
    let calls = bench.machine.gateway.all_calls();
    calls.iter().filter(|call| ![DEEPSEEK.0, LAB.0].contains(&call.host.as_str())).count()
}

/// Asks `question` and has it answered with `answer`.
fn is_answered(run: &mut Run, question: &str, answer: &str) {
    run.bench.machine.gateway.says_next(answer);
    run.types(question, SEND);
    ends_with(run, answer);
}

fn ends_with(run: &mut Run, answer: &str) {
    let chat = Rc::clone(&run.chat);
    run.wait(answer, |rt| shows(rt, answer) && chat.is_idle());
}

/// Sends `text`, of which the user reads why it is not sent. It is still in the composer, and no model was asked.
fn is_kept(run: &mut Run, text: &str) {
    let gateway = &run.bench.machine.gateway;
    let before = gateway.calls();
    let asked = || gateway.all_calls().split_off(before).into_iter().map(|call| call.host).collect::<Vec<_>>();
    run.types(text, SEND);
    run.wait("why it is not sent", |rt| label_of(rt, WINDOW_ERROR_KEY).is_some() || !asked().is_empty());
    assert_eq!((label_of(&run.rt, WINDOW_ERROR_KEY).as_deref(), asked()), (Some(KEY_MISSING), Vec::new()));
    assert_eq!((value(&run.rt, COMPOSER).as_str(), shows(&run.rt, text)), (text, false));
}

/// Sends what [`is_kept`] left in the composer. It is the only thing that was asked since: `last` is where and with
/// which key.
fn goes_out(run: &mut Run, text: &str, last: (&str, &str)) {
    let gateway = &run.bench.machine.gateway;
    let asked = gateway.calls();
    let answer = format!("answer to {text}");
    gateway.says_next(&answer);
    press(&mut run.rt, SEND);
    ends_with(run, &answer);
    let calls = gateway.all_calls().split_off(asked);
    let whose = |call: &ModelCall| (call.host.clone(), call.bearer.clone(), call.texts("user").pop());
    let expected = (last.0.to_owned(), Some(last.1.to_owned()), Some(text.to_owned()));
    assert_eq!(calls.iter().map(whose).collect::<Vec<_>>(), [expected]);
}

/// The user takes their key back on the page, and the other one cannot be read after the next start, for the keychain was
/// replaced say. The chat stays with its model and says that the key is missing. What was typed stays, goes out with
/// the next key, and the platform, which costs money, is never asked instead.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_message_for_a_key_that_is_gone_is_kept_and_never_goes_to_the_platform() {
    among_services("a_message_for_a_key_that_is_gone_is_kept_and_never_goes_to_the_platform", |bench| {
        let mut run = Run::start(bench);
        brings_both(&mut run, LAB_MODEL);
        picks_model(&mut run, "byok", "deepseek-flash");
        is_answered(&mut run, "with my key", "from the provider");
        opens_the_models(&mut run);
        let row = offers(&run.rt, "models/byok-configured", "deepseek").unwrap();
        press(&mut run.rt, &format!("{row}:remove"));
        run.wait("that it is gone", |rt| offers(rt, "models/byok-missing", "deepseek").is_some());
        press(&mut run.rt, "models/picker");
        go(&mut run.rt, Surface::Conversation);
        is_kept(&mut run, "without a key");
        types_the_key(&mut run, "sk-own-0002");
        goes_out(&mut run, "without a key", (DEEPSEEK.0, "sk-own-0002"));

        picks_model(&mut run, "custom", LAB_MODEL);
        is_answered(&mut run, "on my own endpoint", "from the endpoint");
        run.quits();
        let keys = bench.machine.world.root.compose().layout.path(LayoutKey::ByokKeys).to_path_buf();
        assert!(keys.exists());
        std::fs::write(&keys, b"sealed by another keychain").unwrap();

        let mut run = Run::again(bench);
        run.opens_the_last_chat();
        is_kept(&mut run, "after the move");
        std::fs::remove_file(&keys).unwrap();
        types_the_key_of_the_endpoint(&mut run, "sk-lab-0002");
        goes_out(&mut run, "after the move", (LAB.0, "sk-lab-0002"));
        assert_eq!(paid(bench), 0);
        run.quits();
    });
}

/// What ends the key of the line that opens what a service said.
const DETAILS: &str = ":behind";

/// The keys of the notices that say why a turn failed and have what the service said of it behind a line.
fn refusals(rt: &Runtime<WindowShell>) -> Vec<String> {
    let keys = rt.elements().into_iter().filter_map(|info| info.key);
    keys.filter_map(|key| key.strip_suffix(DETAILS).map(str::to_owned)).collect()
}

/// The service of the user takes their key no more. The user reads that, and what the service says of it in the details,
/// their message stays in the chat, and nobody else is asked: with the next key the chat goes on where it was.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_key_that_is_refused_is_told_and_never_goes_to_the_platform() {
    among_services("a_key_that_is_refused_is_told_and_never_goes_to_the_platform", |bench| {
        let gateway = &bench.machine.gateway;
        // As DeepSeek said it (packages/ui-mac/src/renderer/codepuppy-ui/problems-entry.test.ts, a recorded turn) and
        // OpenAI (packages/ai/test/fixtures/recordings/examples/errors/reasons.json).
        let deepseek = json!({ "error": {
            "message": "Authentication Fails, Your api key: ****0001 is invalid",
            "type": "authentication_error", "param": null, "code": "invalid_request_error",
        } });
        let openai = json!({ "error": {
            "message": "Incorrect API key provided: sk-invalid. You can find your API key at \
                        https://platform.openai.com/account/api-keys.",
            "type": "invalid_request_error", "code": "invalid_api_key", "param": null,
        } });
        gateway.refuses(DEEPSEEK.1, 401, deepseek);
        gateway.refuses(LAB.1, 401, openai);
        let mut run = Run::start(bench);
        brings_both(&mut run, LAB_MODEL);
        for (kind, model, (host, key), why) in [
            ("byok", "deepseek-flash", DEEPSEEK, "Authentication Fails"),
            ("custom", LAB_MODEL, LAB, "Incorrect API key provided"),
        ] {
            picks_model(&mut run, kind, model);
            let earlier = refusals(&run.rt);
            let (before, question) = (gateway.calls(), format!("ask {kind}"));
            run.types(&question, SEND);
            let chat = Rc::clone(&run.chat);
            let new = |rt: &Runtime<WindowShell>| refusals(rt).into_iter().find(|notice| !earlier.contains(notice));
            run.wait("that the key is refused", |rt| new(rt).is_some() && node(rt, STOP).is_none() && chat.is_idle());
            let notice = new(&run.rt).unwrap();
            let says = |rt: &Runtime<WindowShell>| reads(rt, &notice).unwrap_or_default();
            let refused = I18nCatalog::new(Locale::EnUs).text(Message::FailureSignIn);
            assert!(says(&run.rt).contains(refused), "{}", says(&run.rt));
            press(&mut run.rt, &format!("{notice}{DETAILS}"));
            assert!(says(&run.rt).contains(why), "{}", says(&run.rt));
            assert!(shows(&run.rt, &question), "the message is still there");
            let asked = gateway.all_calls().split_off(before);
            assert!(!asked.is_empty());
            for call in &asked {
                assert_eq!((call.host.as_str(), call.bearer.as_deref()), (host, Some(key)));
            }

            let next = format!("{key}-next");
            match kind {
                "byok" => types_the_key(&mut run, &next),
                _ => types_the_key_of_the_endpoint(&mut run, &next),
            }
            is_answered(&mut run, &format!("once more {kind}"), &format!("now {kind}"));
            let last = gateway.turns().pop().unwrap();
            assert_eq!((last.host.as_str(), last.bearer.as_deref()), (host, Some(next.as_str())));
            assert!(last.texts("user").contains(&question), "{:?}", last.texts("user"));
        }
        assert_eq!(paid(bench), 0);
        run.quits();
    });
}

// ── real providers ──────────────────────────────────────────────────────────────────────────

/// What a provider is asked for in one chat: an answer, one that takes a tool, and one that is stopped long before it is
/// whole.
const DAYS: &str = "Name the days of the week in English, one on each line, and nothing else.";
const LISTS: &str = "Write 400 numbered lines in plain text. Each one names another animal and says in a full sentence how \
                     it lives. Leave none out, and write nothing else.";
/// A provider hears of a stop within that time. An answer that went on to its end for longer was not stopped.
const CUT_WITHIN: Duration = Duration::from_secs(2);
/// How long one may take, the pause before its first word included (`PATIENCE` of `live/run.ts`).
const PROVIDER_PATIENCE: Duration = Duration::from_secs(180);

/// Who signs in on the computer first ([`Run::start`]), and who does after that and is there when the chats begin. The
/// platform knows both.
const FIRST: &str = "acct_permissions";
const NEXT: &str = "acct_another";

/// Over which way a request for a model came, by where it goes and who pays there. The platform for whoever signed in
/// first is a way of its own, which nobody picks. None where the two do not belong together.
fn way_of(asked: &Asked, port: u16) -> Option<&'static str> {
    let (host, bearer) = (asked.headers.get("host")?.as_str(), asked.bearer.as_deref()?);
    let (platform, account) = (format!("127.0.0.1:{port}"), subject_of(bearer));
    let ways = [
        ("platform", platform.as_str(), account == NEXT),
        ("platform, for the first account", platform.as_str(), account == FIRST),
        ("byok", DEEPSEEK.0, bearer == DEEPSEEK.1),
        ("custom", LAB.0, bearer == LAB.1),
    ];
    ways.into_iter().find(|(_, at, is_theirs)| *at == host && *is_theirs).map(|(way, ..)| way)
}

/// What was sent in `sent`, how much of that the provider had kept, what it wrote and how much of that it only thought. A
/// request that is cut off counts for nothing, as nobody says what it took.
fn sum_of(sent: &[Sent]) -> [u64; 4] {
    let counted = sent.iter().filter(|one| !one.is_cut()).filter_map(|one| one.counted);
    counted.fold([0; 4], |sum, one| std::array::from_fn(|at| sum[at] + one[at]))
}

/// What the page has to say under the answer that took `sent`: how much it used, and how much had been kept.
fn foot_of(sent: &[Sent]) -> (Option<String>, Option<String>) {
    let (words, [prompt, kept, written, _]) = (I18nCatalog::new(Locale::EnUs), sum_of(sent));
    let used = || words.filled(Message::ConversationUsed, &words.compact(prompt - kept + written));
    let percent = || words.filled(Message::ConversationKept, &((kept * 100 + prompt / 2) / prompt).to_string());
    ((prompt + written > 0).then(used), (kept > 0).then(percent))
}

/// A chat as the page shows it: its messages, what stands under the answers, and the figures.
type Shown = (Vec<String>, Vec<(Option<String>, Option<String>)>, String);

/// The messages the page shows, each with the words of all its blocks: nobody knows how a provider divides an answer.
fn messages(rt: &Runtime<WindowShell>) -> Vec<String> {
    let mut messages: Vec<(String, String)> = Vec::new();
    // What folds away as a turn ends is there for a moment longer.
    for info in rt.elements().into_iter().filter(|info| !info.exiting) {
        let (Some(key), Some(text)) = (info.key, info.text) else { continue };
        let of = key.strip_prefix("conversation/item-").and_then(|key| key.split_once(":body"));
        let Some((of, _)) = of.filter(|_| !text.is_empty()) else { continue };
        match messages.last_mut() {
            Some((last, words)) if last == of => *words += &format!("\n{text}"),
            _ => messages.push((of.to_owned(), text)),
        }
    }
    messages.into_iter().map(|(_, words)| words).collect()
}

/// Whether the page shows words after the question that begins with `question`.
fn has_answer(rt: &Runtime<WindowShell>, question: &str) -> bool {
    let said = messages(rt);
    said.iter().position(|text| text.starts_with(question)).is_some_and(|at| at + 1 < said.len())
}

/// Whether the page says that the user stopped a turn.
fn says_it_was_stopped(rt: &Runtime<WindowShell>) -> bool {
    let words = I18nCatalog::new(Locale::EnUs);
    let says = words.text(Message::ConversationTurnStopped);
    rt.elements().into_iter().any(|info| !info.exiting && info.text.is_some_and(|text| text.contains(says)))
}

/// Something the scene waited for did not come. [`Talks::wrong`] says what.
struct Broken;

/// The chats with real providers. A request costs, and one of them may stay without an answer. So what does not hold is
/// kept for the end, a chat that breaks off is left, and the ways after it are gone all the same.
struct Talks<'a> {
    run: Run<'a>,
    live: Arc<Live>,
    /// The first request of the chat that is under way.
    start: usize,
    /// What the record says of the turns of that chat, and of each way.
    turns: Vec<Value>,
    routes: Vec<Value>,
    wrong: Vec<String>,
    /// How much of that was wrong before the turn that is under way.
    before: usize,
    /// What could not be shown this time, and why. That speaks neither for the application nor against it.
    unproven: Vec<String>,
}

impl<'a> Talks<'a> {
    fn on(run: Run<'a>, live: &Arc<Live>, routes: Vec<Value>, [wrong, unproven]: [Vec<String>; 2]) -> Self {
        let (live, start, before) = (Arc::clone(live), live.sent().len(), wrong.len());
        Self { run, live, start, turns: Vec::new(), routes, wrong, before, unproven }
    }

    fn holds(&mut self, what: String, is_so: bool) {
        if !is_so {
            self.wrong.push(what);
        }
    }

    /// What was seen so far. Neither a question nor an answer is in it.
    fn facts(&self) -> Value {
        let named: usize = self.live.tally().values().map(|[_, named]| named).sum();
        json!({ "routes": self.routes, "named": named, "wrong": self.wrong, "unproven": self.unproven })
    }

    /// What the page shows of the answer to `question`, once there is a word of it.
    fn answer_to(&self, question: &str) -> Option<String> {
        messages(&self.run.rt).pop().filter(|_| has_answer(&self.run.rt, question))
    }

    /// Draws until `done`, or until a request of this chat was turned away.
    fn waits(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) -> Result<(), Broken> {
        let (live, start) = (Arc::clone(&self.live), self.start);
        let is_refused = |one: &Sent| one.kept_back.is_some() || one.status.is_some_and(|status| status != 200);
        let is_refused = || live.sent()[start..].iter().any(is_refused);
        if comes(&mut self.run.rt, PROVIDER_PATIENCE, |rt| done(rt) || is_refused()) && !is_refused() {
            return Ok(());
        }
        self.wrong.push(format!("{what} did not come"));
        Err(Broken)
    }

    /// Whether the chat is over with all it asked since `first`, which was something.
    fn rests(&self, first: usize) -> impl Fn() -> bool + use<> {
        let (live, chat) = (Arc::clone(&self.live), Rc::clone(&self.run.chat));
        move || {
            let sent = live.sent().split_off(first);
            !sent.is_empty() && sent.iter().all(|one| one.took_ms.is_some()) && chat.is_idle()
        }
    }

    /// The turn that is over goes into the record: its requests, what the page says under it and, where nothing was wrong
    /// with it, what was `seen`. Where nothing could be, nobody knows how much of the answer the application heard of.
    fn turn(&mut self, way: &str, turn: &str, first: usize, requests: usize, seen: Option<&str>) {
        let sent = self.live.sent().split_off(first);
        // One that was stopped before its first word has nothing under it, and then the last one is of the turn before.
        let foot = feet(&self.run.rt).into_iter().nth(self.turns.len()).unwrap_or_default();
        let counted = foot_of(&sent);
        self.holds(format!("{way}, {turn}: one press is {requests} requests"), sent.len() == requests);
        self.holds(format!("{way}, {turn}: over this way only"), sent.iter().all(|one| one.route == way));
        let is_so = foot == counted || seen.is_none();
        self.holds(format!("{way}, {turn}: the page says {foot:?}, and {counted:?} was counted"), is_so);
        let (told, is_so): (Vec<_>, _) = (sent.iter().map(Sent::told).collect(), self.wrong.len() == self.before);
        let page = json!({ "used": foot.0, "kept": foot.1 });
        let seen = seen.filter(|_| is_so);
        self.turns.push(json!({ "turn": turn, "requests": told, "page": page, "seen": seen }));
        self.before = self.wrong.len();
    }

    fn shown(&mut self) -> Result<Shown, Broken> {
        press(&mut self.run.rt, INFO_BUTTON);
        self.waits("the figures", |rt| reads(rt, INFO_FIGURES).is_some_and(|read| read.contains("Output usage")))?;
        let figures = reads(&self.run.rt, INFO_FIGURES).unwrap();
        press(&mut self.run.rt, INFO_BUTTON);
        // The last line is when somebody had to do with the chat, which is no figure of what was said.
        let (figures, _) = figures.rsplit_once('\n').unwrap();
        Ok((messages(&self.run.rt), feet(&self.run.rt), figures.to_owned()))
    }

    /// A chat of its own over `way`, and how the page shows it in the end. None where it broke off.
    fn talks(&mut self, way: &'static str, model: &str) -> Option<Shown> {
        if self.run.chat.session().is_some() {
            press(&mut self.run.rt, NEW_CHAT_KEY);
        }
        picks_model(&mut self.run, way, model);
        self.run.picks(PermissionTier::Ask);
        self.start = self.live.sent().len();
        let shown = self.asks_for_all(way).ok();
        let turns = std::mem::take(&mut self.turns);
        self.routes.push(json!({ "route": way, "picked": model, "turns": turns }));
        self.before = self.wrong.len();
        self.live.notes(&self.facts());
        if shown.is_none() && node(&self.run.rt, STOP).is_some() {
            press_only(&mut self.run.rt, STOP);
        }
        shown
    }

    /// An answer, one with a tool, and one that is stopped. The figures of the chat are what all of them took, where the
    /// stop came in time: else nobody knows how much of the last one the application heard of.
    fn asks_for_all(&mut self, way: &'static str) -> Result<Shown, Broken> {
        self.is_answered(way)?;
        self.uses_a_tool(way)?;
        if !self.is_stopped(way)? {
            return self.shown();
        }
        let [prompt, kept, written, thought] = sum_of(&self.live.sent()[self.start..]);
        let words = I18nCatalog::new(Locale::EnUs);
        let [input, output] = [prompt - kept, written - thought].map(|amount| words.amount(amount));
        let shown = self.shown()?;
        let is_so = shown.2.contains(&format!("\nInput usage  {input}\nOutput usage  {output}\n"));
        self.holds(format!("{way}: the figures of the chat say {input} and {output}"), is_so);
        Ok(shown)
    }

    fn is_answered(&mut self, way: &'static str) -> Result<(), Broken> {
        let first = self.live.sent().len();
        self.live.expects(way, 1);
        self.run.types(DAYS, SEND);
        let rests = self.rests(first);
        self.waits(&format!("{way}: the answer"), |rt| rests() && feet(rt).len() == 1)?;
        let came = self.came_whole(way, first, DAYS);
        let seen = format!("回答{came}，显示在对话里，下面的用量和服务商报的数一致");
        self.turn(way, "answer", first, 1, Some(&seen));
        Ok(())
    }

    /// The last answer since the request `first` came to its end, and all of it is on the page under `question`. Says how
    /// it came: into how many pieces an answer is divided is up to the provider, and a short one may be a single piece.
    fn came_whole(&mut self, way: &str, first: usize, question: &str) -> &'static str {
        let sent = self.live.sent().split_off(first);
        let pieces = sent.last().filter(|last| last.finished.is_some()).map_or(0, |last| last.pieces);
        self.holds(format!("{way}: an answer to its end"), pieces > 0);
        self.holds(format!("{way}: the provider says what it took"), sent.iter().all(|one| one.counted.is_some()));
        let shown = self.answer_to(question).map(|text| letters(&text));
        let came = sent.last().map(|last| last.letters);
        self.holds(format!("{way}: of {came:?} letters {shown:?} are on the page"), shown == came);
        if pieces > 1 { "分段到达" } else { "由服务商一次发完" }
    }

    fn uses_a_tool(&mut self, way: &'static str) -> Result<(), Broken> {
        let (first, name) = (self.live.sent().len(), format!("over-{way}.txt"));
        let (file, command) = (self.run.bench.project().join(&name), format!("echo ran >> {name}"));
        let asks =
            "Run the shell command between the backticks once, exactly as it is, with the shell tool and no other";
        self.live.expects(way, 2);
        self.run.types(&format!("{asks} tool: `{command}` Then say in one short sentence that it is done."), SEND);
        let rests = self.rests(first);
        let has_card = |rt: &Runtime<WindowShell>| element(rt, &card("allow-once")).is_some();
        self.waits(&format!("{way}: the card"), |rt| has_card(rt) || rests() && feet(rt).len() == 2)?;
        let target = node(&self.run.rt, &card("target"));
        let target = target.and_then(|node| <&ApprovalTarget>::try_from(&node).ok()?.target.clone());
        // What somebody else has this computer do is allowed only where it is what the user asked for, to the letter.
        let (is_asked, is_ours) = (has_card(&self.run.rt), target.as_ref() == Some(&command));
        self.holds(format!("{way}: a card for that command, which did not run yet"), is_ours && !file.exists());
        if is_asked {
            press(&mut self.run.rt, &card(if is_ours { "allow-once" } else { "deny" }));
        }
        let is_denied = is_asked && !is_ours;
        self.waits(&format!("{way}: the end of the turn with a tool"), |rt| {
            !has_card(rt) && rests() && (is_denied || feet(rt).len() == 2)
        })?;
        self.holds(format!("{way}: the command ran once"), lines_of(&file) == 1);
        let went_on: Vec<_> = self.live.sent()[first..].iter().map(|one| one.goes_on).collect();
        self.holds(format!("{way}: the model was told what came of it"), went_on == [false, true]);
        self.came_whole(way, first, asks);
        let seen = "模型要求运行指定的命令，卡片上允许一次后运行了一次，结果交回模型，模型再作回答";
        self.turn(way, "tool", first, 2, Some(seen));
        Ok(())
    }

    /// The press comes as soon as the provider has taken the request and the page shows that the turn runs, whether or not
    /// there is a word of the answer. Returns whether it came in time: a provider that had said all by then was stopped by
    /// nobody, and that is no fault of the application. One that went on for longer is.
    fn is_stopped(&mut self, way: &'static str) -> Result<bool, Broken> {
        let (first, live) = (self.live.sent().len(), Arc::clone(&self.live));
        self.live.expects(way, 1);
        self.run.types(LISTS, SEND);
        let (rests, is_stoppable) = (self.rests(first), |rt: &Runtime<WindowShell>| node(rt, STOP).is_some());
        let is_open = || live.sent().get(first).is_some_and(|one| one.status.is_some());
        self.waits(&format!("{way}: a turn to stop"), |rt| is_open() && is_stoppable(rt) || rests())?;
        // The line that is being written may look another way once there is more of it.
        let had = self.answer_to(LISTS).and_then(|had| Some(had.rsplit_once('\n')?.0.to_owned())).unwrap_or_default();
        let (is_pressed, pressed) = (is_stoppable(&self.run.rt), Instant::now());
        if is_pressed {
            press_only(&mut self.run.rt, STOP);
        }
        self.waits(&format!("{way}: the end of the stopped turn"), |rt| rests() && !is_stoppable(rt))?;
        let one = live.sent().remove(first);
        let took = Duration::from_millis(one.took_ms.unwrap_or_default());
        let is_soon = |finished| if is_pressed { finished < pressed + CUT_WITHIN } else { took < CUT_WITHIN };
        if one.finished.is_some_and(is_soon) {
            self.unproven.push(format!("{way}: the provider had ended before the stop"));
            self.turn(way, "stopped", first, 1, None);
            return Ok(false);
        }
        let after = one.ended.and_then(|ended| ended.checked_duration_since(pressed));
        let was_cut = one.is_cut() && after.is_some();
        self.holds(format!("{way}: the request was cut off after the stop and before its answer ended"), was_cut);
        let is_told = comes(&mut self.run.rt, ENGINE_PATIENCE, says_it_was_stopped);
        self.holds(format!("{way}: the page says that the turn was stopped"), is_told);
        let is_there = had.is_empty() || self.answer_to(LISTS).is_some_and(|has| has.starts_with(&had));
        self.holds(format!("{way}: what had come is still there"), is_there);
        let seen = "发给服务商的请求接通后按了停止，请求随后断开，这时回答还没有发完；对话里写明由用户停止，已显示的部分留着，下面没有用量，没有再发请求";
        self.turn(way, "stopped", first, 1, Some(seen));
        self.turns.last_mut().unwrap()["cutAfterStopSeconds"] = json!(after.map(|after| after.as_secs_f64()));
        Ok(true)
    }

    /// Opens the chat `session` of the last start, which looked like `before` then.
    fn reads_again(&mut self, session: &SessionId, before: &Shown) -> Result<Value, Broken> {
        let row = chat_key(session);
        self.waits("the chat in the list", |rt| element(rt, &row).is_some())?;
        press(&mut self.run.rt, &row);
        let chat = Rc::clone(&self.run.chat);
        let is_it = || chat.session().as_ref() == Some(session) && chat.is_idle();
        self.waits("the chat of the last start", |rt| is_it() && feet(rt).len() == before.1.len())?;
        let after = self.shown()?;
        let same = [after.0 == before.0, after.1 == before.1, after.2 == before.2];
        self.holds(format!("messages, use and figures of a chat are as before: {same:?}"), same == [true; 3]);
        Ok(json!({ "messages": same[0], "used": same[1], "figures": same[2] }))
    }
}

/// The packaged application asks real providers over its three ways, each in a chat of its own. An answer comes to its
/// end, one takes a tool the user allows, one is stopped long before it is whole. One press is one request, or two with a
/// tool, and none is made again, over another way or for the account that was signed in before. What the provider counted
/// is what the page shows, and the next start shows every chat as it was and asks nobody. Of the words of a provider only
/// their number is looked at. Where one had said all before the stop, that shows nothing, which is not green either.
#[test]
#[ignore = "asks real providers (CODEPUPPY_SCENE_LIVE); scripts/native-sdk-probe/live/packaged.ts runs it"]
fn a_real_provider_answers_takes_a_tool_and_is_stopped_over_every_way() {
    among_services("a_real_provider_answers_takes_a_tool_and_is_stopped_over_every_way", |bench| {
        let (live, port) = (Live::told(), bench.machine.gateway.port());
        let hands_on = Arc::clone(&live);
        bench.machine.gateway.serves_beside(move |asked| hands_on.answers(asked, way_of(asked, port)));
        let mut run = Run::start(bench);
        sign_out_by_menu(&mut run.rt);
        go(&mut run.rt, Surface::Account);
        sign_in(&bench.machine.world, &mut run.rt, "account/sign-in", NEXT);
        run.enters();
        brings_both(&mut run, live.picks("custom").unwrap_or(LAB_MODEL));
        let mut talks = Talks::on(run, &live, Vec::new(), [Vec::new(), Vec::new()]);
        let (mut chats, mut expected) = (Vec::new(), BTreeMap::new());
        for way in ROUTES.map(|route| route.kind) {
            let Some(model) = live.picks(way) else { continue };
            let shown = talks.talks(way, model);
            chats.push(shown.map(|shown| (talks.run.chat.session().unwrap(), shown)));
            // Four for the three turns, and one that has the chat named.
            expected.insert(way, [4, 1]);
        }
        let asked = live.tally();
        talks.holds(format!("over each way {expected:?} was asked for, and {asked:?} came"), asked == expected);
        let Talks { run, routes, wrong, unproven, .. } = talks;
        run.quits();

        let mut talks = Talks::on(Run::again(bench), &live, routes, [wrong, unproven]);
        for (at, chat) in chats.iter().enumerate() {
            let Some((session, before)) = chat else { continue };
            talks.routes[at]["again"] = talks.reads_again(session, before).unwrap_or(Value::Null);
        }
        let is_quiet = live.tally() == asked;
        talks.holds(String::from("a chat that is read again asks for nothing, and for no name"), is_quiet);
        let mut facts = talks.facts();
        live.notes(&facts);
        let Talks { run, wrong, unproven, .. } = talks;
        run.quits();
        assert_eq!((live.tally(), wrong), (asked, Vec::new()));
        // By that `packaged.ts` knows a scene that is red only for what it could not show.
        facts["holds"] = json!(true);
        live.notes(&facts);
        assert!(unproven.is_empty(), "not proven: {unproven:?}");
    });
}
