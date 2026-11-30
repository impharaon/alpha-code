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
    onprogress({ progress: 4 })
    onprogress({ progress: 5, total: 0, message: "x".repeat(500) })
    // Not progress: a missing, negative or non-finite count.
    for (const bad of [{}, { progress: -1 }, { progress: Number.NaN }, { progress: "6" as unknown as number }]) onprogress(bad)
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
