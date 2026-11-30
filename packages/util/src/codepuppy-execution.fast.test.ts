import { expect, test } from "bun:test"
import { Effect } from "effect"
import {
  EXECUTION_ORIGIN_KEY,
  ExecutionScope,
  fenceDecider,
  isExecutionOrigin,
  mintExecutionOrigin,
  registerFenceDecider,
} from "./codepuppy-execution.js"

test("execution handles authenticate identity, survive context spreading and freeze their provenance", async () => {
  const origin = {
    kind: "session-tool" as const,
    directory: "/project",
    sessionID: "ses_root",
    agent: "build",
    messageID: "msg_step",
    callID: "call",
    tool: "shell" as const,
  }
  const handle = mintExecutionOrigin(origin)
  expect(isExecutionOrigin(handle)).toBe(true)
  expect(isExecutionOrigin({ ...handle })).toBe(false)
  expect(isExecutionOrigin({ origin })).toBe(false)
  expect(Object.isFrozen(handle.origin)).toBe(true)
  expect({ ...{ [EXECUTION_ORIGIN_KEY]: handle } }[EXECUTION_ORIGIN_KEY]).toBe(handle)
  expect(await Effect.runPromise(ExecutionScope)).toBeUndefined()
  expect(await Effect.runPromise(ExecutionScope.pipe(Effect.provideService(ExecutionScope, handle)))).toBe(handle)
})

test("Location deciders replace independently and stale disposal cannot remove a replacement", async () => {
  const first = registerFenceDecider("/first", async () => ({ candidate: false, reason: "tier" }))
  const second = registerFenceDecider("/second", async () => ({ candidate: false, reason: "tier" }))
  const replacement = registerFenceDecider("/first", async () => ({ candidate: true, rootSessionID: "ses_root" }))
  first()
  expect(fenceDecider("/first")).toBeFunction()
  expect(fenceDecider("/second")).toBeFunction()
  replacement()
  second()
  expect(fenceDecider("/first")).toBeUndefined()
  expect(fenceDecider("/second")).toBeUndefined()
})
