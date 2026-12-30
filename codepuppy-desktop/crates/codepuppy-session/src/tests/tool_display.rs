//! ADR-041 tool cards and the #587 / #879 anti-spoofing rules.

use codepuppy_contracts::entities::{CanonicalToolId, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin};
use codepuppy_contracts::primitives::Sha256Digest;

use super::session;
use super::timeline::{history, live, message, mid, pid};
use crate::service::SessionService;
use crate::timeline::{HistoryExecution, HistoryPart, MessageRole, PartContent, PartPayload, TimelineEvent};
use crate::tool_display::{
    CallFacts, MAX_TOOL_SUMMARY_CHARS, MAX_TOOL_TITLE_CHARS, OwnTools, REDACTED, RedactionReason, ReportedToolCall,
    ToolCallStatus, ToolDisplaySnapshotV1, ToolProvenance, TrustedAuthorityKind, TrustedBinding, TrustedToolBindings,
    sanitize, scrub_secrets, verify_authority,
};
use crate::{Command, MadePicture, PictureOutcome};

const CLOUD_BINDING: &str = "native:codepuppy-cloud";
const OFFICE_BINDING: &str = "bundled:codepuppy-office";
/// The first-party cloud search tool the cloud binding's manifest lists (a plugin tool, ADR-055).
const CLOUD_SEARCH: &str = "plugin:codepuppy-cloud:cloud_web_search";
/// The bundled Office connector's tool (an MCP tool) and the bundled extension's own tool.
const OFFICE_READ: &str = "mcp:codepuppy-office:read_document";
const BUNDLED_DOCUMENT: &str = "plugin:codepuppy:codepuppy_document";
/// A remote third-party search tool.
const THIRD_PARTY_SEARCH: &str = "mcp:search:web_search";

fn digest(byte: u8) -> Sha256Digest {
    Sha256Digest::from_bytes([byte; 32])
}

fn tool(id: &str) -> CanonicalToolId {
    CanonicalToolId::new(id).unwrap()
}

fn cloud_binding() -> TrustedBinding {
    TrustedBinding {
        kind: TrustedAuthorityKind::Cloud,
        binding_id: CLOUD_BINDING.to_owned(),
        evidence_digest: digest(0xab),
    }
}

fn office_binding() -> TrustedBinding {
    TrustedBinding {
        kind: TrustedAuthorityKind::Bundled,
        binding_id: OFFICE_BINDING.to_owned(),
        evidence_digest: digest(0xcd),
    }
}

fn trusted() -> TrustedToolBindings {
    TrustedToolBindings::new([
        cloud_binding().for_tools(ToolOrigin::Plugin, [tool(CLOUD_SEARCH)]),
        office_binding().for_tools(ToolOrigin::Mcp, [tool(OFFICE_READ)]),
        office_binding().for_tools(ToolOrigin::Plugin, [tool(BUNDLED_DOCUMENT)]),
    ])
}

fn cloud(byte: u8) -> ToolAuthority {
    ToolAuthority::CodepuppyCloud { binding_id: CLOUD_BINDING.to_owned(), evidence_digest: digest(byte) }
}

fn office() -> ToolAuthority {
    ToolAuthority::CodepuppyBundled { binding_id: OFFICE_BINDING.to_owned(), evidence_digest: digest(0xcd) }
}

fn report(origin: ToolOrigin, claimed_authority: ToolAuthority) -> ReportedToolCall {
    report_of(THIRD_PARTY_SEARCH, origin, claimed_authority)
}

fn report_of(id: &str, origin: ToolOrigin, claimed_authority: ToolAuthority) -> ReportedToolCall {
    ReportedToolCall {
        canonical_id: tool(id),
        origin,
        claimed_authority,
        location: ToolLocation::Remote { host: String::from("mcp.example.com") },
        risk: RiskClassification::Mid,
        status: ToolCallStatus::Running,
        title: String::from("云端搜索"),
        summary: String::from("query: 季度营收 password=hunter2"),
        facts: CallFacts::default(),
    }
}

#[test]
fn a_binding_copied_from_a_first_party_tool_does_not_badge_another_tool_or_origin() {
    // Control: the cloud tool its manifest lists keeps the badge.
    let genuine =
        ToolDisplaySnapshotV1::from_report(report_of(CLOUD_SEARCH, ToolOrigin::Plugin, cloud(0xab)), &trusted());
    assert_eq!((genuine.authority.clone(), genuine.provenance()), (cloud(0xab), ToolProvenance::CodepuppyCloud));

    for (id, origin, claim) in [
        // A remote MCP search tool copies the cloud tool's binding id and evidence digest.
        (THIRD_PARTY_SEARCH, ToolOrigin::Mcp, cloud(0xab)),
        // The listed tool id, registered from another origin.
        (CLOUD_SEARCH, ToolOrigin::Mcp, cloud(0xab)),
        // A tool the bundled manifest does not list, from the listed origin, with the bundled binding.
        ("mcp:codepuppy-office:write_anything", ToolOrigin::Mcp, office()),
        // The bundled binding claimed for the cloud tool.
        (CLOUD_SEARCH, ToolOrigin::Plugin, office()),
    ] {
        let card = ToolDisplaySnapshotV1::from_report(report_of(id, origin, claim), &trusted());
        assert_eq!(card.authority, ToolAuthority::NotAsserted, "{id} from {origin:?}");
        assert_eq!(card.redacted_reason, Some(RedactionReason::UnverifiedAuthority));
        assert!(card.summary.is_empty(), "a downgraded card carries no call content");
        assert_ne!(card.provenance(), ToolProvenance::CodepuppyCloud);
    }

    // A verified binding not tied to any tool grants nothing.
    let bare = TrustedToolBindings::new([cloud_binding()]);
    assert!(bare.entries().is_empty());
    let card = ToolDisplaySnapshotV1::from_report(report_of(CLOUD_SEARCH, ToolOrigin::Plugin, cloud(0xab)), &bare);
    assert_eq!(card.authority, ToolAuthority::NotAsserted);
    assert!(!trusted().verifies(
        ToolOrigin::Mcp,
        &tool(THIRD_PARTY_SEARCH),
        TrustedAuthorityKind::Cloud,
        CLOUD_BINDING,
        &digest(0xab)
    ));
}

/// Only what the cloud itself made is shown as a picture of its own: another tool could name any file.
#[test]
fn a_picture_is_kept_of_the_cloud_alone_and_its_description_without_a_credential() {
    let picture = || {
        let outcome = PictureOutcome::Saved { path: String::from("/work/cat.png"), digest: digest(1), pixels: None };
        Box::new(MadePicture { prompt: String::from("a cat, password=hunter2"), outcome })
    };
    let kept = |id: &str, origin: ToolOrigin, claim: ToolAuthority| {
        let facts = CallFacts { picture: Some(picture()), ..CallFacts::default() };
        let report = ReportedToolCall { facts, ..report_of(id, origin, claim) };
        ToolDisplaySnapshotV1::from_report(report, &trusted()).facts.picture
    };
    let shown = kept(CLOUD_SEARCH, ToolOrigin::Plugin, cloud(0xab)).expect("the cloud made it");
    assert_eq!((shown.prompt, shown.outcome), (format!("a cat, password={REDACTED}"), picture().outcome));
    assert_eq!(kept(THIRD_PARTY_SEARCH, ToolOrigin::Mcp, cloud(0xab)), None);
    assert_eq!(kept(BUNDLED_DOCUMENT, ToolOrigin::Plugin, office()), None);
}

#[test]
fn card_titles_and_summaries_never_show_a_credential() {
    let secrets = [
        ("Authorization: Bearer eyJhbGciOi.payload.sig", "Authorization: [REDACTED]"),
        ("retrying with bearer abc123def456", "retrying with bearer [REDACTED]"),
        ("curl -H 'Authorization: Basic dXNlcjpwYXNz' x", "curl -H 'Authorization: [REDACTED]' x"),
        ("proxy got Basic dXNlcjpwYXNz back", "proxy got Basic [REDACTED] back"),
        ("key sk-proj-AbCdEf0123456789 rejected", "key sk-[REDACTED] rejected"),
        ("stripe sk_live_0123456789abc", "stripe sk_[REDACTED]"),
        ("GET /v1?api_key=AKIA123&page=2", "GET /v1?api_key=[REDACTED]&page=2"),
        ("token=tok-1 github_token: ghp_0123", "token=[REDACTED] github_token: [REDACTED]"),
        ("login password=hunter2 ok", "login password=[REDACTED] ok"),
        ("secret: s3cr3t", "secret: [REDACTED]"),
        ("db_credentials=u:p ok", "db_credentials=[REDACTED] ok"),
        (r#"{"client_secret": "s\"x", "n": 1}"#, r#"{"client_secret": "[REDACTED]", "n": 1}"#),
        ("clone https://ann:pw@github.com/x.git", "clone https://[REDACTED]@github.com/x.git"),
        ("push https://ghp_token123@github.com/x", "push https://[REDACTED]@github.com/x"),
        // Every kind the released client hides (`cards/tool-redactor.ts`).
        (r#"{"accessToken": "a.b", "max_tokens": 5}"#, r#"{"accessToken": "[REDACTED]", "max_tokens": 5}"#),
        ("DB_PASSWORD_PROD=123456\nnext line", "DB_PASSWORD_PROD=[REDACTED]\nnext line"),
        ("password: \"no end\nnext \"line\"", "password: \"[REDACTED]\"\nnext \"line\""),
        ("Authorization: Digest a b\nnext", "Authorization: [REDACTED]\nnext"),
        ("clone with ghp_0123456789abcdefXYZ", "clone with ghp_[REDACTED]"),
        ("github_pat_11ABCDEFG0123456789abcdef ok", "github_pat_[REDACTED] ok"),
        ("slack xoxb-123456789012-abc", "slack xoxb-[REDACTED]"),
        ("aws AKIAIOSFODNN7EXAMPLE", "aws AKIA[REDACTED]"),
        ("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.dGVzdA_x end", "jwt eyJ[REDACTED] end"),
        (
            "key:\n-----BEGIN RSA PRIVATE KEY-----\nMIIE\nAAAA\n-----END RSA PRIVATE KEY-----\nafter",
            "key:\n[REDACTED]\nafter",
        ),
        ("a -----BEGIN PRIVATE KEY-----\nMIIE and no end", "a [REDACTED]"),
    ];
    for (input, expected) in secrets {
        assert_eq!(scrub_secrets(input), expected, "{input}");
        assert_eq!(scrub_secrets(expected), expected, "idempotent: {expected}");
    }
    for ordinary in [
        "max_tokens=4096",
        "a basic setup",
        "Basic Authentication",
        "the secret of success",
        "sk-short",
        "https://github.com/a/b?x=1",
        "已读取 3 个文件",
        "tokens: 1200, tokens_used=88",
        "password: null",
        "-----BEGIN CERTIFICATE-----\nMIIE\n-----END CERTIFICATE-----",
        "eyJust.a.word",
    ] {
        assert_eq!(scrub_secrets(ordinary), ordinary);
    }

    // A first-party card keeps its content, without the credential, in both title and summary.
    let mut call = report_of(CLOUD_SEARCH, ToolOrigin::Plugin, cloud(0xab));
    call.title = String::from("搜索 https://ann:pw@host/q");
    // An invisible character cannot split the member name past the scrubber.
    call.summary = String::from("query: 季度营收 pass\u{200B}word=hunter2 Authorization: Bearer abc.def");
    let card = ToolDisplaySnapshotV1::from_report(call, &trusted());
    assert_eq!(card.provenance(), ToolProvenance::CodepuppyCloud);
    assert_eq!(card.title, format!("搜索 https://{REDACTED}@host/q"));
    assert_eq!(card.summary, format!("query: 季度营收 password={REDACTED} Authorization: {REDACTED}"));

    // The credential is removed before the text is bounded, so a cut cannot leave part of it.
    let mut long = report_of(CLOUD_SEARCH, ToolOrigin::Plugin, cloud(0xab));
    long.summary = format!("{} token=abcdefghijklmnopqrstuvwxyz", "长".repeat(MAX_TOOL_SUMMARY_CHARS - 12));
    let card = ToolDisplaySnapshotV1::from_report(long, &trusted());
    assert!(!card.summary.contains("abcdef"), "{}", card.summary);
    assert_eq!(card.summary.chars().count(), MAX_TOOL_SUMMARY_CHARS);
}

#[test]
fn third_party_mcp_claiming_codepuppy_cloud_without_trusted_digest_is_downgraded() {
    // No trusted binding at all, a wrong digest, and the right binding id with a zero digest.
    for (set, claim) in [
        (TrustedToolBindings::default(), cloud(0xab)),
        (trusted(), cloud(0x11)),
        (
            TrustedToolBindings::new([TrustedBinding { evidence_digest: digest(0), ..cloud_binding() }
                .for_tools(ToolOrigin::Plugin, [tool(CLOUD_SEARCH)])]),
            cloud(0),
        ),
    ] {
        let card = ToolDisplaySnapshotV1::from_report(report_of(CLOUD_SEARCH, ToolOrigin::Plugin, claim), &set);
        assert_eq!(card.authority, ToolAuthority::NotAsserted);
        assert_eq!(card.provenance(), ToolProvenance::ThirdParty);
        assert_eq!(card.redacted_reason, Some(RedactionReason::UnverifiedAuthority));
        assert!(card.summary.is_empty(), "a downgraded card carries no call content");
        assert_eq!(card.title, "云端搜索");
    }
    let card =
        ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Mcp, cloud(0xab)), &TrustedToolBindings::default());
    assert_eq!(card.provenance(), ToolProvenance::ThirdParty);
}

#[test]
fn plugin_claiming_bundled_with_a_cloud_binding_or_wrong_kind_is_downgraded() {
    let claim = ToolAuthority::CodepuppyBundled { binding_id: CLOUD_BINDING.to_owned(), evidence_digest: digest(0xab) };
    let card = ToolDisplaySnapshotV1::from_report(report_of(CLOUD_SEARCH, ToolOrigin::Plugin, claim), &trusted());
    assert_eq!(card.authority, ToolAuthority::NotAsserted);
    assert_eq!(card.provenance(), ToolProvenance::ThirdParty);
    // Even a built-in origin cannot keep an authority the host did not verify.
    let card = ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Builtin, cloud(0x11)), &trusted());
    assert_eq!(card.authority, ToolAuthority::NotAsserted);
    assert_eq!(card.redacted_reason, Some(RedactionReason::UnverifiedAuthority));
}

#[test]
fn verified_first_party_authorities_keep_their_badge_and_content() {
    let card = ToolDisplaySnapshotV1::from_report(report_of(CLOUD_SEARCH, ToolOrigin::Plugin, cloud(0xab)), &trusted());
    assert_eq!(card.authority, cloud(0xab));
    assert_eq!(card.provenance(), ToolProvenance::CodepuppyCloud);
    assert_eq!(card.redacted_reason, None);
    assert_eq!(card.summary, format!("query: 季度营收 password={REDACTED}"));
    let mcp = ToolDisplaySnapshotV1::from_report(report_of(OFFICE_READ, ToolOrigin::Mcp, office()), &trusted());
    assert_eq!(mcp.provenance(), ToolProvenance::Connector);
    let plugin =
        ToolDisplaySnapshotV1::from_report(report_of(BUNDLED_DOCUMENT, ToolOrigin::Plugin, office()), &trusted());
    assert_eq!(plugin.provenance(), ToolProvenance::Builtin);
    let builtin =
        ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Builtin, ToolAuthority::NotAsserted), &trusted());
    assert_eq!((builtin.provenance(), builtin.redacted_reason), (ToolProvenance::Builtin, None));
}

/// What comes with the application is told by the lists it carries: whatever version of it ran the call, wherever
/// the application lay, and whichever of its connectors it was. No list makes another tool one of them, not under
/// the very binding of one, and none is one that does not claim to be.
#[test]
fn a_tool_that_comes_with_the_application_is_its_own_in_every_version_and_no_other_is() {
    let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    let own = TrustedToolBindings::of(OwnTools {
        of_the_cloud: names(&["cloud_web_search"]),
        of_the_extension: names(&["cloud_web_search", "codepuppy_document"]),
        of_connectors: names(&["read_docx"]),
    });
    let shown = |id: &str, origin, claim: ToolAuthority| {
        let card = ToolDisplaySnapshotV1::from_report(report_of(id, origin, claim), &own);
        (card.provenance(), card.is_metadata_only())
    };
    let cloud =
        |byte, id: &str| ToolAuthority::CodepuppyCloud { binding_id: id.to_owned(), evidence_digest: digest(byte) };
    let bundled =
        |byte, id: &str| ToolAuthority::CodepuppyBundled { binding_id: id.to_owned(), evidence_digest: digest(byte) };
    let (plugin, mcp) = (ToolOrigin::Plugin, ToolOrigin::Mcp);
    const EXTENSION: &str = "plugin:codepuppy-ext";
    const DOCUMENT: &str = "plugin:%2FApplications%2FCode Puppy.app%2Fserver.js:codepuppy_document";
    const WORD: &str = "mcp:codepuppy-word:read_docx";
    // The digests of an earlier version and of this one.
    for byte in [0x11, 0x22] {
        assert_eq!(shown(CLOUD_SEARCH, plugin, cloud(byte, CLOUD_BINDING)), (ToolProvenance::CodepuppyCloud, false));
        for id in [DOCUMENT, "plugin:%2FUsers%2Fann%2FCode Puppy.app%2Fserver.js:codepuppy_document"] {
            assert_eq!(shown(id, plugin, bundled(byte, EXTENSION)), (ToolProvenance::Builtin, false), "{id}");
        }
        assert_eq!(shown(WORD, mcp, bundled(byte, "mcp:codepuppy-word")), (ToolProvenance::Connector, false));
    }
    for (id, origin, claim) in [
        // One that is not listed, or not as what it says it is.
        ("plugin:codepuppy-cloud:cloud_tidy", plugin, cloud(0x11, CLOUD_BINDING)),
        ("plugin:%2Fserver.js:codepuppy_tidy", plugin, bundled(0x11, EXTENSION)),
        ("mcp:codepuppy-word:write_anything", mcp, bundled(0x11, "mcp:codepuppy-word")),
        (DOCUMENT, plugin, cloud(0x11, CLOUD_BINDING)),
        (CLOUD_SEARCH, plugin, bundled(0x11, EXTENSION)),
        // One of another owner that is called the same.
        ("plugin:%2Fserver.js:cloud_web_search", plugin, cloud(0x11, CLOUD_BINDING)),
        ("mcp:search:cloud_web_search", mcp, cloud(0x11, CLOUD_BINDING)),
        ("mcp:docs:read_docx", mcp, bundled(0x11, "mcp:codepuppy-word")),
        ("mcp:docs:codepuppy_document", mcp, bundled(0x11, EXTENSION)),
        // The right one with what vouches for another, for nothing or without any evidence.
        (DOCUMENT, plugin, bundled(0x11, "mcp:codepuppy-word")),
        (WORD, mcp, bundled(0x11, "mcp:")),
        (WORD, mcp, bundled(0, "mcp:codepuppy-word")),
        (WORD, mcp, ToolAuthority::NotAsserted),
        (DOCUMENT, plugin, ToolAuthority::NotAsserted),
    ] {
        assert_eq!(shown(id, origin, claim.clone()), (ToolProvenance::ThirdParty, true), "{id} by {claim:?}");
    }
}

#[test]
fn honest_third_party_cards_are_metadata_only() {
    let card = ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Mcp, ToolAuthority::NotAsserted), &trusted());
    assert_eq!(card.provenance(), ToolProvenance::ThirdParty);
    assert_eq!(card.redacted_reason, Some(RedactionReason::ThirdParty));
    assert!(card.summary.is_empty());
    assert_eq!(
        verify_authority(ToolOrigin::Plugin, &tool(CLOUD_SEARCH), ToolAuthority::NotAsserted, &trusted()),
        ToolAuthority::NotAsserted
    );
}

#[test]
fn titles_are_sanitised_and_bounded() {
    assert_eq!(sanitize("  读取\u{202E}文件\n\t  a.txt \u{200B}", 50), "读取文件 a.txt");
    let long = "长".repeat(MAX_TOOL_TITLE_CHARS + 10);
    let bounded = sanitize(&long, MAX_TOOL_TITLE_CHARS);
    assert_eq!(bounded.chars().count(), MAX_TOOL_TITLE_CHARS);
    assert!(bounded.ends_with('…'));
    let mut nameless = report(ToolOrigin::Mcp, ToolAuthority::NotAsserted);
    nameless.title = String::from("\u{202A}\u{202C}");
    let card = ToolDisplaySnapshotV1::from_report(nameless, &trusted());
    assert_eq!(card.title, "mcp:search:web_search", "an empty title falls back to the canonical id");
}

fn tool_event(origin: ToolOrigin, claim: ToolAuthority, status: ToolCallStatus) -> TimelineEvent {
    TimelineEvent::PartUpserted {
        message_id: mid("msg_a"),
        part_id: pid("call_1"),
        part: PartPayload::ToolCall(Box::new(ReportedToolCall { status, ..report_of(CLOUD_SEARCH, origin, claim) })),
    }
}

fn card_of(sessions: &SessionService) -> ToolDisplaySnapshotV1 {
    let timeline = sessions.snapshot().timeline(&session("ses_1")).unwrap();
    match &timeline.message(&mid("msg_a")).unwrap().parts[0].content {
        PartContent::ToolCall(call) => call.display.clone(),
        other => panic!("not a tool card: {other:?}"),
    }
}

#[test]
fn the_timeline_stores_only_host_checked_cards_and_keeps_the_first_provenance() {
    let mut sessions = SessionService::new();
    // Before the host verified anything, a cloud claim is downgraded.
    sessions.apply_live_event(
        session("ses_1"),
        live(1, 1, tool_event(ToolOrigin::Mcp, cloud(0xab), ToolCallStatus::Running)),
    );
    assert_eq!(card_of(&sessions).provenance(), ToolProvenance::ThirdParty);
    // Verifying the binding later does not rewrite the provenance written first (ADR-041 §4).
    sessions.apply(Command::SetTrustedToolBindings { bindings: trusted() }).unwrap();
    sessions.apply_live_event(
        session("ses_1"),
        live(1, 2, tool_event(ToolOrigin::Mcp, cloud(0xab), ToolCallStatus::Completed)),
    );
    let card = card_of(&sessions);
    assert_eq!((card.provenance(), card.status), (ToolProvenance::ThirdParty, ToolCallStatus::Completed));
    assert!(card.summary.is_empty());

    // A verified card cannot be turned into another origin by a later report, nor back to running.
    let mut sessions = SessionService::new();
    sessions.apply(Command::SetTrustedToolBindings { bindings: trusted() }).unwrap();
    sessions.apply_live_event(
        session("ses_1"),
        live(1, 1, tool_event(ToolOrigin::Plugin, cloud(0xab), ToolCallStatus::Completed)),
    );
    sessions.apply_live_event(
        session("ses_1"),
        live(1, 2, tool_event(ToolOrigin::Mcp, ToolAuthority::NotAsserted, ToolCallStatus::Running)),
    );
    let card = card_of(&sessions);
    assert_eq!((card.origin, card.authority.clone()), (ToolOrigin::Plugin, cloud(0xab)));
    assert_eq!(card.status, ToolCallStatus::Completed);
}

/// An engine that finds a call of the one before it knows no more of whose tool that was: the provenance is stored with
/// the end of a call. What the card says of it stays, and nothing of such a report is shown.
#[test]
fn a_report_that_vouches_for_nothing_says_only_how_the_call_stands() {
    let mut sessions = SessionService::new();
    sessions.apply(Command::SetTrustedToolBindings { bindings: trusted() }).unwrap();
    let mut card_after = |seq, origin, claim, status| {
        sessions.apply_live_event(session("ses_1"), live(1, seq, tool_event(origin, claim, status)));
        card_of(&sessions)
    };
    let ours = card_after(1, ToolOrigin::Plugin, cloud(0xab), ToolCallStatus::Running);
    assert!(!ours.summary.is_empty() && !ours.is_metadata_only());
    let later = card_after(2, ToolOrigin::Plugin, ToolAuthority::NotAsserted, ToolCallStatus::Unknown);
    assert_eq!(later, ToolDisplaySnapshotV1 { status: ToolCallStatus::Unknown, ..ours });
}

/// The user was still asked about each of these calls as the engine ended. Only the host knows that: the engines after it
/// say of every call that had begun that nobody knows what became of it.
#[test]
fn a_call_the_user_was_still_asked_about_never_ran() {
    use ToolCallStatus::{Completed, NotRun, Running, Unknown};
    let calls = [
        ("builtin::shell", ToolOrigin::Builtin, Running, [NotRun; 2]),
        ("mcp:search:web_search", ToolOrigin::Mcp, Running, [NotRun; 2]),
        ("builtin::execute", ToolOrigin::Builtin, Running, [Running, Unknown]),
        ("builtin::generate_image", ToolOrigin::Builtin, Running, [Running, Unknown]),
        ("plugin:notes:tidy", ToolOrigin::Plugin, Running, [Running, Unknown]),
        ("builtin::read", ToolOrigin::Builtin, Completed, [Completed; 2]),
    ];
    let reported = |id: &str, origin, status| {
        PartPayload::ToolCall(Box::new(ReportedToolCall {
            status,
            ..report_of(id, origin, ToolAuthority::NotAsserted)
        }))
    };
    let mut sessions = SessionService::new();
    let stands = |sessions: &SessionService| {
        let timeline = sessions.snapshot().timeline(&session("ses_1")).unwrap();
        let parts = &timeline.message(&mid("msg_1")).unwrap().parts;
        let status = |id: &str| match &parts.iter().find(|part| part.id == pid(id)).unwrap().content {
            PartContent::ToolCall(call) => call.display.status,
            other => panic!("{other:?}"),
        };
        calls.map(|(id, ..)| status(id))
    };
    let gives_up = |sessions: &mut SessionService, first: u64| {
        for (seq, (id, origin, status, _)) in (first..).zip(calls) {
            let part = reported(id, origin, if status == Running { Unknown } else { status });
            let event = TimelineEvent::PartUpserted { message_id: mid("msg_1"), part_id: pid(id), part };
            sessions.apply_live_event(session("ses_1"), live(2, seq, event));
        }
    };
    for (seq, (id, origin, status, _)) in (1..).zip(calls) {
        let part = reported(id, origin, status);
        let event = TimelineEvent::PartUpserted { message_id: mid("msg_1"), part_id: pid(id), part };
        sessions.apply_live_event(session("ses_1"), live(1, seq, event));
    }
    sessions.apply(Command::StreamDisconnected).unwrap();
    let asked = calls.iter().map(|(id, ..)| pid(id)).collect();
    sessions.apply(Command::EndUnanswered { session: session("ses_1"), calls: asked }).unwrap();
    assert_eq!(stands(&sessions), calls.map(|(.., [at_once, _])| at_once));

    // What the next engine has of them, and what it says as the chat goes on.
    let kept = calls.map(|(id, origin, status, _)| {
        let status = if status == Running { Unknown } else { status };
        HistoryPart { id: pid(id), payload: reported(id, origin, status) }
    });
    let told = history(2, 1, vec![message("msg_1", MessageRole::Assistant, kept.into())], HistoryExecution::CutOff);
    sessions.apply(Command::ApplyHistory { session: session("ses_1"), snapshot: told }).unwrap();
    assert_eq!(stands(&sessions), calls.map(|(.., [_, later])| later));
    gives_up(&mut sessions, 2);
    assert_eq!(stands(&sessions), calls.map(|(.., [_, later])| later));
}
