//! The start of a connector and the files of the host, by the samples the parsers of the sidecar read too
//! (`packages/ext/src/connector-launch-wire.test.ts`).

use std::collections::BTreeMap;
use std::path::Path;

use codepuppy_extensions::start::{Fetched, Obstacle, StartState};
use codepuppy_platform::EgressOutcome;
use codepuppy_platform::addon_runners::AddonRunners;

use super::*;

fn samples() -> Value {
    serde_json::from_str(include_str!("../../../testdata/connector-launch.json")).unwrap()
}

fn sample(way: &str, name: &str) -> Value {
    let sample = samples()[way][name].clone();
    assert!(sample.is_object(), "{way} {name}");
    sample
}

/// Decodes what the engine says, under the envelope the pipe gives it.
fn said(name: &str) -> Result<DecodedInbound, WireError> {
    said_as(sample("toHost", name))
}

fn said_as(message: Value) -> Result<DecodedInbound, WireError> {
    let id = message["id"].as_u64().unwrap_or(99);
    decode_inbound(&inbound(1, id, message["type"].as_str().unwrap(), message.clone()))
}

fn identity() -> LaunchIdentity {
    serde_json::from_value(samples()["toHost"]["end-egress"]["identity"].clone()).unwrap()
}

fn key(name: &str) -> PinnedFileKey {
    PinnedFileKey::new(name).unwrap()
}

fn texts<const N: usize>(of: [(&str, &str); N]) -> BTreeMap<String, String> {
    of.map(|(name, value)| (name.to_owned(), value.to_owned())).into()
}

fn launchers() -> LauncherEnvironment {
    let own = "/app/engine/connector-launchers";
    let paths = LauncherPaths {
        uv: format!("{own}/uv/uv"),
        uvx: format!("{own}/uv/uvx"),
        node: "/app/engine/node/bin/node".into(),
        npm_cli: format!("{own}/node/lib/node_modules/npm/bin/npm-cli.js"),
        npx_cli: format!("{own}/node/lib/node_modules/npm/bin/npx-cli.js"),
        runtime_root: "/u/U/runtimes/connector-runtime".into(),
    };
    LauncherEnvironment::new(
        LauncherPlatform::MacOsArm64,
        HEX,
        &paths,
        key("python/darwin-arm64/3.12.16-20261124"),
        PackageManagerEnvironment::new(texts([("UV_CACHE_DIR", "/u/U/cache/uv")])).unwrap(),
        texts([("UV_PYTHON", "3.12.16"), ("XDG_STATE_HOME", "/u/.local/state")]),
        texts([("video", "/u/U/runtimes/connector-runtime/first-party-cache/video")]),
    )
    .unwrap()
}

fn documents() -> DocumentBootstrap {
    let office = PinnedArchive {
        id: key("libreoffice/darwin-arm64/26.8.3"),
        family: "libreoffice",
        target: LauncherPlatform::MacOsArm64,
        version: "26.8.3".into(),
        origin_url: "https://download.example.test/LibreOffice.dmg".into(),
        sha256: HEX.into(),
        bytes: 299_927_705,
        provenance_url: "https://download.example.test/".into(),
    };
    DocumentBootstrap::new(
        Path::new("/app/engine/office-runtime/bin/python3"),
        Path::new("/app/engine/document-assets"),
        Path::new("/app/engine/document-runtime"),
        Path::new("/u/U/runtimes/document-runtime"),
        vec![office],
    )
    .unwrap()
}

#[test]
fn an_engine_is_told_where_its_launchers_and_document_tools_are() {
    let input = BootstrapInput { launchers: Some(launchers()), documents: Some(documents()), ..bootstrap_input() };
    let told = serde_json::to_value(CodePuppyBootstrap::new(input).unwrap()).unwrap();
    assert_eq!(told["launchers"], samples()["launchers"]);
    assert_eq!(told["documents"], samples()["documents"]);
}

#[test]
fn the_installation_an_extension_declares_gets_the_programs_of_the_connectors_and_a_folder_of_its_own() {
    let own = "/app/engine/connector-launchers";
    let expected = AddonRunners {
        uvx: format!("{own}/uv/uvx").into(),
        node: "/app/engine/node/bin/node".into(),
        npx_cli: format!("{own}/node/lib/node_modules/npm/bin/npx-cli.js").into(),
        python: Some("3.12.16".into()),
        own: "/u/U/addons".into(),
    };
    assert_eq!(launchers().for_addons(Path::new("/u/U/addons")), expected);
}

#[test]
fn what_a_starting_connector_says_is_taken_and_nothing_of_another_engine() {
    let asked = |name: &str| match said(name).unwrap().message {
        SidecarInbound::ConnectorLaunch(request) => request,
        other => panic!("{other:?}"),
    };
    assert_eq!(asked("resolve-assets"), ConnectorLaunchRequest::ResolveAssets);
    assert_eq!(asked("runtime-dependencies"), ConnectorLaunchRequest::RuntimeDependencies { identity: identity() });
    assert_eq!(asked("begin-egress"), ConnectorLaunchRequest::BeginEgress { identity: identity() });
    assert_eq!(asked("cua-host-grant"), ConnectorLaunchRequest::CuaHostGrant { identity: identity() });
    let app = ConnectorApp { bundle_id: "com.figma.Desktop".into() };
    assert_eq!(asked("app-endpoints"), ConnectorLaunchRequest::AppEndpoints { identity: identity(), app });
    let container = asked("container-start");
    let ConnectorLaunchRequest::ContainerStart { start, asked: true, .. } = &container else { panic!() };
    assert_eq!((start.args.as_slice(), start.environment.len()), (&["--local-timezone".to_owned()][..], 1));
    assert!(!format!("{container:?}").contains("secret-value"));
    // Red where an image or a file that is on its way for minutes counts as one of the others, which an engine gives up
    // within seconds.
    let in_minutes = |name: &str| said(name).unwrap().message.takes_minutes();
    assert!(in_minutes("container-start") && in_minutes("ensure-file"));
    let others = ["resolve-assets", "runtime-dependencies", "begin-egress", "cua-host-grant", "app-endpoints"];
    assert!(!others.into_iter().any(in_minutes));

    for (name, held) in [
        ("end-egress", LaunchHolding::Egress),
        ("container-release", LaunchHolding::Container),
        ("cua-host-revoke", LaunchHolding::ComputerHost),
    ] {
        let ended = SidecarInbound::LaunchEnded { holding: held, identity: identity() };
        assert_eq!(said(name).unwrap().message, ended);
    }
    let stands = |name: &str| match said(name).unwrap().message {
        SidecarInbound::LaunchChanged(snapshot) => (snapshot.sequence, snapshot.state),
        other => panic!("{other:?}"),
    };
    let progress = PreparationProgress::Bytes { completed: 5, total: Some(10) };
    let preparing = ConnectorLaunchState::Preparing { stage: PreparationStage::Python, progress };
    assert_eq!(stands("preparing"), (1, preparing));
    assert_eq!(stands("connected"), (2, ConnectorLaunchState::Connected));
    let (3, ConnectorLaunchState::Failed { failure, diagnostic }) = stands("failed") else { panic!() };
    assert_eq!(failure, ConnectorLaunchFailure::Egress { host: "registry.npmjs.org".into(), port: 443 });
    // Where the host looks for what the engine wrote down of that start.
    assert_eq!(identity().transcript(Path::new("/u/U/runtimes/connector-runtime")), Path::new(&diagnostic));
    let start = |name: &str| match said(name).unwrap().message {
        SidecarInbound::LaunchChanged(snapshot) => snapshot.start(),
        other => panic!("{other:?}"),
    };
    let out = Obstacle::NotLetOut { host: "registry.npmjs.org".into(), port: 443 };
    let states = [StartState::Preparing(Some(Fetched::Bytes(5, Some(10)))), StartState::Connected];
    assert_eq!(["preparing", "connected"].map(|name| start(name).state), states);
    assert_eq!((start("failed").of, start("failed").state), (identity().start(), StartState::Stopped(out)));

    for name in samples()["toHost"].as_object().unwrap().keys() {
        let mut other = sample("toHost", name);
        match name.as_str() {
            "preparing" | "connected" | "failed" => other["snapshot"]["sidecarGeneration"] = json!("2"),
            _ => other["sidecarGeneration"] = json!("2"),
        }
        assert!(said_as(other).is_err(), "{name} of another engine");
    }
    let mut nowhere = sample("toHost", "begin-egress");
    nowhere["request"]["identity"]["directory"] = json!("repo");
    assert!(said_as(nowhere).is_err(), "a folder that is no place");
}

/// The words are those of `packages/util/src/codepuppy-connector-launch.ts`.
#[test]
fn whatever_stops_a_connector_is_an_obstacle_of_its_own() {
    let state = |state: Value| {
        let mut changed = sample("toHost", "connected");
        changed["snapshot"]["state"] = state;
        match said_as(changed).unwrap().message {
            SidecarInbound::LaunchChanged(snapshot) => snapshot.start().state,
            other => panic!("{other:?}"),
        }
    };
    for (failure, obstacle) in [
        (json!({ "kind": "download", "detail": "HTTP 502" }), Obstacle::NotDownloaded("HTTP 502".into())),
        (json!({ "kind": "secret", "fields": ["TOKEN"] }), Obstacle::KeysMissing(vec!["TOKEN".into()])),
        (json!({ "kind": "auth", "service": "notes" }), Obstacle::SignIn("notes".into())),
        (json!({ "kind": "workspace", "reason": "missing" }), Obstacle::FolderMissing),
        (json!({ "kind": "workspace", "reason": "not-git" }), Obstacle::FolderNoRepository),
        (json!({ "kind": "dependency", "program": "uvx" }), Obstacle::ProgramMissing("uvx".into())),
        (json!({ "kind": "docker", "state": "not-installed" }), Obstacle::DockerMissing),
        (json!({ "kind": "docker", "state": "not-running" }), Obstacle::DockerStopped),
        (json!({ "kind": "unknown", "detail": "exit 3" }), Obstacle::Unknown("exit 3".into())),
    ] {
        let told = state(json!({ "phase": "failed", "failure": failure, "diagnostic": "one" }));
        assert_eq!(told, StartState::Stopped(obstacle));
    }
    let preparing = |progress: Value| state(json!({ "phase": "preparing", "stage": "packages", "progress": progress }));
    let packages = json!({ "unit": "packages", "completed": 3 });
    assert_eq!(preparing(packages), StartState::Preparing(Some(Fetched::Packages(3, None))));
    let words = json!({ "unit": "activity", "detail": "Resolving packages" });
    assert_eq!(preparing(words), StartState::Preparing(None));
    let others = [state(json!({ "phase": "connecting" })), state(json!({ "phase": "disabled" }))];
    assert_eq!(others, [StartState::Connecting, StartState::Over]);
}

/// Admits what the engine says under `asked` and gives what it is handed as the answer.
fn answered(asked: &str, reply: &HostReply) -> Value {
    let (mut mux, mut ledger) = (mux(), ledger());
    let ticket = ledger.admit(&said(asked).unwrap()).unwrap();
    ts_body(&send_reply(&mut mux, &mut ledger, ticket, reply).unwrap())
}

#[test]
fn a_starting_connector_is_answered_in_the_words_of_the_sidecar() {
    let answer = |asked: &str, reply| answered(asked, &HostReply::ConnectorLaunch(reply));
    let expected = |name: &str| sample("toEngine", name);
    let assets = ConnectorLaunchReply::Assets(Box::new(launchers()));
    assert_eq!(answer("resolve-assets", assets), expected("assets"));
    let facts = RuntimeDependencies {
        runtime_dep: vec!["git".into(), "jq".into()],
        executables: texts([("git", "/usr/bin/git")]),
        missing: vec!["jq".into()],
    };
    assert_eq!(answer("runtime-dependencies", ConnectorLaunchReply::Dependencies(facts)), expected("dependencies"));
    let way_out = ConnectorWayOut::through(47011, &Redacted::new("t".repeat(8)));
    assert!(!format!("{way_out:?}").contains("tttt"));
    assert_eq!(answer("begin-egress", ConnectorLaunchReply::WayOut(way_out)), expected("way-out"));
    let endpoints = AppEndpoints { loopback_ports: vec![3845], unix_sockets: vec!["/tmp/figma.sock".into()] };
    assert_eq!(answer("app-endpoints", ConnectorLaunchReply::AppEndpoints(endpoints)), expected("endpoints"));
    let started = ContainerStarted { key: "docker.io/mcp/time".into() };
    let container = ConnectorLaunchReply::Container { started, channel_id: 3 };
    assert_eq!(answer("container-start", container), expected("container"));
    let grant =
        |token: &str| ComputerHostGrant::on_socket(Path::new("/tmp/cp-cua-1/h.sock"), &Redacted::new(token.into()));
    assert!(grant("short").is_err());
    let grant = grant(HEX).unwrap();
    assert!(!format!("{grant:?}").contains(HEX));
    assert_eq!(answer("cua-host-grant", ConnectorLaunchReply::ComputerHost(grant)), expected("computer-host"));
    let refused = ConnectorLaunchReply::Failed("computer use is unavailable".into());
    assert_eq!(answer("cua-host-grant", refused), expected("refused"));

    let evidence = EgressEvidence {
        identity: identity(),
        host: "registry.npmjs.org".into(),
        port: 443,
        outcome: EgressOutcome::NotAsked,
    };
    let told = HostNotice::EgressEvidence(evidence).encode(&mut mux()).unwrap();
    assert_eq!(ts_body(&told), expected("evidence"));
}

#[test]
fn a_file_is_asked_for_followed_and_answered_under_one_id() {
    let SidecarInbound::PinnedFile(file) = said("ensure-file").unwrap().message else { panic!() };
    assert_eq!((file.file, file.entry_for), (key("speech-model/any/silero-vad"), None));
    let SidecarInbound::PinnedFile(entry) = said("ensure-entry").unwrap().message else { panic!() };
    let binding = entry.entry_for.unwrap();
    assert_eq!((&binding.identity, binding.recipe_sha256.as_str()), (&identity(), HEX));
    assert_eq!(binding.entry.command.len(), 2);
    assert_eq!(said("cancel-file").unwrap().message, SidecarInbound::PinnedFileCancelled { request: 7 });

    let deliver = |delivery| answered("ensure-file", &HostReply::PinnedFile(delivery));
    let path = "/u/U/runtimes/pinned-files/speech-model/any/silero-vad/silero_vad.onnx";
    let delivered = PinnedFileDelivery::Delivered { path: path.into(), via: PinnedFileSource::Origin };
    assert_eq!(deliver(delivered), sample("toEngine", "file"));
    let failure = Some(PinnedFileFailure::Http { status: 503, detail: "the server answered 503".into() });
    let failed = PinnedFileDelivery::Failed { error: PinnedFileError::Network, failure };
    assert_eq!(deliver(failed.clone()), sample("toEngine", "file-failed"));

    let (mut mux, mut ledger) = (mux(), ledger());
    let mut follow = |asked: &str, progress: &PinnedFileProgress| {
        let ticket = ledger.admit(&said(asked).unwrap()).unwrap();
        let told = ts_body(&send_progress(&mut mux, &ledger, &ticket, progress).unwrap());
        // It still waits for its answer, and after that nothing is told any more.
        send_reply(&mut mux, &mut ledger, ticket, &HostReply::PinnedFile(failed.clone())).unwrap();
        told
    };
    let received = PinnedFileProgress::Received { received: 5, total: 10 };
    assert_eq!(follow("ensure-file", &received), sample("toEngine", "file-progress"));
    let preparation = |phase, sequence, received, fault| PinnedFileProgress::Preparation {
        file: key("speech-model/any/silero-vad"),
        phase,
        sequence,
        received,
        fault,
    };
    let download = preparation(PreparationPhase::Download, 1, Some((5, 10)), None);
    assert_eq!(follow("ensure-entry", &download), sample("toEngine", "entry-download"));
    let fault =
        Some((PinnedFileError::Integrity, Some(PinnedFileFailure::Integrity { detail: "another file".into() })));
    let unusable = preparation(PreparationPhase::Failed, 2, None, fault);
    assert_eq!(follow("ensure-entry", &unusable), sample("toEngine", "entry-failed"));

    let other = ledger.admit(&said("resolve-assets").unwrap()).unwrap();
    assert!(send_progress(&mut mux, &ledger, &other, &received).is_err(), "no file was asked for");
}

#[test]
fn the_name_of_a_pinned_file_is_no_place() {
    // An id of `packages/ext/resources/pinned-files.json`, and what would name a place instead.
    assert!(PinnedFileKey::new("ffmpeg/darwin-arm64/9.1-openh264-2.7.0-dav1d-1.5.3").is_ok());
    for place in ["../escape", "python/../escape", "python//3", "/python", "python/", "python\\3"] {
        assert!(PinnedFileKey::new(place).is_err(), "{place}");
    }
}
