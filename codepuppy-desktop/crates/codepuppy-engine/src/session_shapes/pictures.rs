//! The picture a call has the cloud make. What came of it stands in the answer of the tool and, where there is none, in
//! the failure the extension puts with it.

use codepuppy_contracts::entities::{RequestId, ToolAuthority};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_session::tool_display::ToolCallStatus;
use codepuppy_session::{MadePicture, NotSaved, PictureOutcome, PictureRefusal};
use serde_json::Value;

use super::{ToolReport, answer_of, text};

/// The tool that makes them (`CLOUD_NATIVE_TOOLS`).
const PICTURE_TOOL: &str = "cloud_image_generate";
/// The member of the metadata the extension writes a failure of the cloud to (`packages/ext/src/cloud-tools.ts`).
const FAILURE_KEY: &str = "codepuppyCloudFailure";

pub(super) fn picture_of(report: &ToolReport<'_>) -> Option<MadePicture> {
    let display = report.display?;
    let is_of_the_cloud = matches!(display.authority, ToolAuthority::CodepuppyCloud { .. });
    if !is_of_the_cloud || display.identity.name != PICTURE_TOOL {
        return None;
    }
    let told = |name| report.input.and_then(|input| text(input, name));
    let outcome = match report.status {
        ToolCallStatus::Pending | ToolCallStatus::Running => PictureOutcome::Asked,
        ToolCallStatus::Completed => saved(&answer_of(report.content?)?)?,
        ToolCallStatus::Error => failed(report.metadata?.get(FAILURE_KEY)?, told("output_path"))?,
        ToolCallStatus::Unknown | ToolCallStatus::NotRun => return None,
    };
    Some(MadePicture { prompt: told("prompt").unwrap_or_default().to_owned(), outcome })
}

/// What the host says once it has put the picture where it belongs (`ImageGenerationResult`).
fn saved(answer: &Value) -> Option<PictureOutcome> {
    let side = |name: &str| answer.get(name)?.as_u64().and_then(|side| u32::try_from(side).ok());
    Some(PictureOutcome::Saved {
        path: text(answer, "saved_path")?.to_owned(),
        digest: Sha256Digest::parse_hex(text(answer, "sha256")?).ok()?,
        pixels: side("width").zip(side("height")),
    })
}

/// What `failure` says (`CloudToolFailureV1`) of one that was to be saved as `named`. `None` when nobody knows whether it
/// was made.
fn failed(failure: &Value, named: Option<&str>) -> Option<PictureOutcome> {
    let code = text(failure, "code")?;
    match text(failure, "certainty").unwrap_or("not-run") {
        "not-run" if code == "cancelled" => Some(PictureOutcome::Cancelled),
        "not-run" => Some(PictureOutcome::Refused(PictureRefusal::of_code(code))),
        "charged-unsaved" => Some(PictureOutcome::Kept {
            request: RequestId::new(text(failure, "request_id")?).ok()?,
            why: NotSaved::of_code(code),
            said: text(failure, "message").unwrap_or_default().to_owned(),
            named: named.map(str::to_owned),
        }),
        _ => None,
    }
}
