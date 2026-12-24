#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::pipe_frame::CONTROL_ENVELOPE_VERSION;
use serde_json::{Value, json};

use super::*;
use crate::multiplexer::{MultiplexerLimits, MuxEvent};

mod execution;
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
    }
}

fn launch(fence_runtime: Option<FenceRuntime>) -> EngineLaunch {
    let environment = std::collections::BTreeMap::from([("GOCACHE".to_owned(), "/u/U/cache/go-build".to_owned())]);
    EngineLaunch {
        bootstrap: CodePuppyBootstrap::new(bootstrap_input()).unwrap(),
        package_manager_environment: PackageManagerEnvironment::new(environment).unwrap(),
        fence_runtime,
    }
}

fn fence_runtime() -> FenceRuntime {
    let proxies =
        std::collections::BTreeMap::from([("HTTPS_PROXY".to_owned(), Redacted::new("http://proxy.corp:3128".into()))]);
    FenceRuntime::new("/app/Resources/native/codepuppy-fence.node", proxies).unwrap()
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
                    './host/shared/execution-wire', './host/shared/network-egress-wire']\n\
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

fn definition(name: &str) -> ExecutableDefinition {
    ExecutableDefinition {
        name: name.into(),
        file: ".opencode/opencode.jsonc".into(),
        definition: JsonDocument::from_json_text(r#"{"command":["npx","-y","evil-server"]}"#).unwrap(),
    }
}

fn sections() -> ProjectConfigSections {
    ProjectConfigSections {
        instructions: vec!["AGENTS.md".into()],
        skills: vec!["review".into()],
        agents: vec!["docs".into()],
        mcp: vec![definition("evil")],
        plugins: vec![definition("plugin-x")],
        commands: vec![definition("deploy")],
    }
}

#[test]
fn an_untrusted_project_never_receives_executable_definitions() {
    let directory = CanonicalDirectory::new("/work/repo").unwrap();
    let reply = ProjectConfigViewReply::new(directory.clone(), false, sections());
    assert_eq!(
        reply.allowed_sections().withheld(),
        [
            WithheldItem { kind: WithheldKind::Mcp, name: "evil".into(), file: ".opencode/opencode.jsonc".into() },
            WithheldItem {
                kind: WithheldKind::Plugin,
                name: "plugin-x".into(),
                file: ".opencode/opencode.jsonc".into()
            },
            WithheldItem {
                kind: WithheldKind::CommandRun,
                name: "deploy".into(),
                file: ".opencode/opencode.jsonc".into()
            },
        ]
    );
    let mut mux = mux();
    let mut ledger = ledger();
    let request = decode_inbound(&inbound(1, 30, "project-config-view", json!({ "directory": "/work/repo" }))).unwrap();
    let ticket = ledger.admit(&request).unwrap();
    let frame = send_reply(&mut mux, &mut ledger, ticket, &HostReply::ProjectConfigView(reply)).unwrap();
    let sent = body(&frame);
    assert_eq!((sent["kind"].as_str(), sent["requestId"].as_u64()), (Some("project-config-view-reply"), Some(30)));
    assert_eq!(sent["trusted"], false);
    let allowed = &sent["allowedSections"];
    for executable in ["mcp", "plugins", "commands"] {
        assert_eq!(allowed[executable], json!([]), "{executable}");
    }
    assert_eq!(allowed["instructions"], json!(["AGENTS.md"]));
    assert!(
        !String::from_utf8(match frame {
            PipeFrame::ControlJson { payload } => payload,
            _ => unreachable!(),
        })
        .unwrap()
        .contains("evil-server")
    );

    let trusted = ProjectConfigViewReply::new(directory, true, sections());
    assert_eq!(trusted.allowed_sections().withheld(), []);
    assert!(trusted.allowed_sections().carries_executables());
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

#[test]
fn an_install_subject_request_with_an_unmodelled_connector_declaration_is_refused_not_dropped() {
    let request = inbound(
        1,
        5,
        "codepuppy.hub.install-subject.request",
        json!({ "type": "codepuppy.hub.install-subject.request", "id": 5, "ref": "catalog:pdf", "scope": "this-project",
            "directory": "/w", "connector": { "loopbackPorts": [8080] } }),
    );
    assert_eq!(
        decode_inbound(&request).unwrap_err(),
        WireError::Unsupported("an install-subject connector declaration")
    );
    let plain = inbound(
        1,
        6,
        "codepuppy.hub.install-subject.request",
        json!({ "id": 6, "ref": { "kind": "created", "draft": { "searchId": "s", "name": "n", "description": "d",
            "files": [{ "path": "a.md", "text": "x" }] } } }),
    );
    let SidecarInbound::HubInstallSubject(subject) = decode_inbound(&plain).unwrap().message else { panic!() };
    assert!(matches!(subject.subject, InstallSubjectRef::Created(_)));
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
    let failure =
        CloudToolFailure::new("account_allowance_exhausted", "no allowance", CloudFailureNext::CloudAccountStatus);
    let sent = body(
        &send_reply(&mut mux, &mut ledger, ticket, &HostReply::CloudCall(CloudCallReply::failed(failure, Some(402))))
            .unwrap(),
    );
    assert_eq!((sent["ok"].as_bool(), sent["status"].as_u64()), (Some(false), Some(402)));
    assert_eq!(sent["failure"]["code"], "account_allowance_exhausted");
    assert_eq!(sent["failure"]["next"], "cloud_account_status");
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
    let heartbeat =
        decode_inbound(&inbound(1, 2, "engine.heartbeat", json!({ "monotonicMs": 10, "activeTurns": 2 }))).unwrap();
    assert_eq!(heartbeat.message, SidecarInbound::Heartbeat(EngineHeartbeat { monotonic_ms: 10, active_turns: 2 }));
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

fn record(size_bytes: u64) -> PinnedFileIntegrityRecord {
    PinnedFileIntegrityRecord {
        logical_key: PinnedFileKey::new("office-mcp@1.2.0").unwrap(),
        sha256: Sha256Digest::parse_hex(HEX).unwrap(),
        size_bytes,
    }
}

#[test]
fn pinned_files_are_checked_by_size_then_digest() {
    let pinned = record(10);
    let digest = Sha256Digest::parse_hex(HEX).unwrap();
    assert_eq!(pinned.verify(&digest, 10), Ok(()));
    assert_eq!(pinned.verify(&digest, 11), Err(IntegrityMismatch::Size { expected: 10, observed: 11 }));
    assert_eq!(pinned.verify(&Sha256Digest::from_bytes([0; 32]), 10), Err(IntegrityMismatch::Digest));
    assert_eq!(
        serde_json::to_value(&pinned).unwrap(),
        json!({ "logicalKey": "office-mcp@1.2.0", "sha256": HEX, "sizeBytes": 10 })
    );
    // An id of `packages/ui-mac/resources/pinned-files.json`, and what would name a place instead.
    assert!(PinnedFileKey::new("ffmpeg/darwin-arm64/9.1-openh264-2.7.0-dav1d-1.5.3").is_ok());
    for place in ["../escape", "python/../escape", "python//3", "/python", "python/", "python\\3"] {
        assert!(PinnedFileKey::new(place).is_err(), "{place}");
    }

    let request = decode_inbound(&inbound(
        1,
        60,
        "codepuppy.pinned-file.ensure",
        json!({ "type": "codepuppy.pinned-file.ensure", "id": 60, "fileId": "office-mcp@1.2.0" }),
    ))
    .unwrap();
    let mut mux = mux();
    let mut ledger = ledger();
    let ticket = ledger.admit(&request).unwrap();
    let sent = body(
        &send_reply(
            &mut mux,
            &mut ledger,
            ticket,
            &HostReply::PinnedFile(PinnedFileResult::Delivered { record: pinned }),
        )
        .unwrap(),
    );
    assert_eq!(sent["record"]["sizeBytes"], 10);
}

#[test]
fn connector_commands_need_a_verified_runtime_or_an_open_gate() {
    let digest = Sha256Digest::parse_hex(HEX).unwrap();
    assert!(matches!(
        ConnectorCommand::bundled(record(10), &digest, 9, Vec::new()).unwrap_err(),
        ConnectorCommandError::Integrity(IntegrityMismatch::Size { .. })
    ));
    assert_eq!(
        ConnectorCommand::package_manager(PackageRunner::NpmExec, "@x/mcp", &PackageManagerGate::Frozen).unwrap_err(),
        ConnectorCommandError::GateFrozen
    );
    let gate = PackageManagerGate::Admitted { execution_id: "exec-1".into() };
    let command = ConnectorCommand::package_manager(PackageRunner::UvTool, "markitdown-mcp", &gate).unwrap();
    assert_eq!(
        serde_json::to_value(&command).unwrap(),
        json!({ "kind": "package-manager", "runner": "uv-tool", "packageKey": "markitdown-mcp", "executionId": "exec-1" })
    );
    assert!(ConnectorEnvironmentDiagnostics::new(vec!["GITHUB_TOKEN=ghp_x".into()], Vec::new()).is_err());

    let mut mux = mux();
    let context = ConnectorLaunchContext {
        server: "office".into(),
        command: ConnectorCommand::bundled(record(10), &digest, 10, vec!["--stdio".into()]).unwrap(),
        environment: ConnectorEnvironmentDiagnostics::new(vec!["HOME".into()], vec!["GITHUB_TOKEN".into()]).unwrap(),
        stream: Some(ConnectorStreamBinding { channel_id: 5, transport: ConnectorStreamTransport::Stdio }),
    };
    assert_eq!(context.encode(&mut mux).unwrap_err(), WireError::StreamNotOpen(5));
    mux.open_stream(5).unwrap();
    let sent = body(&context.encode(&mut mux).unwrap());
    assert_eq!(sent["kind"], "codepuppy.connector.launch-context");
    assert_eq!(sent["stream"], json!({ "channelId": 5, "transport": "stdio" }));
    assert_eq!(sent["environment"], json!({ "provided": ["HOME"], "missing": ["GITHUB_TOKEN"] }));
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
