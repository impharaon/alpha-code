//! An error of the SDK as the fields of the engine's own error of the same kind (`AIError.reason` in
//! `packages/ai/src/schema/errors.ts`).

use std::error::Error;
use std::time::Duration;

use opencode_ai::{AiError, AiErrorReason};
use serde_json::{Value, json};

/// The answer the error is about is not among the fields: the engine received it and names it itself.
pub fn describe(error: &AiError) -> Value {
    let mut fields = match error.reason() {
        AiErrorReason::RateLimit { retry_after, rate_limit } => {
            json!({ "_tag": "RateLimit", "retryAfterMs": millis(*retry_after), "rateLimit": rate_limit })
        }
        AiErrorReason::QuotaExceeded { retry_after } => {
            json!({ "_tag": "QuotaExceeded", "retryAfterMs": millis(*retry_after) })
        }
        AiErrorReason::ContextOverflow => json!({ "_tag": "ContextOverflow" }),
        AiErrorReason::PayloadTooLarge => json!({ "_tag": "PayloadTooLarge" }),
        AiErrorReason::MediaLimit => json!({ "_tag": "MediaLimit" }),
        AiErrorReason::InvalidReasoning => json!({ "_tag": "InvalidReasoning" }),
        AiErrorReason::InvalidRequest { parameter } => json!({ "_tag": "InvalidRequest", "parameter": parameter }),
        AiErrorReason::Authentication => json!({ "_tag": "Authentication" }),
        AiErrorReason::ContentFilter => json!({ "_tag": "ContentFilter" }),
        AiErrorReason::Provider { problem, retry_after } => {
            json!({ "_tag": "Provider", "problem": problem, "retryAfterMs": millis(*retry_after) })
        }
        AiErrorReason::InvalidOutput { route } => json!({ "_tag": "InvalidOutput", "route": route }),
        AiErrorReason::Timeout { scope, timeout, operation, url } => {
            json!({ "_tag": "Timeout", "scope": scope, "timeoutMs": millis(*timeout), "operation": operation, "url": url })
        }
        AiErrorReason::Network { transport, operation, url, phase, delivery, recovery } => json!({
            "_tag": "Network", "transport": transport, "operation": operation, "url": url, "phase": phase, "delivery": delivery,
            "recovery": recovery,
        }),
        AiErrorReason::Unsupported { operation, provider, route } => {
            json!({ "_tag": "Unsupported", "operation": operation, "provider": provider, "route": route })
        }
        AiErrorReason::ProviderConfiguration { provider } => {
            json!({ "_tag": "ProviderConfiguration", "provider": provider })
        }
        AiErrorReason::Incomplete { finish } => json!({ "_tag": "Incomplete", "finish": finish }),
        AiErrorReason::JobIncomplete { state, job_id } => {
            json!({ "_tag": "JobIncomplete", "state": state, "jobId": job_id })
        }
        // The enum may grow. `unknown` is what both SDKs call a failure nobody classified.
        _ => json!({ "_tag": "Provider", "problem": "unknown" }),
    };
    if let Value::Object(fields) = &mut fields {
        fields.insert("message".into(), error.message().into());
        fields.insert("code".into(), error.code().into());
        fields.insert("body".into(), error.body().into());
        fields.insert("cause".into(), error.source().map(ToString::to_string).into());
        fields.retain(|_, value| !value.is_null());
    }
    fields
}

fn millis(duration: Option<Duration>) -> Option<u64> {
    duration.map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
}
