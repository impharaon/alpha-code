//! The document tools and their host, by the samples the parsers of the engine read too
//! (`packages/ext/src/document-wire.test.ts`).

use super::*;

const HOST: &str = "/u/U/runtimes/document-runtime/python-host/1/6f0f7a52-0d1c-4d0c-9a44-1c5e9f0e2a11/host.json";

fn samples() -> Value {
    serde_json::from_str(include_str!("../../../testdata/documents.json")).unwrap()
}

fn sample(way: &str, name: &str) -> Value {
    let sample = samples()[way][name].clone();
    assert!(sample.is_object(), "{way} {name}");
    sample
}

fn said_as(message: Value) -> Result<DecodedInbound, WireError> {
    let id = message["id"].as_u64().unwrap_or(99);
    decode_inbound(&inbound(1, id, message["type"].as_str().unwrap(), message.clone()))
}

fn said(name: &str) -> SidecarInbound {
    said_as(sample("toHost", name)).unwrap().message
}

fn asked(name: &str) -> DocumentRequest {
    let SidecarInbound::Document(request) = said(name) else { panic!("{name}") };
    request
}

fn place() -> DocumentPlace {
    DocumentPlace { directory: "/u/repo".into(), workspace: None }
}

fn check() -> DeferredDocumentCheck {
    let DocumentRequest::Defer { input } = asked("defer") else { panic!() };
    *input
}

fn trial() -> OfficeTrialRef {
    let SidecarInbound::OfficeTried(receipt) = said("tried") else { panic!() };
    receipt.reference
}

#[test]
fn what_the_document_tools_ask_is_taken_and_nothing_of_another_engine() {
    let caller = DocumentCaller { location: place(), session: "ses_1".into() };
    let of_workspace = DocumentPlace { workspace: Some("wrk_1".into()), ..place() };
    assert_eq!(asked("python-environment"), DocumentRequest::PythonEnvironment { location: of_workspace });
    assert_eq!(asked("environment"), DocumentRequest::Environment { caller: caller.clone() });
    let DocumentRequest::RenderPage { input } = asked("render-page") else { panic!() };
    assert_eq!((input.request.kind, input.request.viewport.unwrap().height), (DocumentKind::Design, 600));
    assert_eq!((check().state, check().notification.as_str()), (DeferredCheckState::WaitingRuntime, "msg_9"));
    // It is kept and said again as it came.
    let kept = serde_json::to_value(check()).unwrap();
    assert_eq!(kept, sample("toHost", "defer")["request"]["input"]);
    let DocumentRequest::RecordCheck { input } = asked("record-check") else { panic!() };
    assert_eq!(
        serde_json::to_value(&input.report).unwrap(),
        sample("toHost", "record-check")["request"]["input"]["report"]
    );
    let registration_id = trial().registration_id;
    let named = |register: bool| {
        let (location, registration_id) = (place(), registration_id.clone());
        if register {
            DocumentRequest::VerifyRegister { location, registration_id }
        } else {
            DocumentRequest::VerifyUnregister { location, registration_id }
        }
    };
    assert_eq!((asked("verify-register"), asked("verify-unregister")), (named(true), named(false)));
    assert_eq!(asked("ready-register"), DocumentRequest::ReadyRegister { location: place() });
    assert_eq!(asked("ready-unregister"), DocumentRequest::ReadyUnregister { location: place() });
    let input = UserFilesQuestion { caller, template_path: Some("/u/repo/模板.docx".into()) };
    assert_eq!(asked("user-files"), DocumentRequest::UserFiles { input });
    assert_eq!(said("cancel"), SidecarInbound::DocumentCancelled { request: 7 });

    let outcome = |name: &str| {
        let SidecarInbound::OfficeTried(receipt) = said(name) else { panic!("{name}") };
        assert_eq!(receipt.reference, trial());
        receipt.outcome
    };
    let OfficeTrialOutcome::Completed { version, page_count, .. } = outcome("tried") else { panic!() };
    assert_eq!((version.as_str(), page_count), ("26.8.3", 1));
    let OfficeTrialOutcome::Failed { reason, exit_code, .. } = outcome("try-failed") else { panic!() };
    assert_eq!((reason, exit_code), (OfficeTrialFault::InvalidResult, None));
    assert_eq!(outcome("try-cancelled"), OfficeTrialOutcome::Cancelled {});
    let admission = CheckAdmission::Admitted { check: "check-1".into(), notification: "msg_9".into() };
    assert_eq!(said("admitted"), SidecarInbound::CheckAdmitted { location: place(), admission });
    let SidecarInbound::CheckAdmitted { admission, .. } = said("chat-gone") else { panic!() };
    assert_eq!(admission, CheckAdmission::SessionMissing { check: "check-1".into() });

    for name in samples()["toHost"].as_object().unwrap().keys() {
        let mut other = sample("toHost", name);
        match name.as_str() {
            "tried" | "try-failed" | "try-cancelled" => other["receipt"]["sidecarGeneration"] = json!(2),
            _ => other["sidecarGeneration"] = json!(2),
        }
        assert!(said_as(other).is_err(), "{name} of another engine");
    }
}

/// Somebody waits for the answer, so what cannot be read is refused in words.
#[test]
fn a_request_that_makes_no_sense_is_still_answered() {
    let mut nowhere = sample("toHost", "environment");
    nowhere["request"]["caller"]["location"]["directory"] = json!("repo");
    let mut place = sample("toHost", "verify-register");
    place["request"]["registrationId"] = json!("../other");
    let mut page = sample("toHost", "render-page");
    page["request"]["input"]["request"].as_object_mut().unwrap().remove("outputPath");
    let mut unknown = sample("toHost", "environment");
    unknown["request"]["operation"] = json!("forget");
    for message in [nowhere, place, page, unknown] {
        let taken = said_as(message.clone()).unwrap().message;
        assert_eq!(taken, SidecarInbound::Document(DocumentRequest::Malformed), "{message}");
    }
}

#[test]
fn the_document_tools_are_answered_and_told_in_the_words_of_the_engine() {
    let answer = |reply: DocumentAnswer| {
        let (mut mux, mut ledger) = (mux(), ledger());
        let ticket = ledger.admit(&said_as(sample("toHost", "environment")).unwrap()).unwrap();
        ts_body(&send_reply(&mut mux, &mut ledger, ticket, &HostReply::Document(reply)).unwrap())
    };
    let expected = |name: &str| sample("toEngine", name);
    assert_eq!(answer(DocumentAnswer::Done), expected("done"));
    let python = DocumentPythonEnvironment { host: HOST.into() };
    assert_eq!(answer(DocumentAnswer::PythonEnvironment(python.clone())), expected("python-environment"));
    let stage = DocumentRuntimeStage::Download;
    let environment = DocumentEnvironment {
        python: "/app/engine/office-runtime/bin/python3".into(),
        node: "/app/engine/node/bin/node".into(),
        node_modules: "/app/engine/document-assets/node_modules".into(),
        skills: "/u/U/skills/office-docs".into(),
        templates: "/app/engine/document-assets/templates".into(),
        fonts: "/app/engine/document-assets/fonts".into(),
        work_root: "/u/repo/.document-output".into(),
        render_state: DocumentRuntimeState::Preparing { stage, received: Some(5), total: Some(10) },
        python_environment: python,
    };
    assert_eq!(answer(DocumentAnswer::Environment(Box::new(environment))), expected("environment"));
    let files = vec![
        DocumentUserFile::Attachment {
            message: "msg_1".into(),
            path: "/u/repo/.codepuppy/attachments/a/模板.docx".into(),
            size: 18,
            reader: DocumentReader::Word,
        },
        DocumentUserFile::MessagePath { message: "msg_2".into(), path: "/u/repo/模板.docx".into() },
    ];
    assert_eq!(answer(DocumentAnswer::UserFiles(files)), expected("user-files"));
    let not_rendered = |artifact| {
        let (code, detail) = (RenderFault::SourceChanged, "the page changed".into());
        answer(DocumentAnswer::NotRendered { code, detail, artifact })
    };
    assert_eq!(not_rendered(None), expected("not-rendered"));
    // What a page of HTML became is said as its renderer has it.
    let [made, receipt] = [("changed-meanwhile", "artifact"), ("rendered", "receipt")]
        .map(|(name, part)| sample("toEngine", name)["value"][part].clone());
    assert_eq!(not_rendered(Some(made)), expected("changed-meanwhile"));
    assert_eq!(answer(DocumentAnswer::Rendered(receipt)), expected("rendered"));
    assert_eq!(answer(DocumentAnswer::Failed("the folder is not writable".into())), expected("refused"));

    let told = |notice| ts_body(&HostNotice::Document(notice).encode(&mut mux()).unwrap());
    let changed = |sequence, state| told(DocumentNotice::RuntimeChanged { sequence, state });
    let extracting = DocumentRuntimeState::preparing(DocumentRuntimeStage::Extract);
    assert_eq!(changed(2, extracting), expected("extracting"));
    let programs = "/u/U/runtimes/document-runtime/libreoffice";
    let executable = format!("{programs}/darwin-arm64/26.8.3/LibreOffice/Contents/MacOS/soffice");
    let ready = DocumentRuntimeState::Ready { version: "26.8.3".into(), executable };
    assert_eq!(changed(3, ready), expected("ready"));
    let failure = ConnectorLaunchFailure::Unknown { detail: "no PDF".into() };
    assert_eq!(changed(4, DocumentRuntimeState::Failed { failure }), expected("failed"));
    let task = OfficeTrial {
        reference: trial(),
        runtime_root: format!("{programs}/.staging-1"),
        job_root: "/u/U/runtimes/document-runtime/jobs/j".into(),
    };
    assert_eq!(told(DocumentNotice::Verify(task)), expected("verify"));
    assert_eq!(told(DocumentNotice::VerifyCancelled(trial())), expected("verify-cancel"));
    let ready = DeferredDocumentCheck { state: DeferredCheckState::Admitting, ..check() };
    assert_eq!(told(DocumentNotice::CheckReady(Box::new(ready))), expected("check-ready"));
}

/// A check goes on in its chat once: only an answer to what the chat was told moves it, and one that nobody can look at
/// any more is over instead of waiting for good.
#[test]
fn a_check_goes_on_once_the_chat_took_it_and_is_over_where_nobody_can_look_at_it() {
    use DeferredCheckState::{Admitted, Admitting, Complete, WaitingRuntime};
    let kept = DeferredDocumentCheck { state: Complete, ..check() }.kept();
    assert_eq!((kept.state, kept.is_to_be_told(), kept.awaits_admission()), (WaitingRuntime, true, false));
    let told = kept.told();
    assert_eq!((told.state, told.is_to_be_told(), told.awaits_admission()), (Admitting, true, true));

    let id = || check().id;
    let admitted = |notification: &str| CheckAdmission::Admitted { check: id(), notification: notification.into() };
    for (what, admission, is_there, becomes) in [
        ("the chat takes it", admitted("msg_9"), true, Some(Admitted)),
        ("its document is gone", admitted("msg_9"), false, Some(Complete)),
        ("the chat is gone", CheckAdmission::SessionMissing { check: id() }, true, Some(Complete)),
        ("it took another message", admitted("msg_1"), true, None),
        ("another message has its name", CheckAdmission::Conflict { check: id() }, true, None),
    ] {
        let state = |check: &DeferredDocumentCheck| check.after(&admission, || is_there).map(|next| next.state);
        assert_eq!(state(&told), becomes, "{what}");
        assert_eq!(state(&kept), None, "{what}: nobody was told of it");
        let over = DeferredDocumentCheck { state: Complete, ..told.clone() };
        assert_eq!((state(&over), over.is_to_be_told()), (None, false), "{what}: it is over");
    }
    let is_there = || panic!("nobody asks for a document that no chat is to look at");
    assert!(told.after(&CheckAdmission::SessionMissing { check: id() }, is_there).is_some());

    let DocumentRequest::RecordCheck { input } = asked("record-check") else { panic!() };
    for (is_final, state) in [(false, Admitted), (true, Complete)] {
        let going_on = DeferredDocumentCheck { state: Admitted, ..check() };
        let report = DocumentCheckReport { is_final, ..input.report.clone() };
        let next = going_on.reported(report.clone());
        assert_eq!((next.state, next.report), (state, Some(report)));
    }
}
