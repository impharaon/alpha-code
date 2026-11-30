import {
  MCP_PROGRESS_KEY,
  mcpProgress,
  VIDEO_PROGRESS_KEY,
  videoProgress,
  type ToolCallProgress,
} from "@opencode/schema/codepuppy-video-progress"

type Notification = { progress?: number; total?: number; message?: string; _meta?: Record<string, unknown> }

/** Code Puppy's video facts when the server sends them; otherwise the standard progress fields any server sends (I-02). */
function callProgress(notification: Notification): ToolCallProgress | undefined {
  const video = videoProgress(notification._meta?.[VIDEO_PROGRESS_KEY])
  if (video) return { [VIDEO_PROGRESS_KEY]: video }
  const standard = mcpProgress(notification)
  return standard && { [MCP_PROGRESS_KEY]: standard }
}

/** SDK request scope owns correlation. Never route by a server-supplied call ID. */
export async function withCallProgress<T>(
  signal: AbortSignal,
  report: ((update: ToolCallProgress) => Promise<void>) | undefined,
  run: (onprogress: (notification: Notification) => void) => Promise<T>,
) {
  let active = true
  let pending = Promise.resolve()
  try {
    return await run((notification) => {
      const update = callProgress(notification)
      if (!active || signal.aborted || !report || !update) return
      pending = pending.then(async () => {
        if (!signal.aborted) await report(update)
      })
    })
  } finally {
    active = false
    await pending
  }
}
