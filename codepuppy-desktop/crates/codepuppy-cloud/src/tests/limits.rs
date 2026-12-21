//! The locked `LIMITS` table, its L1–L4 relations and the payload pre-flight.

use crate::DomainError;
use crate::limits::{CheckedLimits, LimitRelation, LimitsTable, LimitsViolation, PayloadRejection};
use crate::tools::PayloadClass;

/// Verbatim copy of `packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/
/// config/limits.v1.json` (the signed producer table).
const LIMITS_V1_JSON: &str = r#"{
  "schema_version": 1,
  "wire": { "control_envelope_max_bytes": 262144, "mcp_request_max_bytes": 524288, "non_streaming_payload_max_bytes": 524288, "service_envelope_max_bytes": 4194304 },
  "billing": {
    "hold_ttl_ms": 1500000,
    "document_hold_ttl_ms": 900000,
    "settle_first_retry_delay_s": 120,
    "settle_retry_delay_s": 1800,
    "cron_period_s": 300,
    "stream_grace_s": 180,
    "settle_delivery_timeout_ms": 10000,
    "settle_queue_batch_timeout_s": 10,
    "catalog_cache_ttl_ms": 30000,
    "catalog_unknown_refresh_cooldown_ms": 5000,
    "route_circuit_breaker": { "window_ms": 1800000, "consecutive_violations": 3, "window_violations": 5 },
    "subscription_prices_fen": { "lite": 9800, "pro": 29800, "max": 59600 }
  },
  "auth": { "platform_access_clock_tolerance_s": 60, "mcp_access_clock_tolerance_s": 0, "upload_consent_clock_tolerance_s": 5 },
  "timeouts": {
    "cloud_job_max_wall_s": 1800,
    "workflow_step_max_wall_s": 1800,
    "workflow_run_max_wall_s": 3600,
    "document_max_wall_s": 3600,
    "document_default_wall_s": 600,
    "sandbox_max_wall_s": 3600,
    "document_deadline_ms": 480000,
    "relay_wait_ms": 120000,
    "relay_upstream_wait_ms": 600000,
    "relay_read_s": 1000,
    "model_headers_ms": 300000,
    "model_chunk_ms": 900000,
    "runner_first_fetch_startup_ms": 300000
  },
  "archive": { "message_text_max_bytes": 262144, "turn_json_max_bytes": 1048576, "attachment_max_bytes": 20971520, "attachments_per_turn_max": 8, "multipart_overhead_bytes": 1048576 }
}"#;

fn violation(table: LimitsTable) -> LimitsViolation {
    table.validate().unwrap_err()
}

#[test]
fn the_locked_table_is_the_signed_producer_table_and_holds() {
    let decoded = LimitsTable::decode(LIMITS_V1_JSON.as_bytes()).unwrap();
    assert_eq!(decoded, LimitsTable::LOCKED);
    assert_eq!(LimitsTable::LOCKED.validate(), Ok(()));
    let checked = CheckedLimits::locked().unwrap();
    // 1 MiB turn JSON + 8 × 20 MiB attachments + 1 MiB multipart frame.
    assert_eq!(checked.archive_request_max_bytes(), 169_869_312);
}

#[test]
fn the_table_is_strictly_closed() {
    let extra = LIMITS_V1_JSON.replacen("\"schema_version\": 1,", "\"schema_version\": 1, \"surprise\": 1,", 1);
    assert_eq!(LimitsTable::decode(extra.as_bytes()), Err(DomainError::ContractIncompatible));
    let mut wrong = LimitsTable::LOCKED;
    wrong.schema_version = 2;
    assert_eq!(violation(wrong).relation, LimitRelation::SchemaVersion);
}

#[test]
fn each_of_l1_to_l4_is_enforced_at_its_pointer() {
    let mut l1 = LimitsTable::LOCKED;
    l1.billing.settle_first_retry_delay_s = l1.billing.settle_retry_delay_s + 1;
    assert_eq!(
        violation(l1),
        LimitsViolation { pointer: "/billing/settle_first_retry_delay_s", relation: LimitRelation::L1 }
    );
    let mut l1_zero = LimitsTable::LOCKED;
    l1_zero.billing.settle_first_retry_delay_s = 0;
    assert_eq!(violation(l1_zero).relation, LimitRelation::L1);

    // N + S + Q + R1 + Q = 1_070_000 ms with the locked values; L3 needs 1_210_000.
    let mut l2 = LimitsTable::LOCKED;
    l2.billing.settle_first_retry_delay_s = 500;
    l2.billing.hold_ttl_ms = 1_450_000;
    assert_eq!(violation(l2), LimitsViolation { pointer: "/billing/hold_ttl_ms", relation: LimitRelation::L2 });

    let mut l3 = LimitsTable::LOCKED;
    l3.billing.hold_ttl_ms = 1_210_000;
    assert_eq!(violation(l3), LimitsViolation { pointer: "/billing/hold_ttl_ms", relation: LimitRelation::L3 });

    let mut l4 = LimitsTable::LOCKED;
    l4.billing.document_hold_ttl_ms = 790_000;
    assert_eq!(
        violation(l4),
        LimitsViolation { pointer: "/billing/document_hold_ttl_ms", relation: LimitRelation::L4 }
    );
    let mut l4_ok = LimitsTable::LOCKED;
    l4_ok.billing.document_hold_ttl_ms = 790_001;
    assert_eq!(l4_ok.validate(), Ok(()));
}

#[test]
fn the_other_relations_and_overflow_are_enforced() {
    let mut default = LimitsTable::LOCKED;
    default.timeouts.document_default_wall_s = default.timeouts.document_max_wall_s + 1;
    assert_eq!(violation(default).relation, LimitRelation::DefaultWithinMax);
    let mut relay = LimitsTable::LOCKED;
    relay.timeouts.relay_read_s = 900;
    assert_eq!(violation(relay).relation, LimitRelation::RelayReadCoversWaits);
    let mut consent = LimitsTable::LOCKED;
    consent.auth.upload_consent_clock_tolerance_s = 6;
    assert_eq!(violation(consent).relation, LimitRelation::UploadConsentTolerance);
    let mut archive = LimitsTable::LOCKED;
    archive.archive.attachments_per_turn_max = u64::MAX;
    assert_eq!(violation(archive).relation, LimitRelation::ArchiveRequestSize);
    let mut overflow = LimitsTable::LOCKED;
    overflow.billing.settle_retry_delay_s = u64::MAX;
    assert_eq!(violation(overflow).relation, LimitRelation::Overflow);
    assert!(LimitsTable::LOCKED.check().is_ok());
    let mut broken = LimitsTable::LOCKED;
    broken.billing.hold_ttl_ms = 1;
    assert!(broken.check().is_err(), "an inconsistent table never becomes CheckedLimits");
}

#[test]
fn oversized_payloads_are_refused_before_dispatch() {
    let limits = CheckedLimits::locked().unwrap();
    assert_eq!(limits.check_payload(PayloadClass::NonStreaming, 524_288), Ok(()));
    assert_eq!(
        limits.check_payload(PayloadClass::NonStreaming, 524_289),
        Err(PayloadRejection::PayloadTooLarge { limit: 524_288, actual: 524_289 })
    );
    assert_eq!(
        limits.check_payload(PayloadClass::Control, 262_145),
        Err(PayloadRejection::PayloadTooLarge { limit: 262_144, actual: 262_145 })
    );
    assert_eq!(limits.check_payload(PayloadClass::ServiceEnvelope, 4_194_304), Ok(()));
    assert_eq!(
        limits.check_job_wall_clock(1801),
        Err(PayloadRejection::WallClockTooLong { limit: 1800, actual: 1801 })
    );
    assert_eq!(
        limits.check_archive_turn(&[262_145, 1], &[]),
        Err(PayloadRejection::MessageTextTooLarge { limit: 262_144, actual: 262_145 })
    );
    assert_eq!(
        limits.check_archive_turn(&[1, 1], &[1; 9]),
        Err(PayloadRejection::TooManyAttachments { limit: 8, actual: 9 })
    );
    assert_eq!(
        limits.check_archive_turn(&[1, 1], &[20_971_521]),
        Err(PayloadRejection::AttachmentTooLarge { limit: 20_971_520, actual: 20_971_521 })
    );
    assert_eq!(limits.check_archive_turn(&[262_144, 262_144], &[20_971_520; 8]), Ok(()));
}
