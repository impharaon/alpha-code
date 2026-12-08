import { markStartupTimeline } from "./startup-timeline"

/**
 * #2000: how long a conversation switch takes, from the click that opens it to the first frame painted with it. The click
 * site starts it; the session page ends it once the conversation is in the store (at once when it already was).
 */
let pending: { sessionID: string; started: number } | undefined

export function sessionSwitchStarted(sessionID: string, now = performance.now()) {
  pending = { sessionID, started: now }
}

type Frame = (run: () => void) => unknown

export function sessionSwitchShown(
  sessionID: string,
  cached: boolean,
  input: { frame?: Frame; now?: () => number; mark?: typeof markStartupTimeline } = {},
) {
  const switching = pending
  if (switching?.sessionID !== sessionID) return
  pending = undefined
  const frame = input.frame ?? ((run) => requestAnimationFrame(run))
  const now = input.now ?? (() => performance.now())
  const mark = input.mark ?? markStartupTimeline
  // The second frame callback runs once the frame that drew the conversation has been painted.
  frame(() => frame(() => mark("renderer.session_switch.painted", { durationMs: Math.round(now() - switching.started), cached })))
}
