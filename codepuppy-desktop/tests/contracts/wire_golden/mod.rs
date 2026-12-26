//! The golden vectors both languages run (`scripts/native-architecture/wire/golden-vectors.json`), here through the
//! desktop's own decoders and rules. `scripts/native-architecture/wire.cases.ts` runs the same list through the
//! TypeScript ones, `packages/ui-mac/src/main/native-architecture.test.ts` what the released client decides, and
//! `packages/ui-mac/src/main/codepuppy-sidecar-messages.test.ts` the frames through the engine's end of the pipe. G3 checks that the list stays whole and that every section is still compared here.

mod capability_rules;

use std::sync::Mutex;

use codepuppy_cloud::JobStatus;
use codepuppy_contracts::entities::{
    AccountId, CanonicalDirectory, EngineGeneration, MessageId, ProjectId, SessionId, WindowId, WorkspaceId,
};
use codepuppy_contracts::models::{
    EngineModelFacts, EngineModelRef, PreflightBlockReason, ProviderId, SelectedInvalidReason, SelectedVerdict,
};
use codepuppy_contracts::pipe_frame::{PipeFrame, StreamCloseReason};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, PromptSubmissionSnapshot, SendFailure};
use codepuppy_engine::sidecar_wire::{UnattendedAck, UnattendedLedger};
use codepuppy_engine::{MultiplexerLimits, MuxEvent, PipeMultiplexer};
use codepuppy_models::custom_providers::PLATFORM_PROVIDER_ID;
use codepuppy_models::{
    ModelResolveCtx, PreflightCtx, check_selected_model, decode_byok_catalog_v2, decode_model_catalog_v4,
    preferred_model_ref, preflight_block_reason,
};
use codepuppy_permissions::rules::{AccountPartition, CapabilityRulesDocument, PolicyPartition, WorkspacePartition};
use codepuppy_session::prompt::PromptOrigin;
use codepuppy_session::{
    Command, DraftKey, Ports, PromptReceipt, PromptReconcilePort, PromptRecoveryAction, PromptTransportPort,
    ReconcileOutcome, SessionService, SubmitOutcome, send_prepared,
};
use serde_json::{Value, json};

use super::{read_json, repo_root};

const VECTORS: &str = "scripts/native-architecture/wire/golden-vectors.json";
/// The generation of the pipe in the frame vectors.
const GENERATION: EngineGeneration = EngineGeneration::new(2);

fn section(name: &str) -> Vec<Value> {
    let cases = read_json(&repo_root().join(VECTORS))[name].as_array().cloned().unwrap();
    assert!(!cases.is_empty(), "{name}");
    cases
}

fn text<'a>(one: &'a Value, member: &str) -> &'a str {
    one[member].as_str().unwrap()
}

fn texts(value: &Value) -> Vec<&str> {
    value.as_array().unwrap().iter().map(|item| item.as_str().unwrap()).collect()
}

fn bytes_of(hex: &str) -> Vec<u8> {
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
}

/// The document of one case: the contract's own document or sample, with the edit of the case.
fn document_of(vectors: &Value, case: &Value) -> Value {
    let mut document = match vectors["sample"].as_str() {
        Some(sample) => read_json(&repo_root().join(sample))["value"].take(),
        None => vectors["document"].clone(),
    };
    let Some(at) = case["at"].as_str() else { return document };
    let (holder, member) = at.rsplit_once('/').unwrap();
    let holder = document.pointer_mut(holder).and_then(Value::as_object_mut).unwrap();
    match case.get("set") {
        Some(value) => drop(holder.insert(member.to_owned(), value.clone())),
        None => assert!(holder.remove(member).is_some(), "{at}"),
    }
    document
}

fn decodes(contract: &str, document: &str) -> bool {
    match contract {
        "CapabilityRulesDocument" => CapabilityRulesDocument::decode(document.as_bytes()).is_ok(),
        "ByokCatalogV2" => decode_byok_catalog_v2(document).is_ok(),
        "ModelCatalogV4" => decode_model_catalog_v4(document).is_ok(),
        "CloudJobStatusV1" => JobStatus::decode(document.as_bytes()).is_ok(),
        other => panic!("no decoder for {other}"),
    }
}

#[test]
fn every_document_vector_comes_to_the_same_as_in_typescript() {
    for vectors in section("documents") {
        let contract = text(&vectors, "contract");
        for case in vectors["cases"].as_array().unwrap() {
            let document = document_of(&vectors, case).to_string();
            assert_eq!(case["accepted"], decodes(contract, &document), "{contract}: {}", text(case, "case"));
        }
    }
}

/// The types generated from the TypeScript declaration and the decoder the desktop runs agree, both ways.
#[test]
fn the_declared_shape_and_the_desktop_decoder_agree() {
    let vectors = section("documents").into_iter().find(|one| one["contract"] == "CapabilityRulesDocument").unwrap();
    for case in vectors["cases"].as_array().unwrap() {
        let name = text(case, "case");
        let document = document_of(&vectors, case);
        let declared = serde_json::from_value::<capability_rules::CapabilityRulesDocument>(document.clone());
        // The declaration cannot say that a text is a date or not empty.
        assert_eq!(declared.is_ok(), case["accepted"] == true || case["kind"] == "constraint", "{name}");
        if case["accepted"] == true {
            let ours = CapabilityRulesDocument::decode(document.to_string().as_bytes()).unwrap();
            let written: capability_rules::CapabilityRulesDocument =
                serde_json::from_slice(&ours.encode().unwrap()).unwrap();
            assert_eq!(written, declared.unwrap(), "{name}");
            assert_eq!(serde_json::to_value(&written).unwrap(), document, "{name}");
        }
    }
    let project = PolicyPartition {
        account: AccountPartition::Account { account_id: AccountId::new("acct_1").unwrap() },
        workspace: WorkspacePartition::Project { project_id: ProjectId::new("prj_1").unwrap() },
    };
    let ours = CapabilityRulesDocument::decode(vectors["document"].to_string().as_bytes()).unwrap();
    assert_eq!(ours.grants_for(&project).len(), 1);
}

fn frame_bytes(frame: &Value) -> Vec<u8> {
    if let Some(raw) = frame["raw"].as_str() {
        return bytes_of(raw);
    }
    let payload = frame["text"].as_str().map_or_else(|| bytes_of(text(frame, "hex")), |text| text.as_bytes().to_vec());
    let mut bytes = vec![u8::try_from(frame["kind"].as_u64().unwrap()).unwrap()];
    bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(&payload);
    bytes
}

/// What the desktop's end of the pipe makes of `input`, read as it arrives.
fn received(mut input: &[u8]) -> &'static str {
    let mut pipe = PipeMultiplexer::new(MultiplexerLimits::DEFAULT).unwrap();
    pipe.begin_generation(GENERATION).unwrap();
    let mut outcome = "ignored";
    while !input.is_empty() {
        let (frame, consumed) = match PipeFrame::decode_prefix(input) {
            Ok(Some(read)) => read,
            Ok(None) => return "incomplete",
            Err(_) => return "refused",
        };
        input = &input[consumed..];
        for event in pipe.accept(frame) {
            outcome = match event {
                MuxEvent::Control(control) if control.kind == "codepuppy.golden" => "delivered",
                MuxEvent::StreamOpened { channel_id: 1 } => "opened",
                MuxEvent::StreamClosed { channel_id: 1, reason: StreamCloseReason::ProtocolError } => "closed",
                MuxEvent::Write(_) => outcome,
                other => panic!("{other:?}"),
            };
        }
    }
    outcome
}

#[test]
fn every_frame_vector_comes_to_the_same_as_at_the_engine_end() {
    for case in section("frames") {
        let input: Vec<u8> = case["frames"].as_array().unwrap().iter().flat_map(frame_bytes).collect();
        assert_eq!(received(&input), text(&case, "outcome"), "{}", text(&case, "case"));
    }
}

#[test]
fn only_the_ack_of_the_current_list_counts_once() {
    for case in section("revisions") {
        let mut pipe = PipeMultiplexer::new(MultiplexerLimits::DEFAULT).unwrap();
        pipe.begin_generation(GENERATION).unwrap();
        let mut ledger = UnattendedLedger::default();
        // The list a new connection starts with, then one for each step that publishes.
        let mut published = 0;
        let mut publish = |ledger: &mut UnattendedLedger| {
            published += 1;
            ledger.publish(&mut pipe, format!("nonce-{published}"), Vec::new()).unwrap();
        };
        publish(&mut ledger);
        for step in case["steps"].as_array().unwrap() {
            let Some(ack) = step.get("ack") else {
                publish(&mut ledger);
                continue;
            };
            let sent = json!({ "seq": ack["seq"], "nonce": format!("nonce-{}", ack["nonceOf"]) });
            let ack: UnattendedAck = serde_json::from_value(sent).unwrap();
            assert_eq!(step["taken"], ledger.accept_ack(&ack).is_ok(), "{}: {ack:?}", text(&case, "case"));
        }
    }
}

// ── a kept selection of the user's own key ──────────────────────────────────────────────────

struct Retention {
    selected: EngineModelRef,
    selection: ModelResolveCtx,
    send: PreflightCtx,
}

fn retention(case: &Value) -> Retention {
    let model = |text: &str| preferred_model_ref(text).unwrap();
    let engine_models = match &case["engine"] {
        Value::Null => EngineModelFacts::NotReady,
        listed => EngineModelFacts::Ready(texts(listed).into_iter().map(model).collect()),
    };
    let platform_provider_id = Some(ProviderId::new(PLATFORM_PROVIDER_ID).unwrap());
    let keyed: Vec<ProviderId> =
        texts(&case["localKeyed"]).into_iter().map(|id| ProviderId::new(id).unwrap()).collect();
    Retention {
        selected: model(text(case, "selected")),
        send: PreflightCtx {
            engine_models: engine_models.clone(),
            logged_in: false,
            platform_provider_id: platform_provider_id.clone(),
            has_configured_byok: !keyed.is_empty(),
            local_custom_models: Vec::new(),
        },
        selection: ModelResolveCtx {
            logged_in: false,
            account_usable: false,
            account_verified: None,
            platform_provider_id,
            engine_models,
            configured_providers: Vec::new(),
            local_keyed_byok_providers: keyed,
            preferred: None,
            catalog: None,
            custom_providers: None,
        },
    }
}

/// The vectors the two rules `decide` stands for do not come to.
fn retention_misses(decide: impl Fn(&Retention) -> (SelectedVerdict, Option<PreflightBlockReason>)) -> Vec<String> {
    let differs = |case: &Value| {
        let (selection, send) = decide(&retention(case));
        let selection = match selection {
            Ok(()) => "kept",
            Err(SelectedInvalidReason::ProviderGone) => "provider-gone",
            Err(other) => panic!("{other:?}"),
        };
        let send = match send {
            None => "allowed",
            Some(PreflightBlockReason::NotReady) => "not-ready",
            Some(PreflightBlockReason::ByokNotRegistered) => "byok-not-registered",
            Some(other) => panic!("{other:?}"),
        };
        (selection, send) != (text(case, "selection"), text(case, "send"))
    };
    section("byokRetention").iter().filter(|case| differs(case)).map(|case| text(case, "case").to_owned()).collect()
}

#[test]
fn an_own_key_selection_is_kept_and_its_send_held_and_the_vectors_notice_when_either_rule_goes() {
    let selection = |one: &Retention| check_selected_model(&one.selected, &one.selection);
    let send = |one: &Retention| preflight_block_reason(Some(&one.selected), &one.send);
    assert_eq!(retention_misses(|one| (selection(one), send(one))), Vec::<String>::new());
    // Without the exemption the engine's list alone decides, as if no key were configured here.
    let revoked = retention_misses(|one| {
        let without = ModelResolveCtx { local_keyed_byok_providers: Vec::new(), ..one.selection.clone() };
        (check_selected_model(&one.selected, &without), send(one))
    });
    assert_eq!(revoked, ["missing-from-the-engine-list"]);
    // Without the hold a model the engine does not have would be sent to it.
    let released = retention_misses(|one| {
        (selection(one), send(one).filter(|reason| *reason != PreflightBlockReason::ByokNotRegistered))
    });
    assert_eq!(
        released,
        ["missing-from-the-engine-list", "nothing-registered", "another-model-registered", "key-removed"]
    );
}

// ── a send whose answer never came ──────────────────────────────────────────────────────────

/// An engine that answers every send alike and counts what it is asked.
struct Engine {
    answer: PromptAdmission,
    found: ReconcileOutcome,
    sent: Mutex<Vec<MessageId>>,
    probed: Mutex<Vec<MessageId>>,
}

impl PromptTransportPort for Engine {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.sent.lock().unwrap().push(submission.message_id.clone());
        self.answer.clone()
    }
}

impl PromptReconcilePort for Engine {
    fn probe_admitted(&self, _session: &SessionId, message: &MessageId) -> ReconcileOutcome {
        self.probed.lock().unwrap().push(message.clone());
        self.found
    }
}

fn engine(case: &Value) -> Engine {
    let ambiguous = |cause| PromptAdmission::Rejected {
        failure: SendFailure::Ambiguous { correlation_id: String::from("corr"), cause },
    };
    let definite = |error| PromptAdmission::Rejected { failure: SendFailure::definite(error) };
    Engine {
        answer: match text(case, "answer") {
            "admitted" => PromptAdmission::Admitted,
            "transport" => ambiguous(AmbiguousCause::Transport),
            "timeout" => ambiguous(AmbiguousCause::Timeout),
            "server-error" => ambiguous(AmbiguousCause::ServerError),
            "conflict" => definite(DefiniteSendError::Conflict),
            "session-not-found" => definite(DefiniteSendError::SessionNotFound),
            other => panic!("{other}"),
        },
        found: if case["found"] == true { ReconcileOutcome::Accepted } else { ReconcileOutcome::StillUnknown },
        sent: Mutex::default(),
        probed: Mutex::default(),
    }
}

/// The vectors that sending through `send` does not come to: one send, at most one read-only check, and the
/// draft gone only once the engine has the message.
fn send_misses(send: impl Fn(&dyn Ports, &PromptSubmissionSnapshot) -> PromptReceipt) -> Vec<String> {
    let differs = |case: &Value| {
        let engine = engine(case);
        let mut sessions = SessionService::new();
        let key = DraftKey {
            window: WindowId::new(1),
            workspace: WorkspaceId::new("ws_1").unwrap(),
            session: Some(SessionId::new("ses_1").unwrap()),
        };
        sessions.apply(Command::EditDraft { key: key.clone(), text: String::from("周报") }).unwrap();
        let directory = CanonicalDirectory::new("/Users/a/project").unwrap();
        let prepared = sessions
            .prepare_prompt_submission(&key, directory, PromptOrigin::Composer, &SequentialIdMint::default())
            .unwrap();
        let submission = prepared.submission().clone();
        sessions.begin_prompt_submission(prepared);
        let receipt = send(&engine, &submission);
        let result = match sessions.settle_prompt_submission(&submission.message_id, receipt).unwrap() {
            SubmitOutcome::Admitted { .. } => "admitted",
            SubmitOutcome::Unconfirmed { recovery: PromptRecoveryAction::ReconcileByMessageId, .. } => "unconfirmed",
            SubmitOutcome::Unconfirmed { recovery, .. } => panic!("{recovery:?}"),
            SubmitOutcome::Rejected { .. } => "refused",
        };
        let probed = engine.probed.lock().unwrap().clone();
        if result == "unconfirmed" {
            // Asked again later, it is looked up again and still never sent.
            sessions.reconcile(&submission.message_id, &engine).unwrap();
        }
        let checks = if case["probed"] == true { vec![submission.message_id.clone()] } else { Vec::new() };
        *engine.sent.lock().unwrap() != [submission.message_id.clone()]
            || probed != checks
            || result != text(case, "result")
            || sessions.snapshot().drafts.contains_key(&key) == (result == "admitted")
    };
    section("ambiguousSend").iter().filter(|case| differs(case)).map(|case| text(case, "case").to_owned()).collect()
}

#[test]
fn an_unanswered_send_is_only_looked_up_and_the_vectors_notice_a_resend_or_a_missing_look_up() {
    assert_eq!(send_misses(|ports, submission| send_prepared(ports, submission, None)), Vec::<String>::new());
    let unanswered = |receipt: &PromptReceipt| {
        matches!(receipt.admission, PromptAdmission::Rejected { failure: SendFailure::Ambiguous { .. } })
    };
    let every_ambiguous = [
        "transport-found",
        "timeout-found",
        "server-error-found",
        "transport-not-found",
        "timeout-not-found",
        "server-error-not-found",
    ];
    let resending = send_misses(|ports, submission| {
        let receipt = send_prepared(ports, submission, None);
        if unanswered(&receipt) { send_prepared(ports, submission, None) } else { receipt }
    });
    assert_eq!(resending, every_ambiguous);
    let not_looking = send_misses(|ports, submission| PromptReceipt::from(ports.submit(submission)));
    assert_eq!(not_looking, every_ambiguous);
}
