//! ADR-041 tool cards and the #587 / #879 anti-spoofing rules.

use codepuppy_contracts::entities::{CanonicalToolId, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin};
use codepuppy_contracts::primitives::Sha256Digest;

use super::session;
use super::timeline::{live, mid, pid};
use crate::Command;
use crate::service::SessionService;
use crate::timeline::{PartContent, PartPayload, TimelineEvent};
use crate::tool_display::{
    MAX_TOOL_TITLE_CHARS, RedactionReason, ReportedToolCall, ToolCallStatus, ToolDisplaySnapshotV1, ToolProvenance,
    TrustedAuthorityKind, TrustedBinding, TrustedBindingSet, sanitize, verify_authority,
};

const CLOUD_BINDING: &str = "native:codepuppy-cloud";
const OFFICE_BINDING: &str = "bundled:codepuppy-office";

fn digest(byte: u8) -> Sha256Digest {
    Sha256Digest::from_bytes([byte; 32])
}

fn trusted() -> TrustedBindingSet {
    TrustedBindingSet::new([
        TrustedBinding {
            kind: TrustedAuthorityKind::Cloud,
            binding_id: CLOUD_BINDING.to_owned(),
            evidence_digest: digest(0xab),
        },
        TrustedBinding {
            kind: TrustedAuthorityKind::Bundled,
            binding_id: OFFICE_BINDING.to_owned(),
            evidence_digest: digest(0xcd),
        },
    ])
}

fn cloud(byte: u8) -> ToolAuthority {
    ToolAuthority::CodepuppyCloud { binding_id: CLOUD_BINDING.to_owned(), evidence_digest: digest(byte) }
}

fn report(origin: ToolOrigin, claimed_authority: ToolAuthority) -> ReportedToolCall {
    ReportedToolCall {
        canonical_id: CanonicalToolId::new("mcp:search:web_search").unwrap(),
        origin,
        claimed_authority,
        location: ToolLocation::Remote { host: String::from("mcp.example.com") },
        risk: RiskClassification::Mid,
        status: ToolCallStatus::Running,
        title: String::from("云端搜索"),
        summary: String::from("query: 季度营收 password=hunter2"),
    }
}

#[test]
fn third_party_mcp_claiming_codepuppy_cloud_without_trusted_digest_is_downgraded() {
    // No trusted binding at all, a wrong digest, and the right binding id with a zero digest.
    for (set, claim) in [
        (TrustedBindingSet::default(), cloud(0xab)),
        (trusted(), cloud(0x11)),
        (
            TrustedBindingSet::new([TrustedBinding {
                kind: TrustedAuthorityKind::Cloud,
                binding_id: CLOUD_BINDING.to_owned(),
                evidence_digest: digest(0),
            }]),
            cloud(0),
        ),
    ] {
        let card = ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Mcp, claim), &set);
        assert_eq!(card.authority, ToolAuthority::NotAsserted);
        assert_eq!(card.provenance(), ToolProvenance::ThirdParty);
        assert_eq!(card.redacted_reason, Some(RedactionReason::UnverifiedAuthority));
        assert!(card.summary.is_empty(), "a downgraded card carries no call content");
        assert_eq!(card.title, "云端搜索");
    }
}

#[test]
fn plugin_claiming_bundled_with_a_cloud_binding_or_wrong_kind_is_downgraded() {
    let claim = ToolAuthority::CodepuppyBundled { binding_id: CLOUD_BINDING.to_owned(), evidence_digest: digest(0xab) };
    let card = ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Plugin, claim), &trusted());
    assert_eq!(card.authority, ToolAuthority::NotAsserted);
    assert_eq!(card.provenance(), ToolProvenance::ThirdParty);
    // Even a built-in origin cannot keep an authority the host did not verify.
    let card = ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Builtin, cloud(0x11)), &trusted());
    assert_eq!(card.authority, ToolAuthority::NotAsserted);
    assert_eq!(card.redacted_reason, Some(RedactionReason::UnverifiedAuthority));
}

#[test]
fn verified_first_party_authorities_keep_their_badge_and_content() {
    let card = ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Plugin, cloud(0xab)), &trusted());
    assert_eq!(card.authority, cloud(0xab));
    assert_eq!(card.provenance(), ToolProvenance::CodepuppyCloud);
    assert_eq!(card.redacted_reason, None);
    assert_eq!(card.summary, "query: 季度营收 password=hunter2");
    let office =
        ToolAuthority::CodepuppyBundled { binding_id: OFFICE_BINDING.to_owned(), evidence_digest: digest(0xcd) };
    let mcp = ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Mcp, office.clone()), &trusted());
    assert_eq!(mcp.provenance(), ToolProvenance::Connector);
    let plugin = ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Plugin, office), &trusted());
    assert_eq!(plugin.provenance(), ToolProvenance::Builtin);
    let builtin =
        ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Builtin, ToolAuthority::NotAsserted), &trusted());
    assert_eq!((builtin.provenance(), builtin.redacted_reason), (ToolProvenance::Builtin, None));
}

#[test]
fn honest_third_party_cards_are_metadata_only() {
    let card = ToolDisplaySnapshotV1::from_report(report(ToolOrigin::Mcp, ToolAuthority::NotAsserted), &trusted());
    assert_eq!(card.provenance(), ToolProvenance::ThirdParty);
    assert_eq!(card.redacted_reason, Some(RedactionReason::ThirdParty));
    assert!(card.summary.is_empty());
    assert_eq!(verify_authority(ToolAuthority::NotAsserted, &trusted()), ToolAuthority::NotAsserted);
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
        part: PartPayload::ToolCall(ReportedToolCall { status, ..report(origin, claim) }),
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
