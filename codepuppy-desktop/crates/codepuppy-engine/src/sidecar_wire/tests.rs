#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::pipe_frame::CONTROL_ENVELOPE_VERSION;
use codepuppy_extensions::language_service::LanguageState;
use serde_json::{Value, json};

use super::*;
use crate::multiplexer::{MultiplexerLimits, MuxEvent};

mod connectors;
mod documents;
mod execution;
mod hub;
mod listing;
mod packages;

const G1: EngineGeneration = EngineGeneration::new(1);
const G2: EngineGeneration = EngineGeneration::new(2);
const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn mux() -> PipeMultiplexer {
    let mut mux = PipeMultiplexer::new(MultiplexerLimits::DEFAULT).unwrap();
    mux.begin_generation(G1).unwrap();
    mux
}

fn ledger() -> InboundRequestLedger {
    let mut ledger = InboundRequestLedger::new();
    ledger.begin_generation(G1);
    ledger
}

/// The JSON object a control frame carries.
fn body(frame: &PipeFrame) -> Value {
    match frame {
        PipeFrame::ControlJson { payload } => serde_json::from_slice(payload).unwrap(),
        other => panic!("not a control frame: {other:?}"),
    }
}

/// What the sidecar hands its TypeScript parser: the frame without the four envelope members.
fn ts_body(frame: &PipeFrame) -> Value {
    let mut object = body(frame).as_object().cloned().unwrap();
    for member in ["v", "generation", "requestId", "kind"] {
        assert!(object.remove(member).is_some(), "envelope member {member} missing");
    }
    Value::Object(object)
}

/// An inbound control message as the multiplexer delivers it: envelope header plus `members`.
fn inbound(generation: u32, request_id: u64, kind: &str, members: Value) -> InboundControl {
    let mut object = members.as_object().cloned().unwrap_or_default();
    object.insert("v".into(), json!(CONTROL_ENVELOPE_VERSION));
    object.insert("generation".into(), json!(generation));
    object.insert("requestId".into(), json!(request_id));
    object.insert("kind".into(), json!(kind));
    let payload = serde_json::to_vec(&Value::Object(object)).unwrap();
    // Through the real multiplexer, so the fence and header parsing are the production ones.
    let mut receiver = PipeMultiplexer::new(MultiplexerLimits::DEFAULT).unwrap();
    receiver.begin_generation(EngineGeneration::new(u64::from(generation))).unwrap();
    match receiver.accept(PipeFrame::control(payload).unwrap()).as_slice() {
        [MuxEvent::Control(control)] => control.clone(),
        other => panic!("{other:?}"),
    }
}

fn start_input(host_target: HostTarget, fence_required: bool, profile: Option<&str>) -> StartCommandInput {
    StartCommandInput {
        host_target,
        fence_required,
        seatbelt_profile: profile.map(str::to_owned),
        hostname: String::from("127.0.0.1"),
        port: 4096,
        password: Redacted::new(String::from("engine-pass-123")),
        credentials: CredentialsTable::default(),
    }
}

#[test]
fn a_fenced_macos_start_without_a_seatbelt_profile_is_refused() {
    for profile in [None, Some(""), Some("   ")] {
        assert_eq!(
            StartCommand::build(start_input(HostTarget::MacOs, true, profile)).unwrap_err(),
            StartRefusal::SeatbeltProfileMissing,
            "{profile:?}"
        );
    }
    let start = StartCommand::build(start_input(HostTarget::MacOs, true, Some("(version 1)(deny default)"))).unwrap();
    let sent = body(&start.encode(&mut mux()).unwrap());
    assert_eq!((sent["kind"].as_str(), sent["type"].as_str()), (Some("start"), Some("start")));
    assert_eq!(sent["fence"], json!({ "kind": "seatbelt", "profile": "(version 1)(deny default)" }));
    assert!(sent.get("bootstrap").is_none(), "launch documents come only from with_launch");
    assert_eq!(sent["password"], "engine-pass-123");
    assert_eq!(sent["credentials"], json!({}));
}

#[test]
fn windows_launches_under_a_job_object_without_a_seatbelt_profile() {
    let start = StartCommand::build(start_input(HostTarget::Windows, true, None)).unwrap();
    assert_eq!(start.fence(), Some(&ProcessFence::JobObject));
    let sent = body(&start.encode(&mut mux()).unwrap());
    assert!(sent.get("fence").is_none(), "the host applies the Job Object; a non-darwin start carries no fence");
    assert_eq!(
        StartCommand::build(start_input(HostTarget::Windows, true, Some("(version 1)"))).unwrap_err(),
        StartRefusal::SeatbeltProfileOnNonMac
    );
    assert_eq!(
        StartCommand::build(start_input(HostTarget::Linux, true, None)).unwrap_err(),
        StartRefusal::FenceUnavailable,
        "a host with no fence never starts a fenced engine unfenced"
    );
    let unfenced = StartCommand::build(start_input(HostTarget::MacOs, false, None)).unwrap();
    assert!(body(&unfenced.encode(&mut mux()).unwrap()).get("fence").is_none());
}

pub(crate) fn storage(root: &str) -> codepuppy_contracts::layout::EngineStoragePaths {
    let at = |tail: &str| std::path::PathBuf::from(format!("{root}/{tail}"));
    codepuppy_contracts::layout::EngineStoragePaths {
        data_home: at("data"),
        cache_home: at("cache"),
        state_home: at("state"),
        data: at("data/codepuppy/prod/opencode"),
        cache: at("cache/codepuppy/prod/opencode"),
        state: at("state/codepuppy/prod/opencode"),
        database: at("data/codepuppy/prod/opencode/opencode.db"),
        config: at("U/state/engine/engine-global"),
    }
}

pub(crate) fn bootstrap_input() -> BootstrapInput {
    BootstrapInput {
        purpose: codepuppy_contracts::entities::EnginePurpose::Interactive,
        paths: BootstrapPaths {
            user_data: "/u/U".into(),
            global_root: "/u/U/state/global".into(),
            runtime_snapshot: Some("/u/U/state/runtime-snapshot.json".into()),
            user_config: Some("/u/U/config.jsonc".into()),
            initial_directory: "/work/repo".into(),
            engine_storage: storage("/u"),
            standalone_config_directory: "/u/config/opencode".into(),
            ext: Some(ExtPluginPaths {
                plugin: "/app/Resources/ext/plugin.js".into(),
                bundled_manifest: "/app/Resources/ext/manifest.json".into(),
            }),
            office_mcp_manifest: "/app/Resources/office/manifest.json".into(),
        },
        registry_channel: Some(codepuppy_contracts::entities::ReleaseChannel::Stable),
        filewatcher: true,
        platform: PlatformBootstrap {
            credential_file: "/u/U/credentials/platform-token".into(),
            model_proxy_base_url: Some("https://gateway.example.test/v1".into()),
            direct_model_proxy_base_url: Some("http://127.0.0.1:47012".into()),
            route_file: Some("/u/U/credentials/route".into()),
            default_model_override: Some("model-a".into()),
        },
        web_search_kill_switch: false,
        factory_skill_dirs: vec!["/app/Resources/skills".into()],
        policy_account: Some(format!("acct:{HEX}")),
        permission_ask_timeout_ms: Some(300_000),
        egress_proxy_port: Some(47011),
        switches: BootstrapSwitches { ext_verbose: true, ..BootstrapSwitches::default() },
        sidecar_generation: Some(G1),
        model_timeouts: Some(ModelTimeouts { headers_ms: 30_000, chunk_ms: 60_000 }),
        memory_inject_disabled: true,
        launchers: None,
        documents: None,
    }
}

fn launch(fence_runtime: Option<FenceRuntime>) -> EngineLaunch {
    let environment = std::collections::BTreeMap::from([("GOCACHE".to_owned(), "/u/U/cache/go-build".to_owned())]);
    EngineLaunch {
        bootstrap: CodePuppyBootstrap::new(bootstrap_input()).unwrap(),
        package_manager_environment: PackageManagerEnvironment::new(environment).unwrap(),
        connector_ways: ConnectorWays::default(),
        fence_runtime,
    }
}

fn fence_runtime() -> FenceRuntime {
    let proxies =
        std::collections::BTreeMap::from([("HTTPS_PROXY".to_owned(), Redacted::new("http://proxy.corp:3128".into()))]);
    FenceRuntime::new("/app/Resources/native/codepuppy-fence.node", proxies).unwrap()
}

/// What the engine shows the proxy on the way to a connector on this computer.
pub(crate) const PASS: &str = "Bearer bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// The way to such a connector, by its name.
pub(crate) fn connector_ways() -> ConnectorWays {
    let way = ConnectorWay {
        package_id: "written".into(),
        entry_id: "design".into(),
        generation: "1".into(),
        definition_digest: format!("sha256:{HEX}"),
        server_url: Redacted::new("http://localhost:3845/mcp?key=mine".into()),
        proxy_url: "http://127.0.0.1:47011".into(),
        proxy_authorization: Redacted::new(PASS.into()),
    };
    ConnectorWays::from([("design".to_owned(), [way])])
}

/// The body a launched macOS start carries: the `StartCommand` of `sidecar-protocol.ts`.
fn launched_start_golden() -> Value {
    json!({
        "type": "start",
        "hostname": "127.0.0.1",
        "port": 4096,
        "password": "engine-pass-123",
        "fence": {
            "kind": "seatbelt",
            "profile": "(version 1)(deny default)",
            "addonPath": "/app/Resources/native/codepuppy-fence.node",
            "originalProxyEnvironment": { "HTTPS_PROXY": "http://proxy.corp:3128" },
        },
        "bootstrap": {
            "v": 3,
            "purpose": "interactive",
            "paths": {
                "userData": "/u/U",
                "globalRoot": "/u/U/state/global",
                "runtimeSnapshot": "/u/U/state/runtime-snapshot.json",
                "userConfig": "/u/U/config.jsonc",
                "initialDirectory": "/work/repo",
                "database": "/u/data/codepuppy/prod/opencode/opencode.db",
                "engineConfigDirectory": "/u/U/state/engine/engine-global",
                "engineStorage": {
                    "dataHome": "/u/data",
                    "cacheHome": "/u/cache",
                    "stateHome": "/u/state",
                    "data": "/u/data/codepuppy/prod/opencode",
                    "cache": "/u/cache/codepuppy/prod/opencode",
                    "state": "/u/state/codepuppy/prod/opencode",
                    "database": "/u/data/codepuppy/prod/opencode/opencode.db",
                    "config": "/u/U/state/engine/engine-global",
                },
                "standaloneConfigDirectory": "/u/config/opencode",
                "extPlugin": "/app/Resources/ext/plugin.js",
                "extBundledManifest": "/app/Resources/ext/manifest.json",
                "officeMcpManifest": "/app/Resources/office/manifest.json",
            },
            "registryChannel": "stable",
            "engine": { "modelsFetch": false, "filewatcher": true },
            "platform": {
                "credentialRef": "{file:/u/U/credentials/platform-token}",
                "modelProxyBaseURL": "https://gateway.example.test/v1",
                "directModelProxyBaseURL": "http://127.0.0.1:47012",
                "routeRef": "{file:/u/U/credentials/route}",
                "defaultModelOverride": "model-a",
            },
            "webSearch": { "killSwitch": false },
            "skills": { "factoryDirs": ["/app/Resources/skills"] },
            "policy": { "account": format!("acct:{HEX}") },
            "permission": { "askTimeoutMs": 300_000 },
            "network": { "egressProxy": "http://127.0.0.1:47011" },
            "switches": {
                "modelsDisabled": false,
                "identityDisabled": false,
                "behaviorDisabled": false,
                "promptRebrandDisabled": false,
                "automationDisabled": false,
                "readonlyDisabled": false,
                "ecosystemInherit": false,
                "extVerbose": true,
            },
            "sidecarGeneration": 1,
            "modelTimeouts": { "headersMs": 30_000, "chunkMs": 60_000 },
            "memory": { "injectDisabled": true },
            "ownConnectors": { "inUserConfig": true },
        },
        "packageManagerEnvironment": { "GOCACHE": "/u/U/cache/go-build" },
        "credentials": {},
    })
}

#[test]
fn a_launched_start_is_the_sidecar_protocol_start_command() {
    let start = StartCommand::build(start_input(HostTarget::MacOs, true, Some("(version 1)(deny default)")))
        .unwrap()
        .with_launch(launch(Some(fence_runtime())))
        .unwrap();
    let frame = start.encode(&mut mux()).unwrap();
    assert_eq!(body(&frame)["kind"], "start");
    assert_eq!(ts_body(&frame), launched_start_golden());
    assert!(!format!("{start:?}").contains("proxy.corp"), "proxy values may carry credentials");

    // A Windows engine runs in a Job Object the host applies; its start carries no fence.
    let windows =
        StartCommand::build(start_input(HostTarget::Windows, true, None)).unwrap().with_launch(launch(None)).unwrap();
    let sent = ts_body(&windows.encode(&mut mux()).unwrap());
    let mut expected = launched_start_golden();
    expected.as_object_mut().unwrap().remove("fence");
    assert_eq!(sent, expected);
}

/// The engine is told of the ways to the connectors on this computer as it starts, and of all of them again once they
/// are others. The module that sends to them takes both as they come, and the pass is kept out of what the engine prints.
#[test]
fn the_ways_to_the_connectors_on_this_computer_are_as_the_engine_takes_them() {
    let start = StartCommand::build(start_input(HostTarget::MacOs, true, Some("(version 1)(deny default)"))).unwrap();
    let launch = EngineLaunch { connector_ways: connector_ways(), ..launch(Some(fence_runtime())) };
    let start = start.with_launch(launch).unwrap();
    let mut mux = mux();
    let started = ts_body(&start.encode(&mut mux).unwrap());
    let way = json!({
        "packageId": "written", "entryId": "design", "generation": "1", "definitionDigest": format!("sha256:{HEX}"),
        "serverUrl": "http://localhost:3845/mcp?key=mine", "proxyUrl": "http://127.0.0.1:47011",
        "proxyAuthorization": PASS,
    });
    assert_eq!(started["pluginMcpProxies"], json!({ "design": [way] }));
    assert!(!format!("{start:?}").contains(PASS) && !format!("{start:?}").contains("key=mine"));
    assert!(start.secrets().any(|secret| secret.expose_secret() == PASS));

    // A message that does not say what it is the pipe calls by the kind of its frame (`assets/pipe-parent-port.mjs`).
    let mut notice = |revision, ways| {
        let frame = HostNotice::ConnectorWays { revision, ways }.encode(&mut mux).unwrap();
        let mut told = ts_body(&frame);
        assert_eq!(told.get("type"), None);
        told["type"] = body(&frame)["kind"].clone();
        told
    };
    let told = notice(2, connector_ways());
    assert_eq!(told, json!({ "type": "plugin-mcp-proxies", "revision": 2, "bindings": { "design": [way] } }));
    let gone = notice(3, ConnectorWays::new());
    let parsed = parsed_by_the_sidecar(&json!([told, gone]));
    assert_eq!(parsed, [&told, &gone].map(|sent| json!({ "kind": "command", "command": sent })));

    let script = "import { pluginMcpFetch, publishPluginMcpProxies } from '@opencode/util/codepuppy-plugin-mcp'\n\
                  const [started, told, gone] = input\n\
                  const goes = (bindings) => {\n\
                    publishPluginMcpProxies(bindings)\n\
                    return pluginMcpFetch('design', 'http://localhost:3845/mcp?key=mine', fetch) !== fetch\n\
                  }\n\
                  console.log(JSON.stringify([started, told, gone].map(goes)))";
    let went = in_typescript(script, &json!([started["pluginMcpProxies"], told["bindings"], gone["bindings"]]));
    assert_eq!(went, [json!(true), json!(true), json!(false)]);
}

/// What a script of `packages/ext` prints as JSON; it reads `input` as `input`.
fn in_typescript(script: &str, input: &Value) -> Vec<Value> {
    use std::io::Write;
    let bun = std::env::var_os("BUN").unwrap_or_else(|| "bun".into());
    let mut child = std::process::Command::new(bun)
        .args(["-e", &format!("const input = await Bun.stdin.json()\n{script}")])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../packages/ext"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("the published parsers need Bun");
    child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).expect("the parsers' answers")
}

/// Each of `messages` as the sidecar's own parser reads it.
fn parsed_by_the_sidecar(messages: &Value) -> Vec<Value> {
    let script = "import { parseSidecarCommand } from './host/main/sidecar-protocol'\n\
                  console.log(JSON.stringify(input.map(parseSidecarCommand)))";
    in_typescript(script, messages)
}

/// Each message as the parser of that name reads it, `null` where it refuses. The parsers are those of
/// the extension and the sidecar.
fn parsed_by(messages: &[(&str, Value)]) -> Vec<Value> {
    let script = "const modules = ['./host/main/codepuppy-sidecar-messages', './host/main/sidecar-credentials',\n\
                    './host/shared/execution-wire', './host/shared/network-egress-wire',\n\
                    './host/shared/cloud-native-bridge']\n\
                  const parsers = Object.assign({}, ...(await Promise.all(modules.map((name) => import(name)))))\n\
                  console.log(JSON.stringify(input.map(([parser, message]) => parsers[parser](message) ?? null)))";
    in_typescript(script, &json!(messages))
}

#[test]
fn the_published_sidecar_parser_accepts_every_command_the_host_sends() {
    let mut mux = mux();
    let fenced = StartCommand::build(start_input(HostTarget::MacOs, true, Some("(version 1)(deny default)"))).unwrap();
    let fenced = fenced.with_launch(launch(Some(fence_runtime()))).unwrap();
    let mut least = bootstrap_input();
    (least.paths.runtime_snapshot, least.paths.user_config, least.paths.ext) = (None, None, None);
    (least.registry_channel, least.policy_account, least.permission_ask_timeout_ms) = (None, None, None);
    (least.egress_proxy_port, least.sidecar_generation, least.model_timeouts) = (None, None, None);
    let platform = &mut least.platform;
    (platform.model_proxy_base_url, platform.direct_model_proxy_base_url) = (None, None);
    (platform.route_file, platform.default_model_override) = (None, None);
    let least = EngineLaunch { bootstrap: CodePuppyBootstrap::new(least).unwrap(), ..launch(None) };
    let least = StartCommand::build(start_input(HostTarget::Windows, true, None)).unwrap().with_launch(least).unwrap();
    let credential = CredentialRefEntry::new("/u/key", Redacted::new("value".into()), CredentialUse::Inline).unwrap();
    let credentials = CredentialsTable::new(vec![credential]).unwrap();
    let mut sent = json!([
        ts_body(&fenced.encode(&mut mux).unwrap()),
        ts_body(&least.encode(&mut mux).unwrap()),
        ts_body(&HostNotice::Credentials(CredentialsSnapshot { revision: 1, credentials }).encode(&mut mux).unwrap()),
        ts_body(&HostNotice::Stop.encode(&mut mux).unwrap()),
    ]);
    let parsed = parsed_by_the_sidecar(&sent);
    // The parser keeps everything but the kind of the only fence there is.
    sent[0]["fence"].as_object_mut().unwrap().remove("kind");
    let accepted: Vec<_> =
        sent.as_array().unwrap().iter().map(|sent| json!({ "kind": "command", "command": sent })).collect();
    assert_eq!(parsed, accepted);

    sent[1]["bootstrap"]["v"] = json!(4);
    assert_eq!(parsed_by_the_sidecar(&json!([sent[1]]))[0]["kind"], "invalid-start", "the parser does check");
}

#[test]
fn a_launch_must_match_the_planned_fence() {
    let seatbelt = StartCommand::build(start_input(HostTarget::MacOs, true, Some("(version 1)"))).unwrap();
    assert_eq!(seatbelt.with_launch(launch(None)).unwrap_err(), StartRefusal::FenceRuntimeMissing);
    let unfenced = StartCommand::build(start_input(HostTarget::MacOs, false, None)).unwrap();
    assert_eq!(
        unfenced.clone().with_launch(launch(Some(fence_runtime()))).unwrap_err(),
        StartRefusal::FenceRuntimeWithoutSeatbelt
    );
    let job = StartCommand::build(start_input(HostTarget::Windows, true, None)).unwrap();
    assert_eq!(job.with_launch(launch(Some(fence_runtime()))).unwrap_err(), StartRefusal::FenceRuntimeWithoutSeatbelt);
    let sent = ts_body(&unfenced.with_launch(launch(None)).unwrap().encode(&mut mux()).unwrap());
    assert!(sent.get("fence").is_none() && sent["bootstrap"]["v"] == 3);
}

#[test]
fn a_bootstrap_is_refused_where_the_sidecar_would_refuse_it() {
    type Edit = fn(&mut BootstrapInput);
    let cases: [(Edit, &str); 10] = [
        (|input| input.paths.user_data = "relative/U".into(), "paths.userData"),
        (|input| input.paths.engine_storage.cache = "cache".into(), "paths.engineStorage.cache"),
        (|input| input.factory_skill_dirs = vec!["skills".into()], "skills.factoryDirs"),
        (|input| input.platform.credential_file = "/u/{x}".into(), "platform.credentialRef"),
        (
            |input| input.platform.model_proxy_base_url = Some("http://gateway.example.test".into()),
            "platform.modelProxyBaseURL",
        ),
        (
            |input| input.platform.model_proxy_base_url = Some("https://user:pw@gateway.test".into()),
            "platform.modelProxyBaseURL",
        ),
        (
            |input| input.platform.direct_model_proxy_base_url = Some("https://gateway.test/?key=1".into()),
            "platform.directModelProxyBaseURL",
        ),
        (|input| input.policy_account = Some("acct:XYZ".into()), "policy.account"),
        (|input| input.permission_ask_timeout_ms = Some(0), "permission.askTimeoutMs"),
        (|input| input.platform.default_model_override = Some(String::new()), "platform.defaultModelOverride"),
    ];
    for (edit, field) in cases {
        let mut input = bootstrap_input();
        edit(&mut input);
        assert_eq!(CodePuppyBootstrap::new(input).unwrap_err(), WireError::InvalidField(field), "{field}");
    }
    // The in-memory database is accepted and written for both database members.
    let mut input = bootstrap_input();
    input.paths.engine_storage.database = ":memory:".into();
    let encoded = serde_json::to_value(CodePuppyBootstrap::new(input).unwrap()).unwrap();
    assert_eq!(
        (encoded["paths"]["database"].as_str(), encoded["paths"]["engineStorage"]["database"].as_str()),
        (Some(":memory:"), Some(":memory:"))
    );
    let names = std::collections::BTreeMap::from([("GO CACHE".to_owned(), "/x".to_owned())]);
    assert!(PackageManagerEnvironment::new(names).is_err());
    let relative = std::collections::BTreeMap::from([("GOCACHE".to_owned(), "x".to_owned())]);
    assert!(PackageManagerEnvironment::new(relative).is_err());
    assert!(FenceRuntime::new("relative.node", std::collections::BTreeMap::new()).is_err());
}

#[test]
fn a_start_command_never_prints_its_password() {
    let start = StartCommand::build(start_input(HostTarget::Windows, false, None)).unwrap();
    assert!(!format!("{start:?}").contains("engine-pass-123"));
    let bad = StartCommandInput { port: 0, ..start_input(HostTarget::Windows, false, None) };
    assert_eq!(StartCommand::build(bad).unwrap_err(), StartRefusal::InvalidListenAddress);
}

#[test]
fn credentials_travel_as_the_codepuppy_credentials_record() {
    let table = CredentialsTable::new(vec![
        CredentialRefEntry::new("/u/secrets/platform", Redacted::new("tok".into()), CredentialUse::Inline).unwrap(),
        CredentialRefEntry::new(
            "/u/secrets/github",
            Redacted::new("ghp".into()),
            CredentialUse::Connector { server: "github".into() },
        )
        .unwrap(),
    ])
    .unwrap();
    let frame = HostNotice::Credentials(CredentialsSnapshot { revision: 4, credentials: table.clone() })
        .encode(&mut mux())
        .unwrap();
    assert_eq!(body(&frame)["kind"], "credentials.snapshot");
    // The `credentials` push of `sidecar-credentials.ts`, exactly `{ type, revision, credentials }`.
    assert_eq!(
        ts_body(&frame),
        json!({
            "type": "credentials",
            "revision": 4,
            "credentials": {
                "/u/secrets/platform": { "value": "tok", "use": { "kind": "inline" } },
                "/u/secrets/github": { "value": "ghp", "use": { "kind": "connector", "server": "github" } },
            },
        })
    );
    let unordered = HostNotice::Credentials(CredentialsSnapshot { revision: 0, credentials: table });
    assert_eq!(unordered.encode(&mut mux()).unwrap_err(), WireError::InvalidField("credentials revision"));
    assert!(CredentialRefEntry::new("relative/key", Redacted::new("x".into()), CredentialUse::Inline).is_err());
    let duplicate = |key: &str| CredentialRefEntry::new(key, Redacted::new("x".into()), CredentialUse::Inline).unwrap();
    assert!(CredentialsTable::new(vec![duplicate("/a"), duplicate("/a")]).is_err());
}

/// Messages `createHostCodeRequester` (`packages/ext/host/main/host-code-requester.ts`)
/// posted, captured verbatim from a run of the real requester.
const TS_BEGIN: &str = r#"{"type":"host-code.begin","requestId":"577af473-8e98-46f1-b2c1-2324d5de9f4b","packageId":"package:demo","scopeKey":"global","entryId":"plugin:main","directory":"/work/repo","digest":{"kind":"pinned","runtimeDigest":"sha256:abababababababababababababababababababababababababababababababab"}}"#;
const TS_SETTLE_FAILED: &str = r#"{"type":"host-code.settle","requestId":"e500e12f-b93f-4a62-919d-fbff63bbbb3c","attemptId":"att-1","phase":"load-failed","reason":"load-failed","detail":"boom"}"#;
const TS_SETTLE_COMPLETE: &str = r#"{"type":"host-code.settle","requestId":"b9b6cd9b-319d-412a-86c7-d7cef8a4a15b","attemptId":"att-1","phase":"setup-complete"}"#;

/// A host-code message as it travels: the TypeScript message under `message`.
fn host_code_inbound(request_id: u64, kind: &str, message: Value) -> InboundControl {
    inbound(1, request_id, kind, json!({ "message": message }))
}

fn ts(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn host_code_begin_and_settle_echo_the_string_request_id_and_answer_once() {
    let mut mux = mux();
    let mut ledger = ledger();
    let decoded = decode_inbound(&host_code_inbound(7, "host-code.begin", ts(TS_BEGIN))).unwrap();
    let SidecarInbound::HostCodeBegin(request) = &decoded.message else { panic!("{decoded:?}") };
    assert_eq!(request.request_id.as_str(), "577af473-8e98-46f1-b2c1-2324d5de9f4b");
    assert_eq!(request.package_id.as_str(), "package:demo");
    assert_eq!(request.entry_id, "plugin:main");
    assert_eq!(
        request.digest,
        HostCodeDigest::Pinned { runtime_digest: Sha256Digest::parse_hex(&"ab".repeat(32)).unwrap() }
    );

    let ticket = ledger.admit(&decoded).unwrap();
    assert_eq!(ticket.correlation().map(HostCodeRequestId::as_str), Some("577af473-8e98-46f1-b2c1-2324d5de9f4b"));
    assert_eq!(ledger.admit(&decoded).unwrap_err(), LedgerError::DuplicateRequest(7));
    // The requester keys its pending table by the string id: a second open request reusing it
    // under another envelope id is refused.
    let reused = decode_inbound(&host_code_inbound(9, "host-code.begin", ts(TS_BEGIN))).unwrap();
    assert_eq!(ledger.admit(&reused).unwrap_err(), LedgerError::DuplicateCorrelation(9));

    let wrong = HostReply::HostCodeSettle(HostCodeSettleReply { ok: true });
    let wrong_ticket = ReplyTicket {
        generation: G1,
        request_id: 7,
        method: RequestMethod::HostCodeBegin,
        correlation: ticket.correlation.clone(),
    };
    assert_eq!(
        send_reply(&mut mux, &mut ledger, wrong_ticket, &wrong).unwrap_err(),
        WireError::Ledger(LedgerError::MethodMismatch {
            request_id: 7,
            expected: RequestMethod::HostCodeBegin,
            actual: RequestMethod::HostCodeSettle
        })
    );
    let forged = ReplyTicket { generation: G1, request_id: 7, method: RequestMethod::HostCodeBegin, correlation: None };
    let refused = HostReply::HostCodeBegin(HostCodeBeginReply::refused(HostCodeError::Quarantined));
    assert_eq!(
        send_reply(&mut mux, &mut ledger, forged, &refused).unwrap_err(),
        WireError::Ledger(LedgerError::UnknownRequest(7)),
        "a ticket must carry the correlation id the request was admitted with"
    );

    let attempt = HostCodeAttemptId::new("att-1").unwrap();
    let frame =
        send_reply(&mut mux, &mut ledger, ticket, &HostReply::HostCodeBegin(HostCodeBeginReply::admitted(attempt)))
            .unwrap();
    let sent = body(&frame);
    assert_eq!((sent["kind"].as_str(), sent["requestId"].as_u64()), (Some("host-code.begin.reply"), Some(7)));
    // Exactly the `HostCodeBeginReply` `server.ts` posts, which the requester resolves.
    assert_eq!(
        ts_body(&frame),
        json!({ "message": {
            "type": "host-code.begin.reply",
            "requestId": "577af473-8e98-46f1-b2c1-2324d5de9f4b",
            "result": { "ok": true, "attemptId": "att-1" },
        } })
    );
    let replayed = ReplyTicket {
        generation: G1,
        request_id: 7,
        method: RequestMethod::HostCodeBegin,
        correlation: Some(HostCodeRequestId::new("577af473-8e98-46f1-b2c1-2324d5de9f4b").unwrap()),
    };
    assert_eq!(
        send_reply(&mut mux, &mut ledger, replayed, &refused).unwrap_err(),
        WireError::Ledger(LedgerError::UnknownRequest(7)),
        "a request is answered once"
    );

    // A refused begin carries `{ ok: false, code }`.
    let refusal = decode_inbound(&host_code_inbound(10, "host-code.begin", ts(TS_BEGIN))).unwrap();
    let ticket = ledger.admit(&refusal).unwrap();
    let frame = send_reply(&mut mux, &mut ledger, ticket, &refused).unwrap();
    assert_eq!(ts_body(&frame)["message"]["result"], json!({ "ok": false, "code": "quarantined" }));

    let decoded = decode_inbound(&host_code_inbound(8, "host-code.settle", ts(TS_SETTLE_FAILED))).unwrap();
    let SidecarInbound::HostCodeSettle(request) = &decoded.message else { panic!("{decoded:?}") };
    assert_eq!(request.request_id.as_str(), "e500e12f-b93f-4a62-919d-fbff63bbbb3c");
    assert_eq!(request.attempt_id.as_str(), "att-1");
    assert_eq!(
        request.outcome,
        HostCodeOutcome::LoadFailed { reason: HostCodeLoadFailure::LoadFailed, detail: Some("boom".into()) }
    );
    let ticket = ledger.admit(&decoded).unwrap();
    let frame = send_reply(&mut mux, &mut ledger, ticket, &HostReply::HostCodeSettle(HostCodeSettleReply { ok: true }))
        .unwrap();
    assert_eq!(
        ts_body(&frame),
        json!({ "message": {
            "type": "host-code.settle.reply",
            "requestId": "e500e12f-b93f-4a62-919d-fbff63bbbb3c",
            "ok": true,
        } })
    );

    let decoded = decode_inbound(&host_code_inbound(11, "host-code.settle", ts(TS_SETTLE_COMPLETE))).unwrap();
    let SidecarInbound::HostCodeSettle(request) = &decoded.message else { panic!("{decoded:?}") };
    assert_eq!(request.outcome, HostCodeOutcome::SetupComplete);
    let ticket = ledger.admit(&decoded).unwrap();
    let frame =
        send_reply(&mut mux, &mut ledger, ticket, &HostReply::HostCodeSettle(HostCodeSettleReply { ok: false }))
            .unwrap();
    assert_eq!(ts_body(&frame)["message"]["ok"], false);
    assert_eq!(ledger.awaiting(), 0);
}

#[test]
fn a_host_code_failure_detail_is_scrubbed_of_credentials() {
    let mut message = ts(TS_SETTLE_FAILED);
    message["detail"] = json!("boom with Authorization: Bearer abcdefgh");
    let decoded = decode_inbound(&host_code_inbound(8, "host-code.settle", message)).unwrap();
    let SidecarInbound::HostCodeSettle(request) = &decoded.message else { panic!("{decoded:?}") };
    assert_eq!(
        request.outcome,
        HostCodeOutcome::LoadFailed {
            reason: HostCodeLoadFailure::LoadFailed,
            detail: Some("boom with Authorization: [REDACTED]".into())
        }
    );
}

#[test]
fn host_code_messages_must_agree_with_their_envelope() {
    let mut settle_typed = ts(TS_BEGIN);
    settle_typed["type"] = json!("host-code.settle");
    assert_eq!(
        decode_inbound(&host_code_inbound(7, "host-code.begin", settle_typed)).unwrap_err(),
        WireError::TypeMismatch { envelope: "host-code.begin".into(), body: "host-code.settle".into() }
    );
    // The TypeScript message flattened next to the envelope collides with its integer
    // `requestId` and is not a host-code body.
    let mut flat = ts(TS_BEGIN).as_object().cloned().unwrap();
    flat.remove("requestId");
    assert!(matches!(
        decode_inbound(&inbound(1, 7, "host-code.begin", Value::Object(flat))).unwrap_err(),
        WireError::MalformedBody { .. }
    ));
    let mut anonymous = ts(TS_BEGIN);
    anonymous["requestId"] = json!("");
    assert!(matches!(
        decode_inbound(&host_code_inbound(7, "host-code.begin", anonymous)).unwrap_err(),
        WireError::MalformedBody { .. }
    ));
}

#[test]
fn family_two_bodies_must_agree_with_their_envelope() {
    let base = json!({ "directory": "/w" });
    let with = |extra: Value| {
        let mut object = base.as_object().cloned().unwrap();
        object.extend(extra.as_object().cloned().unwrap());
        Value::Object(object)
    };
    let hub = "codepuppy.hub.view.request";
    assert_eq!(
        decode_inbound(&inbound(1, 7, hub, with(json!({ "id": 8 })))).unwrap_err(),
        WireError::IdMismatch { envelope: 7, body: 8 }
    );
    assert_eq!(
        decode_inbound(&inbound(1, 7, hub, with(json!({ "id": 7, "type": "codepuppy.hub.status.request" }))))
            .unwrap_err(),
        WireError::TypeMismatch { envelope: hub.into(), body: "codepuppy.hub.status.request".into() }
    );
    assert!(matches!(
        decode_inbound(&inbound(1, 7, hub, json!({ "id": 7 }))).unwrap_err(),
        WireError::MalformedBody { .. }
    ));
    assert_eq!(
        decode_inbound(&inbound(1, 7, "codepuppy.nope", json!({ "id": 7 }))).unwrap_err(),
        WireError::UnknownKind("codepuppy.nope".into())
    );
}

#[test]
fn a_reply_after_the_generation_moved_on_is_refused_and_nothing_is_sent() {
    let mut mux = mux();
    let mut ledger = ledger();
    let request = decode_inbound(&inbound(
        1,
        3,
        "codepuppy.cloud.access.get",
        json!({ "type": "codepuppy.cloud.access.get", "id": 3 }),
    ))
    .unwrap();
    assert_eq!(request.message, SidecarInbound::CloudAccess);
    let ticket = ledger.admit(&request).unwrap();
    mux.begin_generation(G2).unwrap();
    let reply = HostReply::CloudAccess(CloudAccessReply { state: CloudAccessState::Ready, host: None });
    assert_eq!(
        send_reply(&mut mux, &mut ledger, ticket, &reply).unwrap_err(),
        WireError::Ledger(LedgerError::StaleGeneration { request_id: 3, request: 1, current: 2 })
    );
    assert_eq!(ledger.begin_generation(G2), [(3, RequestMethod::CloudAccess)]);
    let stale = decode_inbound(&inbound(1, 4, "codepuppy.cloud.access.get", json!({ "id": 4 }))).unwrap();
    assert_eq!(
        ledger.admit(&stale).unwrap_err(),
        LedgerError::StaleGeneration { request_id: 4, request: 1, current: 2 }
    );
}

#[test]
fn the_extension_hears_of_a_cloud_task_that_is_back_and_says_whether_its_chat_goes_on() {
    let run = CloudRunReady {
        directory: String::from("/work/repo"),
        session_id: String::from("ses_1"),
        run_id: String::from("job_1"),
        dir: String::from("/work/repo/.codepuppy/runs/job_1"),
        files: vec![String::from("status.json"), String::from("artifacts/report.md")],
    };
    let told = ts_body(&HostNotice::CloudRunReady(run).encode(&mut mux()).unwrap());
    let expected = json!({ "type": "codepuppy.cloud.run-ready", "run": {
        "directory": "/work/repo", "sessionID": "ses_1", "runId": "job_1",
        "dir": "/work/repo/.codepuppy/runs/job_1", "files": ["status.json", "artifacts/report.md"],
    } });
    assert_eq!(told, expected);
    assert_eq!(parsed_by(&[("parseCloudOutbound", told)]), [expected]);

    for (said, status) in [
        ("admitted", CloudRunStanding::Admitted),
        ("missing", CloudRunStanding::Missing),
        ("elsewhere", CloudRunStanding::Elsewhere),
    ] {
        let kind = "codepuppy.cloud.run-admission";
        let answer = json!({ "type": kind, "directory": "/work/repo", "runId": "job_1", "status": said });
        assert_eq!(parsed_by(&[("parseCloudInbound", answer.clone())]), std::slice::from_ref(&answer));
        let heard = decode_inbound(&inbound(1, 7, kind, answer)).unwrap().message;
        let (directory, run_id) = (String::from("/work/repo"), String::from("job_1"));
        assert_eq!(heard, SidecarInbound::CloudRunAdmitted(CloudRunAdmission { directory, run_id, status }));
        assert!(heard.method().is_none(), "nobody waits for a word about it");
    }
}

#[test]
fn native_source_sync_is_answered_with_the_untyped_reply_object() {
    let mut mux = mux();
    let mut ledger = ledger();
    let sync = inbound(
        1,
        12,
        "codepuppy.package.source",
        json!({
            "type": "codepuppy.package.source", "operation": "sync", "id": 12, "directory": "/work/repo",
            "sources": [{ "file": ".opencode/agent/docs.md", "kind": "agent", "entry": "docs", "active": true }],
        }),
    );
    let decoded = decode_inbound(&sync).unwrap();
    let SidecarInbound::PackageSource(request) = &decoded.message else { panic!("{decoded:?}") };
    assert_eq!(request.sources[0].kind, NativeFileKind::Agent);
    let state = NativeFileState {
        file: ".opencode/agent/docs.md".into(),
        kind: NativeFileKind::Agent,
        entry: "docs".into(),
        target: None,
        desired_state: DesiredState::Disabled,
        removed: false,
    };
    let reply = NativeFileSyncReply::Recorded { states: vec![state.clone()] };
    let ticket = ledger.admit(&decoded).unwrap();
    let frame = send_reply(&mut mux, &mut ledger, ticket, &HostReply::PackageSource(reply.clone())).unwrap();
    let sent = body(&frame);
    assert_eq!(sent["kind"], "codepuppy.package.source.reply");
    assert!(sent.get("type").is_none(), "the sync reply body has no type member");
    assert_eq!((sent["id"].as_u64(), sent["ok"].as_bool()), (Some(12), Some(true)));
    assert_eq!(sent["states"][0]["desiredState"], "disabled");

    let reply_body = json!({ "id": 12, "ok": true, "states": [sent["states"][0].clone()] });
    assert_eq!(NativeFileSyncReply::decode(reply_body.to_string().as_bytes()).unwrap(), (12, reply));
    let failed = json!({ "id": 13, "ok": false, "code": "write-failed", "message": "disk full" });
    assert_eq!(
        NativeFileSyncReply::decode(failed.to_string().as_bytes()).unwrap(),
        (13, NativeFileSyncReply::Failed { code: NativeFileSyncFailure::WriteFailed, message: "disk full".into() })
    );
    for bad in [
        json!({ "id": 1, "ok": true }),
        json!({ "id": 1, "ok": false, "code": "write-failed" }),
        json!({ "id": 1, "ok": true, "states": [], "code": "unavailable", "message": "x" }),
        json!({ "id": 1, "ok": true, "states": [], "type": "codepuppy.package.source.reply" }),
    ] {
        assert!(NativeFileSyncReply::decode(bad.to_string().as_bytes()).is_err(), "{bad}");
    }
}

/// Beside the body stands the envelope, whose `kind` names the message and filters nothing. What the
/// engine asked to be told about comes as `filterKind`.
#[test]
fn a_status_request_is_narrowed_by_its_own_filter_and_not_by_the_name_of_its_message() {
    let status = "codepuppy.hub.status.request";
    let asked = |filter: Option<&str>| {
        let mut body = json!({ "type": status, "id": 7, "directory": "/w", "packageId": "package:pdf" });
        if let Some(filter) = filter {
            body["filterKind"] = json!(filter);
        }
        decode_inbound(&inbound(1, 7, status, body)).unwrap().message
    };
    for filter in [None, Some("skill")] {
        let request = HubStatusRequest {
            directory: "/w".into(),
            package_id: Some("package:pdf".into()),
            kind: filter.map(str::to_owned),
        };
        assert_eq!(asked(filter), SidecarInbound::HubStatus(request), "{filter:?}");
    }
}

/// Red where everything a chat asks the cloud counts as something that takes minutes: with all the places for those taken a
/// task could not be ended, for the extension gives that up while it waits for one.
#[test]
fn what_the_cloud_answers_at_once_waits_for_nothing_that_takes_minutes() {
    let limits = include_str!("../../../../../packages/ext/src/cloud-tools.ts");
    let limits = limits.split_once("BRIDGE_TIMEOUT_MS").and_then(|(_, after)| after.split_once("= {")).unwrap().1;
    let limits = limits.split_once('}').unwrap().0;
    let limits: Vec<_> = limits.lines().filter_map(|line| line.trim().trim_end_matches(',').split_once(": ")).collect();
    assert_eq!(limits.len(), 8);
    for (name, limit) in limits {
        let limit: u32 = limit.replace('_', "").parse().unwrap();
        let tool: CloudCallTool = serde_json::from_value(json!(name)).unwrap();
        let call = CloudCallContext {
            directory: "/p".into(),
            session_id: "ses_1".into(),
            agent: "build".into(),
            call_id: "call_1".into(),
            message_id: "msg_1".into(),
        };
        let input = serde_json::from_value(json!({})).unwrap();
        let asked = SidecarInbound::CloudCall(CloudCallRequest { call, tool, input });
        assert_eq!(asked.takes_minutes(), limit > 60_000, "{name}");
    }
}

#[test]
fn write_scope_and_cloud_call_round_trip_through_typed_bodies() {
    let mut mux = mux();
    let mut ledger = ledger();
    let scope = decode_inbound(&inbound(
        1,
        21,
        "codepuppy.write-scope.request",
        json!({ "type": "codepuppy.write-scope.request", "id": 21, "access": "write",
            "targets": [{ "absolute": "/w/out.txt", "directory": "/w" }] }),
    ))
    .unwrap();
    let ticket = ledger.admit(&scope).unwrap();
    let reply = HostReply::WriteScope(WriteScopeReply {
        result: WriteScopeResult::Resolved {
            revision: 3,
            targets: vec![WriteScopeTarget {
                absolute: "/w/out.txt".into(),
                outcome: WriteScopeOutcome::NeedsApproval,
                real_directory: "/w".into(),
                kind: WriteApprovalKind::NewPath,
            }],
        },
    });
    let sent = body(&send_reply(&mut mux, &mut ledger, ticket, &reply).unwrap());
    assert_eq!(sent["result"]["targets"][0]["outcome"], "needs-approval");
    assert_eq!(sent["result"]["targets"][0]["realDirectory"], "/w");

    let call = decode_inbound(&inbound(
        1,
        22,
        "codepuppy.cloud.call",
        json!({ "type": "codepuppy.cloud.call", "id": 22, "tool": "cloud_web_search", "input": { "query": "rust" },
            "call": { "directory": "/w", "sessionID": "ses_1", "agent": "build", "callID": "c1", "messageID": "m1" } }),
    ))
    .unwrap();
    let SidecarInbound::CloudCall(request) = &call.message else { panic!() };
    assert_eq!(request.tool, CloudCallTool::CloudWebSearch);
    assert_eq!(request.input.to_json_text(), r#"{"query":"rust"}"#);
    let about_a_clip = json!({ "source": { "kind": "path", "path": "a.mp4" }, "question": "q" });
    let video = decode_inbound(&inbound(
        1,
        23,
        "codepuppy.cloud.call",
        json!({ "type": "codepuppy.cloud.call", "id": 23, "tool": "cloud_video_understand", "input": about_a_clip,
            "call": { "directory": "/w", "sessionID": "ses_1", "agent": "build", "callID": "c2", "messageID": "m1" } }),
    ))
    .expect("a question about a clip is a cloud call");
    assert!(
        matches!(&video.message, SidecarInbound::CloudCall(request) if request.input.to_json_text().contains("a.mp4"))
    );
    let ticket = ledger.admit(&call).unwrap();
    let mut failure =
        CloudToolFailure::new("account_allowance_exhausted", "no allowance", CloudFailureNext::CloudAccountStatus);
    failure.certainty = Some(CloudCallCertainty::NotRun);
    let sent = body(
        &send_reply(&mut mux, &mut ledger, ticket, &HostReply::CloudCall(CloudCallReply::failed(failure, Some(402))))
            .unwrap(),
    );
    assert_eq!((sent["ok"].as_bool(), sent["status"].as_u64()), (Some(false), Some(402)));
    assert_eq!(sent["failure"]["code"], "account_allowance_exhausted");
    assert_eq!(sent["failure"]["next"], "cloud_account_status");
    assert_eq!(sent["failure"]["certainty"], "not-run");

    // `codepuppy.cloud.call.cancel` decodes with the call's frame id and expects no reply.
    let cancel = decode_inbound(&inbound(
        1,
        22,
        "codepuppy.cloud.call.cancel",
        json!({ "type": "codepuppy.cloud.call.cancel", "id": 22 }),
    ))
    .unwrap();
    assert_eq!(cancel.request_id, 22);
    assert_eq!(cancel.message, SidecarInbound::CloudCallCancelled { request: 22 });
    assert_eq!(cancel.message.method(), None);
    assert_eq!(
        decode_inbound(&inbound(
            1,
            22,
            "codepuppy.cloud.call.cancel",
            json!({ "type": "codepuppy.cloud.call.cancel", "id": 99 }),
        )),
        Err(WireError::IdMismatch { envelope: 22, body: 99 }),
    );
}

#[test]
fn family_one_sidecar_messages_decode_and_fatal_errors_are_scrubbed() {
    let ready = decode_inbound(&inbound(
        1,
        1,
        "ready",
        json!({
            "listenUrl": "http://127.0.0.1:4096",
            "engineVersion": "2.2.6",
            "runtime": { "node": "24.1.0", "program": "/app/node", "build": { "buildId": "native", "sdkMode": "ts" } },
        }),
    ))
    .unwrap();
    let SidecarInbound::Ready(SidecarReady { engine_version, runtime, .. }) = &ready.message else {
        panic!("{ready:?}")
    };
    let build = EngineBuild { build_id: "native".into(), sdk_mode: "ts".into() };
    let said = EngineRuntime { node: "24.1.0".into(), program: "/app/node".into(), build: Some(build) };
    assert_eq!((engine_version.as_str(), runtime), ("2.2.6", &said));
    assert_eq!(ready.message.method(), None);
    let refusals = json!([
        { "packageId": "com.example.notes", "scopeKey": "global", "entryId": "main", "directory": "/work/repo", "code": "policy-denied" },
        { "packageId": "com.example.notes", "code": "a reason of a later engine" },
        7,
    ]);
    let refused = PluginRefusal {
        package_id: PackageId::new("com.example.notes").unwrap(),
        scope_key: "global".into(),
        entry_id: "main".into(),
        directory: "/work/repo".into(),
        code: HostCodeError::PolicyDenied,
    };
    // It is a sign of life whatever it says of the plugins, and whether it says anything of them.
    for (refusals, refused) in [(refusals, vec![refused]), (json!({}), vec![]), (json!(null), vec![])] {
        let said = json!({ "monotonicMs": 10, "activeTurns": 2, "refusals": refusals, "revision": 7 });
        let heartbeat = decode_inbound(&inbound(1, 2, "engine.heartbeat", said)).unwrap().message;
        let expected = EngineHeartbeat { monotonic_ms: 10, active_turns: 2, refusals: refused, revision: Some(7) };
        assert_eq!(heartbeat, SidecarInbound::Heartbeat(expected));
    }
    for list in [json!({}), json!({ "revision": null }), json!({ "revision": -1 }), json!({ "revision": "7" })] {
        let mut said = json!({ "monotonicMs": 10, "activeTurns": 2 });
        said.as_object_mut().unwrap().extend(list.as_object().unwrap().clone());
        let beat = decode_inbound(&inbound(1, 2, "engine.heartbeat", said)).unwrap().message;
        let expected = EngineHeartbeat { monotonic_ms: 10, active_turns: 2, refusals: vec![], revision: None };
        assert_eq!(beat, SidecarInbound::Heartbeat(expected), "{list}");
    }
    let fatal = decode_inbound(&inbound(
        1,
        3,
        "fatal-startup-error",
        json!({ "code": "engine-import", "message": "failed: api_key=sk-abcdefghij" }),
    ))
    .unwrap();
    assert_eq!(
        fatal.message,
        SidecarInbound::FatalStartup(FatalStartupError {
            code: "engine-import".into(),
            message: "failed: api_key=[REDACTED]".into()
        })
    );
    let probe =
        decode_inbound(&inbound(1, 4, "write-probe", json!({ "directory": "/w", "targetPath": "/w/x" }))).unwrap();
    let mut mux = mux();
    let mut ledger = ledger();
    let ticket = ledger.admit(&probe).unwrap();
    let reply = HostReply::WriteProbe(WorkspaceWriteProbeReply { outcome: WriteProbeOutcome::Writable, detail: None });
    let sent = body(&send_reply(&mut mux, &mut ledger, ticket, &reply).unwrap());
    assert_eq!((sent["kind"].as_str(), sent["outcome"].as_str()), (Some("write-probe-result"), Some("writable")));
    assert!(
        decode_inbound(&inbound(1, 5, "write-probe", json!({ "directory": "relative", "targetPath": "x" }))).is_err()
    );
    assert_eq!(ledger.admit(&ready).unwrap_err(), LedgerError::NotARequest);
}

#[test]
fn notices_carry_egress_and_stop_bodies() {
    let mut mux = mux();
    let proxy = |url: &str| EgressProxyEnv::new(Redacted::new(url.to_owned()), vec!["localhost".into()]);
    let egress = proxy("http://me:secret@127.0.0.1:7777").unwrap();
    assert!(!format!("{egress:?}").contains("secret"));
    let sent = body(&HostNotice::EgressProxy(egress).encode(&mut mux).unwrap());
    assert_eq!(sent["proxyUrl"], "http://me:secret@127.0.0.1:7777");
    let none = body(&HostNotice::EgressProxy(EgressProxyEnv::default()).encode(&mut mux).unwrap());
    assert_eq!((none.get("proxyUrl"), &none["bypass"]), (None, &json!([])));
    assert!(proxy("").is_err() && proxy("http://127.0.0.1:7777 x").is_err());
    // `SidecarStopCommand` is exactly `{ type: "stop" }`; the host keeps its own deadline.
    let stop = HostNotice::Stop.encode(&mut mux).unwrap();
    assert_eq!(body(&stop)["kind"], "stop");
    assert_eq!(ts_body(&stop), json!({ "type": "stop" }));
}

#[test]
fn an_unattended_ack_settles_the_one_list_it_names_also_when_a_later_one_was_published() {
    let mut mux = mux();
    let mut ledger = UnattendedLedger::default();
    let ack = |seq, nonce: &str| UnattendedAck { seq, nonce: nonce.into() };
    assert_eq!(ledger.accept_ack(&ack(1, "n1")).unwrap_err(), UnattendedAckError::NothingPublished);
    let session = UnattendedSession { session_id: "ses_1".into(), agent: None, prompt_id: "p1".into() };
    let (live, frame) = ledger.publish(&mut mux, "n1".into(), vec![session.clone()]).unwrap();
    let sent = body(&frame);
    assert_eq!(sent["type"], "codepuppy.unattended.live");
    assert_eq!(sent["sessions"][0], json!({ "sessionID": "ses_1", "promptID": "p1" }));
    let (second, _) = ledger.publish(&mut mux, "n2".into(), vec![session]).unwrap();
    assert_eq!((live.seq, second.seq), (1, 2));

    // The extension answers each list in turn, so the answer to the first may come after the second left.
    assert_eq!(ledger.accept_ack(&ack(1, "n1")), Ok(()));
    assert_eq!(ledger.accept_ack(&ack(1, "n1")).unwrap_err(), UnattendedAckError::Settled { acked: 1 });
    // It says nothing about the second, and a nonce counts for its own list only.
    assert_eq!(ledger.accept_ack(&ack(2, "n1")).unwrap_err(), UnattendedAckError::NonceMismatch);
    let taken = decode_inbound(&inbound(
        1,
        50,
        "codepuppy.unattended.ack",
        json!({ "type": "codepuppy.unattended.ack", "seq": 2, "nonce": "n2" }),
    ))
    .unwrap();
    let SidecarInbound::UnattendedAck(taken) = taken.message else { panic!() };
    assert_eq!(ledger.accept_ack(&taken), Ok(()));
    assert_eq!(ledger.accept_ack(&taken).unwrap_err(), UnattendedAckError::Settled { acked: 2 });
    // Neither one that was never published nor one nobody waits for any more is taken.
    assert_eq!(ledger.accept_ack(&ack(3, "n2")).unwrap_err(), UnattendedAckError::Unknown { acked: 3, newest: 2 });
    assert_eq!(ledger.accept_ack(&ack(0, "")).unwrap_err(), UnattendedAckError::Settled { acked: 0 });
}

#[test]
fn hub_view_and_status_replies_use_the_typescript_shapes() {
    let mut mux = mux();
    let mut ledger = ledger();
    let view = decode_inbound(&inbound(
        1,
        70,
        "codepuppy.hub.view.request",
        json!({ "type": "codepuppy.hub.view.request", "id": 70, "directory": "/w", "sessionID": "ses_9" }),
    ))
    .unwrap();
    let SidecarInbound::HubView(request) = &view.message else { panic!() };
    assert_eq!(request.session_id.as_deref(), Some("ses_9"));
    let ticket = ledger.admit(&view).unwrap();
    let row = HubViewRow {
        id: "catalog:pdf".into(),
        scope: None,
        name: "pdf".into(),
        kind: "skill".into(),
        display_name: "PDF".into(),
        description: "d".into(),
        installed: false,
        enabled: false,
        state: HubStateWord::NotInstalled,
        state_reason: None,
        authorization: "none".into(),
        price_note: None,
        agent_note: None,
    };
    let reply = HostReply::HubView(HubViewReply::View {
        view: HubView { directory: "/w".into(), rows: vec![row], warnings: Vec::new() },
    });
    let sent = body(&send_reply(&mut mux, &mut ledger, ticket, &reply).unwrap());
    let row = &sent["view"]["rows"][0];
    assert_eq!(
        (row["scope"].clone(), row["state"].as_str(), row["displayName"].as_str()),
        (Value::Null, Some("not-installed"), Some("PDF"))
    );

    let status =
        decode_inbound(&inbound(1, 71, "codepuppy.hub.status.request", json!({ "id": 71, "directory": "/w" })))
            .unwrap();
    let ticket = ledger.admit(&status).unwrap();
    let sent = body(
        &send_reply(
            &mut mux,
            &mut ledger,
            ticket,
            &HostReply::HubStatus(HubStatusReply::Failed { error: "unavailable".into() }),
        )
        .unwrap(),
    );
    assert_eq!(
        (sent["type"].as_str(), sent["error"].as_str()),
        (Some("codepuppy.hub.status.reply"), Some("unavailable"))
    );
}

/// `EnginePermission` of `packages/util/src/codepuppy-permission-timing.ts`.
#[test]
fn a_model_step_the_engine_measured_is_taken_by_its_bare_name_and_nothing_beside_it() {
    let kind = "engine.permission.v1";
    let whole = json!({
        "type": kind, "id": 7, "stepId": "msg_1", "durationUs": 0, "cacheResult": "hit", "outcome": "ok",
    });
    let said = |member: &str, value: Value| {
        let mut message = whole.clone();
        message[member] = value;
        decode_permission_step(&inbound(1, 7, kind, message))
    };
    let step =
        |cache, outcome| PermissionStep { request_id: 7, step_id: "msg_1".into(), duration_us: 0, cache, outcome };
    // A member nobody asked for is not kept.
    assert_eq!(said("path", json!("/work/site")), Ok(step(PermissionCache::Hit, PermissionOutcome::Ok)));
    assert_eq!(said("cacheResult", json!("miss")), Ok(step(PermissionCache::Miss, PermissionOutcome::Ok)));
    assert_eq!(said("cacheResult", json!("bypass")), Ok(step(PermissionCache::Bypass, PermissionOutcome::Ok)));
    assert_eq!(said("outcome", json!("cancelled")), Ok(step(PermissionCache::Hit, PermissionOutcome::Cancelled)));
    assert_eq!(said("outcome", json!("failed")), Ok(step(PermissionCache::Hit, PermissionOutcome::Failed)));
    for (member, value) in [
        ("stepId", json!("")),
        ("stepId", json!("/work/site")),
        ("stepId", json!("read the letter")),
        ("stepId", json!("m".repeat(129))),
        ("durationUs", json!(-1)),
        ("durationUs", json!(1.5)),
        ("durationUs", json!(null)),
        ("cacheResult", json!("warm")),
        ("outcome", json!("denied")),
        ("id", json!(8)),
        ("type", json!("engine.heartbeat")),
    ] {
        assert!(said(member, value.clone()).is_err(), "{member} {value}");
    }
    // It is a message of none of the three families.
    let unknown = Err(WireError::UnknownKind(kind.into()));
    assert_eq!(decode_inbound(&inbound(1, 7, kind, whole)), unknown);
}

/// `buildModelSuggestionRequest` of `packages/ext/host/main/codepuppy-sidecar-messages.ts`.
#[test]
fn a_suggested_model_is_judged_by_who_pays_for_it() {
    let asks = |chat: &str, named: &str| {
        let kind = "codepuppy.model.suggestion.request";
        inbound(1, 7, kind, json!({ "type": kind, "id": 7, "chat": chat, "named": named }))
    };
    for (chat, named, counts) in [("lab", "codepuppy", false), ("codepuppy", "lab", false), ("lab", "openai", true)] {
        let reply = answer_model_suggestion(&mut mux(), &asks(chat, named)).unwrap();
        assert_eq!(
            ts_body(&reply),
            json!({ "type": "codepuppy.model.suggestion.reply", "id": 7, "counts": counts }),
            "{chat} {named}"
        );
    }
    assert!(matches!(answer_model_suggestion(&mut mux(), &asks("", "lab")), Err(WireError::MalformedBody { .. })));
}

/// `buildPackageLocationReady` of `packages/ext/host/main/codepuppy-sidecar-messages.ts`.
#[test]
fn a_folder_the_engine_opened_is_said_by_the_engines_name_for_it_and_waits_for_no_answer() {
    let kind = "codepuppy.package.location.ready";
    let said = |payload: Value| decode_inbound(&inbound(1, 7, kind, payload)).map(|taken| taken.message);
    let ready = said(json!({ "type": kind, "directory": "/work/site" })).unwrap();
    assert_eq!(ready, SidecarInbound::FolderReady(FolderReady { directory: "/work/site".into() }));
    assert_eq!(ready.method(), None);
    assert!(said(json!({ "type": kind })).is_err());
    assert!(said(json!({ "type": "ready", "directory": "/work/site" })).is_err());
}

/// `buildPackageLanguageStatus` of the same file.
#[test]
fn how_a_language_service_does_is_said_of_a_package_as_it_was_read_and_waits_for_no_answer() {
    let (kind, digest) = ("codepuppy.package.lsp.status", Sha256Digest::hash_bytes(b"definition"));
    let text = String::from;
    let states = [
        ("enabled", None, LanguageState::On),
        ("dependency-missing", Some("pyright-langserver"), LanguageState::NoProgram(text("pyright-langserver"))),
        ("start-error", Some("exit 1, api_key=abc"), LanguageState::NotStarted(text("exit 1, api_key=[REDACTED]"))),
        ("protocol-error", Some("invalid message"), LanguageState::NotUnderstood(text("invalid message"))),
        ("diagnostics-ready", None, LanguageState::Works),
    ];
    let message = |state: &str, detail: Option<&str>| {
        let mut message = json!({
            "type": kind, "packageId": "acme:py", "entryId": "lsp:py", "sourceName": "py", "treeDigest": digest.to_prefixed(),
            "state": state,
        });
        message.as_object_mut().unwrap().extend(detail.map(|detail| (text("detail"), json!(detail))));
        message
    };
    let sent: Vec<_> = states.iter().map(|(state, detail, _)| message(state, *detail)).collect();
    let read = sent.iter().map(|sent| ("parseCodePuppySidecarInbound", sent.clone())).collect::<Vec<_>>();
    assert_eq!(parsed_by(&read), sent, "the engine says it in no other way");
    for ((.., state), sent) in states.into_iter().zip(sent) {
        let taken = decode_inbound(&inbound(1, 7, kind, sent)).unwrap().message;
        let package = PackageId::new("acme:py").unwrap();
        let report = LanguageReport { package, digest, entry: text("lsp:py"), name: text("py"), state };
        assert_eq!(taken, SidecarInbound::LanguageService(report));
        assert_eq!(taken.method(), None);
    }
    assert!(decode_inbound(&inbound(1, 7, kind, message("asleep", None))).is_err());
}

/// Red where one of them gets no answer or that of another: the tool that asked would wait for as long as its turn. What is
/// not known is never told as leave.
#[test]
fn what_nobody_can_answer_is_told_so_in_the_words_of_its_own_answer_and_a_notice_is_told_nothing() {
    let directory = CanonicalDirectory::new("/work").unwrap();
    let probe = WorkspaceWriteProbe { directory, target_path: String::from("/work/a.txt") };
    let asked = [SidecarInbound::WriteProbe(probe), SidecarInbound::CloudAccess, SidecarInbound::Credentials];
    let answers = asked.each_ref().map(|asked| HostReply::not_served(asked).unwrap());
    assert_eq!(answers.each_ref().map(|answer| Some(answer.method())), asked.each_ref().map(SidecarInbound::method));
    let [HostReply::WriteProbe(probe), HostReply::CloudAccess(cloud), HostReply::Credentials(credentials)] = answers
    else {
        panic!("each in its own words")
    };
    assert_eq!((probe.outcome, cloud.state), (WriteProbeOutcome::Unknown, CloudAccessState::LoggedOut));
    assert_eq!(credentials, CredentialsReply::Unavailable, "not an empty table, which says that there are none");
    let folder = FolderReady { directory: String::from("/work") };
    for told in [
        SidecarInbound::CredentialsUnavailable,
        SidecarInbound::FolderReady(folder),
        SidecarInbound::CloudCallCancelled { request: 3 },
    ] {
        assert_eq!((HostReply::not_served(&told), told.method()), (None, None), "{told:?}");
    }
}
