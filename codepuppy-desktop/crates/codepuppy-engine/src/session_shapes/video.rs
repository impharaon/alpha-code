//! How far a tool is that works on a video (`packages/schema/src/codepuppy-video-progress.ts`).

use codepuppy_session::tool_display::{ToolCallStatus, VideoPhase, VideoProgress, VideoUnit};
use serde::Deserialize;
use serde_json::Value;

/// The member of a tool call's metadata that says it.
pub(crate) const VIDEO_PROGRESS_KEY: &str = "codepuppy.video.progress";

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Preparing,
    Decoding,
    Transcribing,
    Diarizing,
    Frames,
    Exporting,
    Uploading,
    Understanding,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Unit {
    Bytes,
    Ms,
    Items,
}

#[derive(Deserialize)]
struct Progress {
    phase: Phase,
    completed: u64,
    total: Option<u64>,
    unit: Unit,
}

/// How far the call is while it goes on; `None` when it does not say so in the form it is written in.
pub(super) fn video_progress(metadata: Option<&Value>, status: ToolCallStatus) -> Option<VideoProgress> {
    let told = metadata?.get(VIDEO_PROGRESS_KEY).filter(|_| status == ToolCallStatus::Running)?;
    let Progress { phase, completed: done, total, unit } = Progress::deserialize(told).ok()?;
    let phase = match phase {
        Phase::Preparing => VideoPhase::Preparing,
        Phase::Decoding => VideoPhase::Decoding,
        Phase::Transcribing => VideoPhase::Transcribing,
        Phase::Diarizing => VideoPhase::Diarizing,
        Phase::Frames => VideoPhase::Frames,
        Phase::Exporting => VideoPhase::Exporting,
        Phase::Uploading => VideoPhase::Uploading,
        Phase::Understanding => VideoPhase::Understanding,
    };
    let unit = match unit {
        Unit::Bytes => VideoUnit::Bytes,
        Unit::Ms => VideoUnit::Millis,
        Unit::Items => VideoUnit::Items,
    };
    total.is_none_or(|total| done <= total).then_some(VideoProgress { phase, done, total, unit })
}
