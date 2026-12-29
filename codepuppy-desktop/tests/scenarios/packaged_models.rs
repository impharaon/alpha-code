//! The three ways to a model of the packaged application: over the platform, with a key of the user for a provider it
//! knows, and to an endpoint of the user's own. What a service reports of an answer is what the page shows of it, and a
//! key that is gone or not taken any more costs nothing on the platform (AC-03).
//! `scripts/native-package/verify-scenes.ts --only models` runs this on a candidate.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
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

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;

use candidate::*;
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{Surface, WindowShell};
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use feature_conversation::{COMPOSER, INFO_BUTTON, INFO_FIGURES, SEND, STOP};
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

/// The user brings both: the key for the provider and the endpoint with its key.
fn brings_both(run: &mut Run) {
    types_the_key(run, DEEPSEEK.1);
    opens_the_models(run);
    press(&mut run.rt, "models/custom-add");
    let address = format!("https://{}/v1", LAB.0);
    for (field, text) in [("id", "my-lab"), ("name", "Lab"), ("url", &address), ("model", LAB_MODEL), ("key", LAB.1)] {
        fill(&mut run.rt, &format!("models/custom-{field}"), text);
    }
    press(&mut run.rt, "models/custom-save");
    run.wait("the endpoint", |rt| offers(rt, "models/picker-option-custom", LAB_MODEL).is_some());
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
        brings_both(&mut run);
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
        brings_both(&mut run);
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
        brings_both(&mut run);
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
