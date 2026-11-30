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
  let pending: ToolCallProgress | undefined
  let running = false
  try {
    return await run((notification) => {
      const update = callProgress(notification)
      if (!active || signal.aborted || !report || !update) return
      pending = update
      if (running) return
      running = true
      void (async () => {
        while (active && !signal.aborted && pending) {
          const update = pending
          pending = undefined
          try {
            await report(update)
          } catch {
            // Progress is advisory: a callback failure cannot replace the tool's outcome.
          }
        }
        running = false
      })()
    })
  } finally {
    active = false
    pending = undefined
  }
}
