//! Domain-owned classification of cloud tool call failures (I-46).
//!
//! `codepuppy-cloud` alone decides what is known about a call's execution certainty (definitely
//! not run, already ran and charged but unsaved, ran with answer lost, or outcome unknown) and
//! what next action is allowed. Adapters and extensions present this classification verbatim
//! without inventing retry counts or falsely claiming a paid call did not run.

use codepuppy_contracts::entities::RequestId;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::DomainError;
use crate::activity::RunActivity;
use crate::artifact::{ArtifactRef, GeneratedImage};
use crate::delivery::Delivery;
use crate::jobs::{CloudFailure, DispatchOutcome};
use crate::tools::FirstPartyCloudTool;

/// What is known about whether the cloud ran and charged a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallCertainty {
    /// The cloud definitely did not run this call; nothing was charged.
    NotRun,
    /// The cloud ran and charged the call, but its output could not be saved locally.
    ChargedUnsaved,
    /// The cloud ran the call, but its answer was lost.
    RanResultLost,
    /// It is unknown whether the cloud ran or charged this call.
    OutcomeUnknown,
}

/// Which follow-up tool, if any, the model should call next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CloudCallNext {
    None,
    CodepuppyAccess,
    CloudAccountStatus,
}

/// Domain-classified failure of a first-party cloud tool call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudCallFailure {
    pub certainty: CallCertainty,
    pub code: String,
    pub status: Option<u16>,
    pub message: String,
    pub retryable: bool,
    pub request_id: Option<RequestId>,
    pub next: CloudCallNext,
}

/// How it is by now with an image that was paid for and not saved at first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnsavedImage {
    /// It was saved since, from its project on.
    Here { path: String },
    /// What was paid for is kept until it is here, and so far it is.
    Owed(Delivery),
    /// Nothing of it is kept any more, or the account is not here that paid for it. If it was saved since, this is where it
    /// lies and what it is.
    LetGo { place: Option<(String, Option<Sha256Digest>)> },
}

impl UnsavedImage {
    /// The image of `request`, of which [`CloudCallFailure::unsaved_image`] `said` that it is not saved, and that was asked
    /// to be at `named`. `runs` are those of the account that is signed in.
    pub fn of(request: &RequestId, runs: &[RunActivity], said: &str, named: Option<&str>) -> Self {
        let Some(run) = runs.iter().find(|run| run.request_id == *request) else {
            return Self::LetGo { place: CloudCallFailure::place_of_unsaved(said, named) };
        };
        match (run.delivery, run.saved_files.first()) {
            (Some(Delivery::Saved), Some(path)) => Self::Here { path: path.clone() },
            (Some(delivery), _) => Self::Owed(delivery),
            (None, _) => Self::LetGo { place: None },
        }
    }
}

/// What stands before the name the cloud has for an image that was not saved.
const KEPT_AS: &str = "; the cloud keeps it as ";
/// What stands between that name and what the image is.
const DIGEST_IS: &str = " (sha256 ";

fn kept_as(image: &ArtifactRef) -> String {
    let digest = image.sha256().map(|digest| format!("{DIGEST_IS}{})", digest.to_hex()));
    format!("{KEPT_AS}{}{}", image.id(), digest.unwrap_or_default())
}

impl CloudCallFailure {
    fn refusal_parts(refusal: &CloudFailure) -> (&str, Option<u16>, CloudCallNext, bool) {
        let (code, status) = match refusal {
            CloudFailure::Unauthorized => ("not-authenticated", Some(401)),
            CloudFailure::PaymentRequired { code } => (code.as_deref().unwrap_or("payment-required"), Some(402)),
            CloudFailure::Forbidden => ("forbidden", Some(403)),
            CloudFailure::NotFound => ("not-found", Some(404)),
            CloudFailure::Conflict => ("conflict", Some(409)),
            CloudFailure::RateLimited => ("rate-limited", Some(429)),
            CloudFailure::InvalidRequest { code } => (code.as_deref().unwrap_or("invalid-request"), Some(400)),
            CloudFailure::ContractIncompatible => ("contract-incompatible", None),
        };
        let next = match refusal {
            CloudFailure::Unauthorized => CloudCallNext::CodepuppyAccess,
            CloudFailure::PaymentRequired { .. } => CloudCallNext::CloudAccountStatus,
            _ if code.starts_with("account_") => CloudCallNext::CloudAccountStatus,
            _ => CloudCallNext::None,
        };
        (code, status, next, *refusal == CloudFailure::RateLimited)
    }

    /// Classifies a definite cloud refusal (nothing ran or was charged).
    pub fn from_refusal(id: &RequestId, refusal: &CloudFailure) -> Self {
        let (code, status, next, retryable) = Self::refusal_parts(refusal);
        Self {
            certainty: CallCertainty::NotRun,
            code: code.to_owned(),
            status,
            message: refusal.to_string(),
            retryable,
            request_id: Some(id.clone()),
            next,
        }
    }

    /// Classifies a refusal received on a repeated attempt when an earlier attempt under `id`
    /// already had an unknown outcome: the refusal applies only to this repeat check, and the
    /// operation itself remains `OutcomeUnknown` with `id` (I-46).
    pub fn from_refusal_after_unknown(id: &RequestId, refusal: &CloudFailure) -> Self {
        let (code, status, next, _) = Self::refusal_parts(refusal);
        Self {
            certainty: CallCertainty::OutcomeUnknown,
            code: code.to_owned(),
            status,
            message: format!(
                "{refusal}; an earlier sending of this call under {} had an unknown outcome and may already be running",
                id.as_str()
            ),
            retryable: false,
            request_id: Some(id.clone()),
            next,
        }
    }

    /// Classifies a non-success [`DispatchOutcome`]; returns `None` for `Answered` and `Accepted`.
    pub fn from_dispatch(tool: FirstPartyCloudTool, outcome: &DispatchOutcome, looked_up: bool) -> Option<Self> {
        match outcome {
            DispatchOutcome::Answered { .. } | DispatchOutcome::Accepted { .. } => None,
            DispatchOutcome::Refused { request_id, failure, prior_unconfirmed: false } => {
                Some(Self::from_refusal(request_id, failure))
            }
            DispatchOutcome::Refused { request_id, failure, prior_unconfirmed: true } => {
                Some(Self::from_refusal_after_unknown(request_id, failure))
            }
            DispatchOutcome::Unconfirmed { request_id, .. } if tool.is_billable() => Some(Self {
                certainty: CallCertainty::OutcomeUnknown,
                code: String::from("outcome-unknown"),
                status: None,
                message: String::from(if looked_up {
                    "the cloud did not answer and may have run this call; it is looked up, so do not send it again"
                } else {
                    "the cloud did not answer and may have run and charged this call. Its outcome cannot be looked up \
                     and it is not sent again; ask the user to check the account's usage before asking for it anew"
                }),
                retryable: false,
                request_id: Some(request_id.clone()),
                next: CloudCallNext::None,
            }),
            DispatchOutcome::Unconfirmed { request_id, .. } => Some(Self {
                certainty: CallCertainty::NotRun,
                code: String::from("unreachable"),
                status: None,
                message: String::from("the cloud did not answer; nothing was charged"),
                retryable: true,
                request_id: Some(request_id.clone()),
                next: CloudCallNext::None,
            }),
            DispatchOutcome::NotReceived { request_id } => Some(Self {
                certainty: CallCertainty::NotRun,
                code: String::from("not-received"),
                status: None,
                message: String::from("the cloud never received this call; nothing was charged"),
                retryable: true,
                request_id: Some(request_id.clone()),
                next: CloudCallNext::None,
            }),
            DispatchOutcome::ReceivedWithoutResult { request_id } => Some(Self {
                certainty: CallCertainty::RanResultLost,
                code: String::from("result-lost"),
                status: None,
                message: String::from("the cloud ran this call, but its answer was lost"),
                retryable: false,
                request_id: Some(request_id.clone()),
                next: CloudCallNext::None,
            }),
            DispatchOutcome::DiscardedStaleEpoch { request_id } => Some(Self::account_changed(Some(request_id))),
            DispatchOutcome::CancelledBeforeSend => Some(Self::cancelled_before_send()),
        }
    }

    /// Classifies a domain error returned before or during a tool call.
    ///
    /// Every variant is named explicitly: `NotRun` is assigned ONLY to errors that are guaranteed
    /// to occur before any network send; every post-send or ambiguous error reports `OutcomeUnknown`
    /// with the request id whenever available (I-46).
    pub fn from_domain_error(error: &DomainError) -> Self {
        match error {
            DomainError::Refused(refusal) => {
                let (code, status, next, retryable) = Self::refusal_parts(refusal);
                Self {
                    certainty: CallCertainty::NotRun,
                    code: code.to_owned(),
                    status,
                    message: refusal.to_string(),
                    retryable,
                    request_id: None,
                    next,
                }
            }
            DomainError::Envelope(refusal) => Self::not_run(refusal.code(), refusal.to_string()),
            DomainError::ProjectConsentMissing => Self::not_run("project-consent-required", error.to_string()),
            DomainError::UploadConsentMissing => Self::not_run("upload-consent-required", error.to_string()),
            DomainError::UploadChanged => Self::not_run("upload-changed", error.to_string()),
            DomainError::Payload(_) | DomainError::InvalidCall | DomainError::InvalidIdentifier(_) => {
                Self::not_run("invalid-input", error.to_string())
            }
            DomainError::Limits(_) => Self::not_run("invalid-limits", error.to_string()),
            DomainError::AuthModeMismatch { .. } => Self::not_run("auth-mode-mismatch", error.to_string()),
            DomainError::CorruptState => Self::not_run("corrupt-state", error.to_string()),
            DomainError::TicketExpired => Self::not_run("ticket-expired", error.to_string()),
            DomainError::DuplicateRequestId(_) => Self::not_run("duplicate-request-id", error.to_string()),
            DomainError::Storage(_) => Self::not_run_retryable("storage-failed", error.to_string()),
            DomainError::StorageUnconfirmed => Self::not_run_retryable("storage-unconfirmed", error.to_string()),
            DomainError::StaleEpoch => Self::account_changed(None),
            DomainError::JobConflict { request_id, .. } => {
                Self::unknown("job-conflict", error.to_string(), Some(request_id))
            }
            DomainError::ResultInArtifact { .. } => Self::unknown("result-in-artifact", error.to_string(), None),
            DomainError::Unreachable => Self::unknown("unreachable", error.to_string(), None),
            DomainError::ContractIncompatible => Self::contract_mismatch(None),
            DomainError::UnknownRequest => Self::unknown("unknown-request", error.to_string(), None),
            DomainError::UnknownJob => Self::unknown("unknown-job", error.to_string(), None),
            DomainError::InvalidState => Self::unknown("invalid-state", error.to_string(), None),
        }
    }

    /// An answer from the cloud did not match its contract; never classified as `NotRun`.
    pub fn contract_mismatch(id: Option<&RequestId>) -> Self {
        Self::unknown("contract-incompatible", String::from("the cloud answer does not match its contract"), id)
    }

    /// A failure whose execution or billing status is unknown; never retryable automatically.
    pub fn unknown(code: &str, message: String, id: Option<&RequestId>) -> Self {
        Self {
            certainty: CallCertainty::OutcomeUnknown,
            code: code.to_owned(),
            status: None,
            message,
            retryable: false,
            request_id: id.cloned(),
            next: CloudCallNext::None,
        }
    }

    /// The call was cancelled before anything left this machine; nothing was sent or charged.
    pub fn cancelled_before_send() -> Self {
        Self::not_run("cancelled", String::from("the cloud call was cancelled before it was sent"))
    }

    /// A free call was answered with a document that cannot be read. One that was paid for is a lost result.
    pub fn unreadable_answer(id: &RequestId) -> Self {
        Self {
            request_id: Some(id.clone()),
            ..Self::not_run("contract-incompatible", String::from("the cloud answer does not match its contract"))
        }
    }

    /// A paid image was generated and charged, but saving it locally failed.
    pub fn unsaved_image(code: &str, why: &str, image: &ArtifactRef, id: &RequestId) -> Self {
        Self {
            certainty: CallCertainty::ChargedUnsaved,
            code: code.to_owned(),
            status: None,
            message: format!("the image was generated and charged, but not saved: {why}{}", kept_as(image)),
            retryable: false,
            request_id: Some(id.clone()),
            next: CloudCallNext::None,
        }
    }

    /// Where the image that `said` tells is not saved lies once it is, from its project on, and what it is: at the place
    /// `named` for it, or at that of its own. `said` is what [`Self::unsaved_image`] says. Something else can lie at a
    /// place that was named, so nobody knows one of an image that could not be told from it.
    pub fn place_of_unsaved(said: &str, named: Option<&str>) -> Option<(String, Option<Sha256Digest>)> {
        let kept = said.rsplit_once(KEPT_AS)?.1;
        let (artifact, digest) = match kept.split_once(DIGEST_IS) {
            Some((artifact, digest)) => (artifact, Some(Sha256Digest::parse_hex(digest.strip_suffix(')')?).ok()?)),
            None => (kept, None),
        };
        let is_name = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
        if !artifact.starts_with("art_") || !artifact.bytes().all(is_name) {
            return None;
        }
        match named.filter(|named| !named.is_empty()) {
            Some(named) => digest.map(|digest| (named.replace('\\', "/"), Some(digest))),
            None => Some((GeneratedImage::path_of(artifact), digest)),
        }
    }

    /// A paid image was generated and charged, but the account changed before it could be saved here.
    pub fn unsaved_image_account_changed(image: &ArtifactRef, id: &RequestId) -> Self {
        Self {
            certainty: CallCertainty::ChargedUnsaved,
            code: String::from("account-changed"),
            status: None,
            message: format!(
                "the image was generated and charged, but not saved here because the account changed{}",
                kept_as(image)
            ),
            retryable: false,
            request_id: Some(id.clone()),
            next: CloudCallNext::CodepuppyAccess,
        }
    }

    /// A paid image call answered 2xx, but the answer could not be decoded.
    pub fn unusable_image_answer(id: &RequestId) -> Self {
        Self {
            certainty: CallCertainty::RanResultLost,
            code: String::from("contract-incompatible"),
            status: None,
            message: String::from("the image was generated and charged, but its answer could not be read"),
            retryable: false,
            request_id: Some(id.clone()),
            next: CloudCallNext::None,
        }
    }

    /// The account changed while the call was in flight; the operation is frozen.
    pub fn account_changed(id: Option<&RequestId>) -> Self {
        Self {
            certainty: CallCertainty::OutcomeUnknown,
            code: String::from("account-changed"),
            status: None,
            message: String::from("the account changed while the call was on its way"),
            retryable: false,
            request_id: id.cloned(),
            next: CloudCallNext::CodepuppyAccess,
        }
    }

    fn not_run(code: &str, message: String) -> Self {
        Self {
            certainty: CallCertainty::NotRun,
            code: code.to_owned(),
            status: None,
            message,
            retryable: false,
            request_id: None,
            next: CloudCallNext::None,
        }
    }

    fn not_run_retryable(code: &str, message: String) -> Self {
        Self { retryable: true, ..Self::not_run(code, message) }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::AmbiguousCause;

    use super::*;

    fn req() -> RequestId {
        RequestId::new("req_1").unwrap()
    }

    #[test]
    fn outcome_classification_distinguishes_charged_lost_unknown_and_not_run() {
        let image = |digest: Option<&str>| {
            let content = serde_json::json!({ "kind": "http-stream", "url": "/v1/cloud/artifacts/art_1/content" });
            let mut told = serde_json::json!({ "id": "art_1", "schemaVersion": 1, "size": 5, "contentRef": content });
            digest.into_iter().for_each(|digest| told["sha256"] = digest.into());
            ArtifactRef::decode(&told).unwrap()
        };
        let unsaved = CloudCallFailure::unsaved_image("disk", "disk full", &image(None), &req());
        assert_eq!((unsaved.certainty, unsaved.retryable), (CallCertainty::ChargedUnsaved, false));
        assert!(unsaved.message.contains("generated and charged, but not saved"));
        let own = |digest| Some((String::from(".codepuppy/runs/art_1/artifacts/image.png"), digest));
        assert_eq!(CloudCallFailure::place_of_unsaved(&unsaved.message, None), own(None));
        assert_eq!(
            CloudCallFailure::place_of_unsaved(&unsaved.message, Some("art/cat.png")),
            None,
            "it may be another"
        );
        let changed = CloudCallFailure::unsaved_image_account_changed(&image(None), &req());
        assert_eq!(CloudCallFailure::place_of_unsaved(&changed.message, None), own(None));
        let digest = Sha256Digest::hash_bytes(b"a cat");
        for told in [
            CloudCallFailure::unsaved_image("disk", "disk full", &image(Some(&digest.to_hex())), &req()),
            CloudCallFailure::unsaved_image_account_changed(&image(Some(&digest.to_hex())), &req()),
        ] {
            assert_eq!(CloudCallFailure::place_of_unsaved(&told.message, None), own(Some(digest)));
            let named = CloudCallFailure::place_of_unsaved(&told.message, Some("art\\cat.png"));
            assert_eq!(named, Some((String::from("art/cat.png"), Some(digest))));
        }
        for said in ["art_1", &unsaved.message.replace("art_1", "../../notes"), &unsaved.message.replace("art_1", "")] {
            assert_eq!(CloudCallFailure::place_of_unsaved(said, None), None, "{said}");
        }

        let lost = CloudCallFailure::from_dispatch(
            FirstPartyCloudTool::WebSearch,
            &DispatchOutcome::ReceivedWithoutResult { request_id: req() },
            true,
        )
        .unwrap();
        assert_eq!(
            (lost.certainty, lost.code.as_str(), lost.retryable),
            (CallCertainty::RanResultLost, "result-lost", false)
        );

        let unknown = CloudCallFailure::from_dispatch(
            FirstPartyCloudTool::Vision,
            &DispatchOutcome::Unconfirmed { request_id: req(), cause: AmbiguousCause::Timeout },
            false,
        )
        .unwrap();
        assert_eq!(
            (unknown.certainty, unknown.code.as_str(), unknown.retryable),
            (CallCertainty::OutcomeUnknown, "outcome-unknown", false)
        );

        let refused = CloudCallFailure::from_dispatch(
            FirstPartyCloudTool::WebSearch,
            &DispatchOutcome::Refused {
                request_id: req(),
                failure: CloudFailure::RateLimited,
                prior_unconfirmed: false,
            },
            false,
        )
        .unwrap();
        assert_eq!(
            (refused.certainty, refused.code.as_str(), refused.retryable),
            (CallCertainty::NotRun, "rate-limited", true)
        );

        let refused_after_unknown = CloudCallFailure::from_dispatch(
            FirstPartyCloudTool::Dispatch,
            &DispatchOutcome::Refused { request_id: req(), failure: CloudFailure::Forbidden, prior_unconfirmed: true },
            false,
        )
        .unwrap();
        assert_eq!(
            (
                refused_after_unknown.certainty,
                refused_after_unknown.code.as_str(),
                refused_after_unknown.retryable,
                refused_after_unknown.request_id,
            ),
            (CallCertainty::OutcomeUnknown, "forbidden", false, Some(req()))
        );

        let stale = CloudCallFailure::from_dispatch(
            FirstPartyCloudTool::ImageGenerate,
            &DispatchOutcome::DiscardedStaleEpoch { request_id: req() },
            false,
        )
        .unwrap();
        assert_eq!(
            (stale.certainty, stale.code.as_str(), stale.next, stale.retryable),
            (CallCertainty::OutcomeUnknown, "account-changed", CloudCallNext::CodepuppyAccess, false)
        );

        let unreadable_free = CloudCallFailure::unreadable_answer(&req());
        assert_eq!((unreadable_free.certainty, unreadable_free.request_id), (CallCertainty::NotRun, Some(req())));

        let paid_switched = CloudCallFailure::unsaved_image_account_changed(&image(None), &req());
        assert_eq!(
            (paid_switched.certainty, paid_switched.code.as_str(), paid_switched.next, paid_switched.retryable),
            (CallCertainty::ChargedUnsaved, "account-changed", CloudCallNext::CodepuppyAccess, false)
        );
        assert!(paid_switched.message.contains("art_1") && paid_switched.message.contains("not saved here"));

        let cancelled = CloudCallFailure::from_dispatch(
            FirstPartyCloudTool::ImageGenerate,
            &DispatchOutcome::CancelledBeforeSend,
            false,
        )
        .unwrap();
        assert_eq!(
            (cancelled.certainty, cancelled.code.as_str(), cancelled.retryable),
            (CallCertainty::NotRun, "cancelled", false)
        );
    }

    #[test]
    fn i46_from_domain_error_never_defaults_post_send_or_ambiguous_errors_to_not_run() {
        use codepuppy_contracts::entities::CloudJobId;
        use codepuppy_contracts::storage::StorageFailure;

        let job = CloudJobId::new("job_1").unwrap();
        let non_not_run = [
            DomainError::StaleEpoch,
            DomainError::Unreachable,
            DomainError::ContractIncompatible,
            DomainError::ResultInArtifact { artifact_id: String::from("art_1") },
            DomainError::UnknownRequest,
            DomainError::UnknownJob,
            DomainError::InvalidState,
            DomainError::JobConflict { request_id: req(), bound: job, reported: None },
        ];
        for error in &non_not_run {
            let classified = CloudCallFailure::from_domain_error(error);
            assert_eq!(classified.certainty, CallCertainty::OutcomeUnknown, "{error:?} must NEVER default to NotRun");
            assert!(!classified.retryable, "{error:?} must not be retryable");
        }
        let conflict = CloudCallFailure::from_domain_error(&non_not_run[7]);
        assert_eq!(conflict.request_id, Some(req()), "JobConflict must keep request_id");

        let pre_send = [
            DomainError::ProjectConsentMissing,
            DomainError::UploadConsentMissing,
            DomainError::UploadChanged,
            DomainError::InvalidCall,
            DomainError::CorruptState,
            DomainError::DuplicateRequestId(req()),
            DomainError::Storage(StorageFailure::StorageFull),
            DomainError::StorageUnconfirmed,
            DomainError::Refused(CloudFailure::PaymentRequired { code: None }),
        ];
        for error in &pre_send {
            let classified = CloudCallFailure::from_domain_error(error);
            assert_eq!(classified.certainty, CallCertainty::NotRun, "{error:?} happened before sending");
        }
        assert!(
            CloudCallFailure::from_domain_error(&DomainError::Storage(StorageFailure::StorageFull)).retryable,
            "pre-send storage full must allow retrying once space is freed"
        );
        let payment =
            CloudCallFailure::from_domain_error(&DomainError::Refused(CloudFailure::PaymentRequired { code: None }));
        assert_eq!((payment.code.as_str(), payment.next), ("payment-required", CloudCallNext::CloudAccountStatus));
        // What it lacks decides what the user is told to do.
        let code = String::from("account_wallet_insufficient");
        let refused = DomainError::Refused(CloudFailure::PaymentRequired { code: Some(code.clone()) });
        let wallet = CloudCallFailure::from_domain_error(&refused);
        assert_eq!((wallet.code, wallet.next), (code, CloudCallNext::CloudAccountStatus));
    }
}
