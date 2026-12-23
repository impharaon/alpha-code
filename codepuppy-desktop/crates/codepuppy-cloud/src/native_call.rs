//! A model's call of a first-party tool as a [`CloudToolCall`], with the input rules of
//! `packages/ui-mac/src/main/cloud-native-tools.ts`. What the cloud checks itself is left to it.

use serde::Deserialize;
use serde_json::{Map, Value};

use codepuppy_contracts::entities::CloudJobId;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::tools::{CloudToolCall, FirstPartyCloudTool, UploadIntent};
use crate::video_archive::{ClipRequest, SourceRange, VideoSource};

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
                let save_to = match input.remove("output_path") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(path)) => Some(path).filter(|path| !path.is_empty()),
                    Some(_) => return Err(invalid("output_path must be a string")),
                };
                input.retain(|name, _| name == "prompt");
                Ok(Self { save_to, ..Self::new(tool, body(&input)?) })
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
                let asked: VideoQuestion = serde_json::from_value(Value::Object(input))
                    .map_err(|_| invalid("a video question needs the path of a clip as its source, and a question"))?;
                if asked.question.is_empty() {
                    return Err(invalid("question must not be empty"));
                }
                let range = |range: AskedRange| SourceRange::new(range.start_ms, range.end_ms);
                let range = asked.range.map(range).transpose().map_err(|_| invalid("endMs must follow startMs"))?;
                let VideoClip::Path { path } = asked.source;
                Ok(Self {
                    clip: Some(ClipRequest { path, range }),
                    ..Self::video_question(&asked.question, asked.model.as_deref())
                })
            }
        }
    }

    /// The question `question` about a clip that [`Self::with_clip`] still has to put into it.
    pub fn video_question(question: &str, model: Option<&str>) -> Self {
        let mut body = serde_json::json!({ "schema_version": 1, "question": question });
        if let Some(model) = model {
            body["model"] = model.into();
        }
        Self::new(FirstPartyCloudTool::VideoUnderstand, body.to_string())
    }

    /// The question about the file `clip`, which lasts `duration_ms`. The file is uploaded whole, so a
    /// question about a part of it says so in words: the cloud takes the range of a question for the
    /// place of the upload in its source.
    pub fn with_clip(self, clip: &[u8], duration_ms: u64) -> Result<Self, InputRefusal> {
        let mut body: Map<String, Value> =
            serde_json::from_slice(&self.body).map_err(|_| invalid("the input must be a JSON object"))?;
        let range = SourceRange::new(0, duration_ms).map_err(|_| invalid("the clip has no length"))?;
        if let Some(part) = self.clip.as_ref().and_then(|clip| clip.range) {
            if part.end_ms() > duration_ms {
                return Err(invalid("the range reaches past the end of the clip"));
            }
            let question = body.get("question").and_then(Value::as_str).unwrap_or_default();
            let part = format!("Only from {} ms to {} ms of the video: {question}", part.start_ms(), part.end_ms());
            body.insert(String::from("question"), Value::from(part));
        }
        self.about(body, clip, range)
    }

    /// The question about `clip`, a file that was cut out of the part `range` of its source.
    pub fn with_cut(self, clip: &[u8], range: SourceRange) -> Result<Self, InputRefusal> {
        let body = serde_json::from_slice(&self.body).map_err(|_| invalid("the input must be a JSON object"))?;
        self.about(body, clip, range)
    }

    /// The question in `body` about `clip`, which is uploaded as the part `range` of its source.
    fn about(self, mut body: Map<String, Value>, clip: &[u8], range: SourceRange) -> Result<Self, InputRefusal> {
        let place = serde_json::json!({ "start_ms": range.start_ms(), "end_ms": range.end_ms() });
        body.insert(String::from("source_range"), place);
        let digest = Sha256Digest::hash_bytes(clip);
        let byte_size = u64::try_from(clip.len()).map_err(|_| invalid("the clip is too large"))?;
        Ok(Self {
            body: Value::Object(body).to_string().into_bytes(),
            uploads: vec![UploadIntent { digest, byte_size }],
            video: Some(VideoSource { digest, range }),
            ..self
        })
    }
}

/// The input of `cloud_video_understand` (`inputs.understand` of `video-mcp/contracts.ts`). A source
/// named by an id belongs to the media service of the app before this one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VideoQuestion {
    source: VideoClip,
    question: String,
    #[serde(default)]
    range: Option<AskedRange>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum VideoClip {
    Path { path: String },
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AskedRange {
    start_ms: u64,
    end_ms: u64,
}
