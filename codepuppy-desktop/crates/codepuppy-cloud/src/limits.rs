//! The locked `LIMITS` table (`alpha-platform/contracts/config/limits.v1.json`, STRICT_CLOSED)
//! and its relations, mirroring `loadLimits` in `packages/codepuppy-contracts-consumer/src/
//! config.ts`. A dispatch needs a [`CheckedLimits`], which only [`LimitsTable::check`] mints,
//! so no cloud request is planned against a table whose L1–L4 invariants do not hold.

use serde::{Deserialize, Serialize};

use crate::DomainError;

/// Largest integer a JSON number carries exactly (`Number.MAX_SAFE_INTEGER`).
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Envelope sizes accepted on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireLimits {
    pub control_envelope_max_bytes: u64,
    pub mcp_request_max_bytes: u64,
    pub non_streaming_payload_max_bytes: u64,
    pub service_envelope_max_bytes: u64,
}

/// Consecutive and windowed violations that open a route's circuit breaker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteCircuitBreaker {
    pub window_ms: u64,
    pub consecutive_violations: u32,
    pub window_violations: u32,
}

/// Subscription list prices in fen (CNY minor units).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionPricesFen {
    pub lite: u64,
    pub pro: u64,
    pub max: u64,
}

/// Reservation holds and settlement timings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BillingLimits {
    pub hold_ttl_ms: u64,
    pub document_hold_ttl_ms: u64,
    pub settle_first_retry_delay_s: u64,
    pub settle_retry_delay_s: u64,
    pub cron_period_s: u64,
    pub stream_grace_s: u64,
    pub settle_delivery_timeout_ms: u64,
    pub settle_queue_batch_timeout_s: u64,
    pub catalog_cache_ttl_ms: u64,
    pub catalog_unknown_refresh_cooldown_ms: u64,
    pub route_circuit_breaker: RouteCircuitBreaker,
    pub subscription_prices_fen: SubscriptionPricesFen,
}

/// Clock tolerances of the cloud credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthLimits {
    pub platform_access_clock_tolerance_s: u64,
    pub mcp_access_clock_tolerance_s: u64,
    pub upload_consent_clock_tolerance_s: u64,
}

/// Wall-clock ceilings and network waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeoutLimits {
    pub cloud_job_max_wall_s: u64,
    pub workflow_step_max_wall_s: u64,
    pub workflow_run_max_wall_s: u64,
    pub document_max_wall_s: u64,
    pub document_default_wall_s: u64,
    pub sandbox_max_wall_s: u64,
    pub document_deadline_ms: u64,
    pub relay_wait_ms: u64,
    pub relay_upstream_wait_ms: u64,
    pub relay_read_s: u64,
    pub model_headers_ms: u64,
    pub model_chunk_ms: u64,
    pub runner_first_fetch_startup_ms: u64,
}

/// Chat archive upload sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveLimits {
    pub message_text_max_bytes: u64,
    pub turn_json_max_bytes: u64,
    pub attachment_max_bytes: u64,
    pub attachments_per_turn_max: u64,
    pub multipart_overhead_bytes: u64,
}

/// The whole `limits.v1.json` document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitsTable {
    pub schema_version: u32,
    pub wire: WireLimits,
    pub billing: BillingLimits,
    pub auth: AuthLimits,
    pub timeouts: TimeoutLimits,
    pub archive: ArchiveLimits,
}

/// Which relation of the table failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LimitRelation {
    SchemaVersion,
    /// `0 < R1 <= R`: the first settlement retry is positive and no later than the others.
    L1,
    /// `N + S + Q + R1 + Q < hold`: a stream's hold outlives its first settlement retry.
    L2,
    /// `N + C + S < hold`: a stream's hold outlives one settlement cron period.
    L3,
    /// `deadline + C + S < document hold`: a document's hold outlives its deadline.
    L4,
    /// The default document wall time is within the maximum.
    DefaultWithinMax,
    /// The relay read timeout covers the longest chunk and the full relay wait.
    RelayReadCoversWaits,
    /// `55 + tolerance <= 60`: an upload consent is never accepted past its minute.
    UploadConsentTolerance,
    /// The largest archive request is a safe JSON integer.
    ArchiveRequestSize,
    /// An intermediate sum overflowed.
    Overflow,
}

/// A failed relation and the JSON pointer it is reported at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[error("[limits] {pointer} {relation:?}")]
pub struct LimitsViolation {
    pub pointer: &'static str,
    pub relation: LimitRelation,
}

/// Why a request was refused before it was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum PayloadRejection {
    #[error("the payload of {actual} bytes exceeds the {limit}-byte limit")]
    PayloadTooLarge { limit: u64, actual: u64 },
    #[error("a message text of {actual} bytes exceeds the {limit}-byte limit")]
    MessageTextTooLarge { limit: u64, actual: u64 },
    #[error("an attachment of {actual} bytes exceeds the {limit}-byte limit")]
    AttachmentTooLarge { limit: u64, actual: u64 },
    #[error("{actual} attachments exceed the limit of {limit}")]
    TooManyAttachments { limit: u64, actual: u64 },
    #[error("a wall-clock budget of {actual} s exceeds the {limit}-s limit")]
    WallClockTooLong { limit: u64, actual: u64 },
}

fn sum(values: &[u64]) -> Option<u64> {
    values.iter().try_fold(0u64, |total, value| total.checked_add(*value))
}

fn millis(seconds: u64) -> Option<u64> {
    seconds.checked_mul(1000)
}

impl LimitsTable {
    /// The values of `limits.v1.json` this build was signed with.
    pub const LOCKED: LimitsTable = LimitsTable {
        schema_version: 1,
        wire: WireLimits {
            control_envelope_max_bytes: 262_144,
            mcp_request_max_bytes: 524_288,
            non_streaming_payload_max_bytes: 524_288,
            service_envelope_max_bytes: 4_194_304,
        },
        billing: BillingLimits {
            hold_ttl_ms: 1_500_000,
            document_hold_ttl_ms: 900_000,
            settle_first_retry_delay_s: 120,
            settle_retry_delay_s: 1800,
            cron_period_s: 300,
            stream_grace_s: 180,
            settle_delivery_timeout_ms: 10_000,
            settle_queue_batch_timeout_s: 10,
            catalog_cache_ttl_ms: 30_000,
            catalog_unknown_refresh_cooldown_ms: 5000,
            route_circuit_breaker: RouteCircuitBreaker {
                window_ms: 1_800_000,
                consecutive_violations: 3,
                window_violations: 5,
            },
            subscription_prices_fen: SubscriptionPricesFen { lite: 9800, pro: 29_800, max: 59_600 },
        },
        auth: AuthLimits {
            platform_access_clock_tolerance_s: 60,
            mcp_access_clock_tolerance_s: 0,
            upload_consent_clock_tolerance_s: 5,
        },
        timeouts: TimeoutLimits {
            cloud_job_max_wall_s: 1800,
            workflow_step_max_wall_s: 1800,
            workflow_run_max_wall_s: 3600,
            document_max_wall_s: 3600,
            document_default_wall_s: 600,
            sandbox_max_wall_s: 3600,
            document_deadline_ms: 480_000,
            relay_wait_ms: 120_000,
            relay_upstream_wait_ms: 600_000,
            relay_read_s: 1000,
            model_headers_ms: 300_000,
            model_chunk_ms: 900_000,
            runner_first_fetch_startup_ms: 300_000,
        },
        archive: ArchiveLimits {
            message_text_max_bytes: 262_144,
            turn_json_max_bytes: 1_048_576,
            attachment_max_bytes: 20_971_520,
            attachments_per_turn_max: 8,
            multipart_overhead_bytes: 1_048_576,
        },
    };

    /// Decodes a `limits.v1.json` document. Unknown fields are refused (STRICT_CLOSED).
    pub fn decode(bytes: &[u8]) -> Result<Self, DomainError> {
        serde_json::from_slice(bytes).map_err(|_| DomainError::ContractIncompatible)
    }

    /// Checks every relation `loadLimits` checks, in the same order.
    pub fn validate(&self) -> Result<(), LimitsViolation> {
        let fail = |pointer: &'static str, relation: LimitRelation| LimitsViolation { pointer, relation };
        let overflow = |pointer: &'static str| fail(pointer, LimitRelation::Overflow);
        if self.schema_version != 1 {
            return Err(fail("/schema_version", LimitRelation::SchemaVersion));
        }
        let billing = &self.billing;
        let timeouts = &self.timeouts;
        let first_retry = millis(billing.settle_first_retry_delay_s).ok_or(overflow("/billing"))?;
        let retry = millis(billing.settle_retry_delay_s).ok_or(overflow("/billing"))?;
        let cron = millis(billing.cron_period_s).ok_or(overflow("/billing"))?;
        let delivery = billing.settle_delivery_timeout_ms;
        let batch = millis(billing.settle_queue_batch_timeout_s)
            .and_then(|batch| batch.checked_add(delivery))
            .ok_or(overflow("/billing"))?;
        let stream = millis(billing.stream_grace_s)
            .and_then(|grace| sum(&[timeouts.relay_wait_ms, timeouts.relay_upstream_wait_ms, grace]))
            .ok_or(overflow("/timeouts"))?;

        if !(0 < first_retry && first_retry <= retry) {
            return Err(fail("/billing/settle_first_retry_delay_s", LimitRelation::L1));
        }
        let l2 = sum(&[stream, delivery, batch, first_retry, batch]).ok_or(overflow("/billing/hold_ttl_ms"))?;
        if l2 >= billing.hold_ttl_ms {
            return Err(fail("/billing/hold_ttl_ms", LimitRelation::L2));
        }
        let l3 = sum(&[stream, cron, delivery]).ok_or(overflow("/billing/hold_ttl_ms"))?;
        if l3 >= billing.hold_ttl_ms {
            return Err(fail("/billing/hold_ttl_ms", LimitRelation::L3));
        }
        let l4 =
            sum(&[timeouts.document_deadline_ms, cron, delivery]).ok_or(overflow("/billing/document_hold_ttl_ms"))?;
        if l4 >= billing.document_hold_ttl_ms {
            return Err(fail("/billing/document_hold_ttl_ms", LimitRelation::L4));
        }
        if timeouts.document_default_wall_s > timeouts.document_max_wall_s {
            return Err(fail("/timeouts/document_default_wall_s", LimitRelation::DefaultWithinMax));
        }
        let relay_read = millis(timeouts.relay_read_s).ok_or(overflow("/timeouts/relay_read_s"))?;
        let relay_wait = timeouts
            .relay_wait_ms
            .checked_add(timeouts.relay_upstream_wait_ms)
            .ok_or(overflow("/timeouts/relay_read_s"))?;
        if relay_read <= timeouts.model_chunk_ms.max(relay_wait) {
            return Err(fail("/timeouts/relay_read_s", LimitRelation::RelayReadCoversWaits));
        }
        let consent = self.auth.upload_consent_clock_tolerance_s.checked_add(55);
        if consent.is_none_or(|consent| consent > 60) {
            return Err(fail("/auth/upload_consent_clock_tolerance_s", LimitRelation::UploadConsentTolerance));
        }
        match archive_request_max_bytes(&self.archive) {
            Some(bytes) if bytes <= MAX_SAFE_INTEGER => Ok(()),
            _ => Err(fail("/archive", LimitRelation::ArchiveRequestSize)),
        }
    }

    /// Validates the table and wraps it for dispatch.
    pub fn check(self) -> Result<CheckedLimits, LimitsViolation> {
        self.validate()?;
        Ok(CheckedLimits(self))
    }
}

/// Largest archive upload: the turn JSON, every attachment at its maximum and the multipart frame.
fn archive_request_max_bytes(archive: &ArchiveLimits) -> Option<u64> {
    archive
        .attachment_max_bytes
        .checked_mul(archive.attachments_per_turn_max)
        .and_then(|attachments| sum(&[archive.turn_json_max_bytes, attachments, archive.multipart_overhead_bytes]))
}

/// A limits table whose relations hold. Only [`LimitsTable::check`] creates one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckedLimits(LimitsTable);

impl CheckedLimits {
    /// The locked table, checked.
    pub fn locked() -> Result<Self, LimitsViolation> {
        LimitsTable::LOCKED.check()
    }

    pub const fn table(&self) -> &LimitsTable {
        &self.0
    }

    /// Largest archive upload in bytes.
    pub fn archive_request_max_bytes(&self) -> u64 {
        // The check proved this sum exists and is a safe integer.
        archive_request_max_bytes(&self.0.archive).unwrap_or(MAX_SAFE_INTEGER)
    }

    /// The body size limit of a payload class.
    pub fn payload_limit(&self, class: crate::tools::PayloadClass) -> u64 {
        use crate::tools::PayloadClass;
        let wire = &self.0.wire;
        match class {
            PayloadClass::Control => wire.control_envelope_max_bytes,
            PayloadClass::NonStreaming => wire.non_streaming_payload_max_bytes,
            PayloadClass::ServiceEnvelope => wire.service_envelope_max_bytes,
            PayloadClass::ArchiveTurn => self.0.archive.turn_json_max_bytes,
        }
    }

    /// Refuses a body larger than its class allows.
    pub fn check_payload(&self, class: crate::tools::PayloadClass, bytes: u64) -> Result<(), PayloadRejection> {
        let limit = self.payload_limit(class);
        if bytes > limit { Err(PayloadRejection::PayloadTooLarge { limit, actual: bytes }) } else { Ok(()) }
    }

    /// Refuses a chat archive turn whose texts or attachments exceed the archive limits.
    pub fn check_archive_turn(&self, message_texts: &[u64], attachments: &[u64]) -> Result<(), PayloadRejection> {
        let archive = &self.0.archive;
        if let Some(actual) = message_texts.iter().copied().find(|bytes| *bytes > archive.message_text_max_bytes) {
            return Err(PayloadRejection::MessageTextTooLarge { limit: archive.message_text_max_bytes, actual });
        }
        let count = u64::try_from(attachments.len()).unwrap_or(u64::MAX);
        if count > archive.attachments_per_turn_max {
            return Err(PayloadRejection::TooManyAttachments {
                limit: archive.attachments_per_turn_max,
                actual: count,
            });
        }
        match attachments.iter().copied().find(|bytes| *bytes > archive.attachment_max_bytes) {
            Some(actual) => Err(PayloadRejection::AttachmentTooLarge { limit: archive.attachment_max_bytes, actual }),
            None => Ok(()),
        }
    }

    /// Refuses a cloud job budget longer than a cloud job may run.
    pub fn check_job_wall_clock(&self, seconds: u64) -> Result<(), PayloadRejection> {
        let limit = self.0.timeouts.cloud_job_max_wall_s;
        if seconds > limit { Err(PayloadRejection::WallClockTooLong { limit, actual: seconds }) } else { Ok(()) }
    }
}
