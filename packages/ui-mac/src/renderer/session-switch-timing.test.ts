// #2000: the switch mark measures click → the frame painted after the conversation is shown, once per click.
import { expect, test } from "bun:test"
import { sessionSwitchShown, sessionSwitchStarted } from "./session-switch-timing"

test("a switch is measured from the click to the second frame after the conversation is shown, once", () => {
  const frames: Array<() => void> = []
  const marks: unknown[] = []
  let clock = 0
  const input = { frame: (run: () => void) => frames.push(run), now: () => clock, mark: (name: string, extra?: unknown) => void marks.push([name, extra]) }

  sessionSwitchStarted("ses_a", 100)
  sessionSwitchShown("ses_other", false, input as never)
  expect(frames).toHaveLength(0)
  sessionSwitchShown("ses_a", false, input as never)
  sessionSwitchShown("ses_a", false, input as never)
  expect(frames).toHaveLength(1)
  clock = 180
  frames.shift()!()
  expect(marks).toEqual([])
  clock = 196
  frames.shift()!()
  expect(marks).toEqual([["renderer.session_switch.painted", { durationMs: 96, cached: false }]])
})
