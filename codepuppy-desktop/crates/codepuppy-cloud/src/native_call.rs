//! A model's call of a first-party tool as a [`CloudToolCall`], with the input rules of
//! `packages/ui-mac/src/main/cloud-native-tools.ts`. What the cloud checks itself is left to it.

use serde_json::{Map, Value};

use codepuppy_contracts::entities::CloudJobId;

use crate::tools::{CloudToolCall, FirstPartyCloudTool};

/// Longest `task` an account status call may name.
const MAX_TASK_CHARS: usize = 128;
/// Longest job id a call may name.
const MAX_JOB_ID_BYTES: usize = 128;

/// Why a call's input cannot be sent, in words the model can act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{message}")]
pub struct InputRefusal {
    pub code: &'static str,
    pub message: &'static str,
}

const fn invalid(message: &'static str) -> InputRefusal {
    InputRefusal { code: "invalid-input", message }
}

impl CloudToolCall {
    /// The call `tool` makes for the model's `input` (a JSON object, or nothing).
    pub fn from_model_input(tool: FirstPartyCloudTool, input: &[u8]) -> Result<Self, InputRefusal> {
        let input: Option<Map<String, Value>> =
            serde_json::from_slice(input).map_err(|_| invalid("the input must be a JSON object"))?;
        let mut input = input.unwrap_or_default();
        let body = |input: &Map<String, Value>| {
            serde_json::to_vec(input).map_err(|_| invalid("the input must be a JSON object"))
        };
        match tool {
            FirstPartyCloudTool::WebSearch
            | FirstPartyCloudTool::WebFetch
            | FirstPartyCloudTool::Vision
            | FirstPartyCloudTool::Decide => Ok(Self::new(tool, body(&input)?)),
            FirstPartyCloudTool::ImageGenerate => {
                if input.remove("output_path").is_some_and(|path| !path.is_null() && path != "") {
                    // Nothing is generated, and nothing charged, that could not be put there.
                    return Err(InputRefusal {
                        code: "output-path-unavailable",
                        message: "this build cannot save the generated image; call without output_path",
                    });
                }
                input.retain(|name, _| name == "prompt");
                Ok(Self::new(tool, body(&input)?))
            }
            FirstPartyCloudTool::AccountStatus => {
                let task = match input.remove("task") {
                    None => None,
                    Some(Value::String(task)) if task.chars().count() <= MAX_TASK_CHARS => Some(task),
                    Some(_) => return Err(invalid("task must be a short string")),
                };
                let task = task.filter(|task| !task.is_empty());
                Ok(Self { task, ..Self::new(tool, Vec::new()) })
            }
            FirstPartyCloudTool::Dispatch => {
                if input.get("kind").and_then(Value::as_str) == Some("image-generation") {
                    return Err(InputRefusal {
                        code: "image_generation_is_sync",
                        message: "image generation is not a cloud task; call cloud_image_generate instead",
                    });
                }
                let budget = input.get("budget").and_then(|budget| budget.get("max_wall_clock_sec"));
                let wall_clock_s = budget.and_then(Value::as_u64);
                Ok(Self { wall_clock_s, ..Self::new(tool, body(&input)?) })
            }
            FirstPartyCloudTool::Status | FirstPartyCloudTool::Cancel => {
                let named = input.get("job_id").and_then(Value::as_str).filter(|id| {
                    id.len() <= MAX_JOB_ID_BYTES
                        && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
                });
                let job = named.and_then(|id| CloudJobId::new(id).ok()).ok_or(invalid("job_id is required"))?;
                Ok(Self { job: Some(job), ..Self::new(tool, Vec::new()) })
            }
            FirstPartyCloudTool::VideoUnderstand => {
                Err(invalid("a video question names a local clip; ask it from the app"))
            }
        }
    }
}
