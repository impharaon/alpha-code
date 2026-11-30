import { expect, test } from "bun:test"
import { withCallProgress } from "../src/mcp/codepuppy-video-progress"
import { MCP_PROGRESS_KEY, VIDEO_PROGRESS_KEY } from "@opencode/schema/codepuppy-video-progress"

test("video progress retains ordered complete facts and ignores cancelled or late callbacks", async () => {
  const controller = new AbortController()
  const received: unknown[] = []
  const notification = { _meta: { [VIDEO_PROGRESS_KEY]: { phase: "transcribing", completed: 1000, unit: "ms" } } }
  let late: (update: typeof notification) => void = () => {}
  const result = await withCallProgress(controller.signal, async (update) => { received.push(update) }, async (onprogress) => {
    late = onprogress
    onprogress(notification)
    return "answer"
  })
  late(notification)
  expect(result).toBe("answer")
  expect(received).toEqual([{ [VIDEO_PROGRESS_KEY]: { phase: "transcribing", completed: 1000, unit: "ms" } }])
  await withCallProgress(controller.signal, async (update) => { received.push(update) }, async (onprogress) => {
    onprogress({ _meta: { [VIDEO_PROGRESS_KEY]: { phase: "invented", completed: 1, unit: "ms" } } })
    controller.abort()
    onprogress(notification)
    return undefined
  })
  expect(received).toHaveLength(1)
})

// I-02: red if a server's standard progress (no Code Puppy meta) is dropped again, or malformed numbers pass through.
test("a standard MCP progress notification from any server is forwarded with its numbers and bounded message", async () => {
  const received: unknown[] = []
  await withCallProgress(new AbortController().signal, async (update) => { received.push(update) }, async (onprogress) => {
    onprogress({ progress: 3, total: 10, message: "indexing" })
    await Promise.resolve()
    onprogress({ progress: 4 })
    await Promise.resolve()
    onprogress({ progress: 5, total: 0, message: "x".repeat(500) })
    // Not progress: a missing, negative or non-finite count.
    for (const bad of [{}, { progress: -1 }, { progress: Number.NaN }, { progress: "6" as unknown as number }]) onprogress(bad)
    await Promise.resolve()
    // Video facts that do not parse fall back to the standard fields the same notification carries.
    onprogress({ progress: 7, total: 9, _meta: { [VIDEO_PROGRESS_KEY]: { phase: "invented", completed: 1, unit: "ms" } } })
    return undefined
  })
  expect(received).toEqual([
    { [MCP_PROGRESS_KEY]: { progress: 3, total: 10, message: "indexing" } },
    { [MCP_PROGRESS_KEY]: { progress: 4 } },
    { [MCP_PROGRESS_KEY]: { progress: 5, message: "x".repeat(200) } },
    { [MCP_PROGRESS_KEY]: { progress: 7, total: 9 } },
  ])
})


test("rapid progress coalesces into the latest frame while a report is in flight", async () => {
  const received: number[] = []
  const first = Promise.withResolvers<void>()
  const latest = Promise.withResolvers<void>()
  const result = await withCallProgress(new AbortController().signal, async (update) => {
    const progress = (MCP_PROGRESS_KEY in update ? update[MCP_PROGRESS_KEY].progress : -1)
    received.push(progress)
    if (progress === 0) await first.promise
    if (progress === 1000) latest.resolve()
  }, async (onprogress) => {
    onprogress({ progress: 0 })
    await Promise.resolve()
    for (let progress = 1; progress <= 1000; progress++) onprogress({ progress })
    first.resolve()
    await latest.promise
    return "answer"
  })
  expect(received).toEqual([0, 1000])
  expect(result).toBe("answer")
})

test("a throwing progress report preserves the tool result and original failure", async () => {
  const report = async () => { throw new Error("report failed") }
  expect(await withCallProgress(new AbortController().signal, report, async (onprogress) => {
    onprogress({ progress: 1 })
    return "answer"
  })).toBe("answer")
  const failure = new Error("tool failed")
  await expect(withCallProgress(new AbortController().signal, report, async (onprogress) => {
    onprogress({ progress: 1 })
    throw failure
  })).rejects.toBe(failure)
})

test("tool completion drops queued progress without waiting for a stuck report", async () => {
  const report = Promise.withResolvers<void>()
  const received: number[] = []
  let finished = false
  const result = withCallProgress(new AbortController().signal, async (update) => {
    received.push((MCP_PROGRESS_KEY in update ? update[MCP_PROGRESS_KEY].progress : -1))
    await report.promise
  }, async (onprogress) => {
    onprogress({ progress: 1 })
    await Promise.resolve()
    onprogress({ progress: 2 })
    return "answer"
  }).then((value) => { finished = true; return value })
  // Give the tool and its finally block their microtask turns, without releasing report.
  for (let turn = 0; turn < 10; turn++) await Promise.resolve()
  const completedWithoutReport = finished
  report.resolve()
  expect(await result).toBe("answer")
  expect(completedWithoutReport).toBe(true)
  expect(received).toEqual([1])
})
