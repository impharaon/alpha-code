import { expect, test } from "bun:test"
import path from "node:path"
import { CLOUD_VIDEO_TOOL, createCloudVideoTool } from "./video-understanding"
import { createHubBridge } from "./hub-bridge"
import { createUnattendedState } from "./policy/unattended"
import type { ToolEditor, ToolContext } from "@opencode/plugin/promise/tool"
import type { VideoBridgeRequest } from "../host/shared/video-understanding"
const producer = path.resolve(
  import.meta.dir,
  "../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/video-understanding",
)
// #1897 AC-02 R2:模型看到的是原生 `cloud_video_understand`;随包 `understand` 只当本机准备用,核验后从工具表移除。
test("cloud_video_understand prepares through the verified bundled understand, which leaves the tool table, and returns the final cloud result", async () => {
  const input = (await Bun.file(path.join(producer, "input.json")).json()).value,
    result = (await Bun.file(path.join(producer, "result.json")).json()).value
  const prepared = {
    sourceId: "a".repeat(64),
    sourceRange: { startMs: input.source_range.start_ms, endMs: input.source_range.end_ms },
    clip: { relativePath: "clips/one.mp4", sha256: "b".repeat(64), bytes: 1019, mime: "video/mp4" },
    sensitivity: { originalName: "speech.mp4", originalPath: "/work/speech.mp4" },
  }
  const calls: VideoBridgeRequest[] = []
  let request = 0
  const bridge = {
    available: true,
    unattended: createUnattendedState(),
    video: async (raw: Omit<VideoBridgeRequest, "type" | "id">) => {
      calls.push({ ...raw, type: "codepuppy.video.understand", id: ++request } as VideoBridgeRequest)
      return {
        type: "codepuppy.video.understand.reply" as const,
        id: request,
        ok: true as const,
        requestId: "request-id",
        state:
          raw.action === "start"
            ? { prepare: { start_ms: input.source_range.start_ms, end_ms: input.source_range.end_ms - 1 } }
            : raw.action === "query"
              ? {
                  progress: { phase: "understanding" as const, completed: 1, total: 1, unit: "items" as const },
                  upload:{file:"speech.mp4",sourceRange:input.source_range,bytes:1019},
                  result: { ...result, jobIds: ["job_one"], cached: false },
                }
              : {},
      }
    },
  } as Parameters<typeof createCloudVideoTool>[0]["bridge"]
  const prepares: unknown[] = [],
    progress: unknown[] = []
  const tool = {
    id: "video_understand",
    name: "understand",
    execute: async (args: unknown, _context: ToolContext) => {
      prepares.push(args)
      const value = args as { range?: { startMs: number; endMs: number } }
      return {
        output: { ...prepared, sourceRange: value.range ?? prepared.sourceRange },
        content: [{ type: "text", text: "internal preparation" }],
      }
    },
  }
  const removed: string[] = []
  const editor = {
    list: () => [tool],
    remove: (id: string) => removed.push(id),
  } as unknown as ToolEditor
  const video = createCloudVideoTool({ directory: "/work", bridge, verified: () => true })
  expect(video.tool.name).toBe(CLOUD_VIDEO_TOOL)
  expect(video.tool.options).toEqual({ codemode: false })
  expect(Object.keys((video.tool.input as { properties: object }).properties).sort()).toEqual(["model", "question", "range", "source"])
  video.transform(editor)
  expect(removed).toEqual(["video_understand"])
  const context = {
    sessionID: "session",
    id: "call",
    messageID: "message",
    agent: "build",
    signal: new AbortController().signal,
    progress: async (value: unknown) => {
      progress.push(value)
    },
  } as ToolContext
  const actual = await video.tool.execute({ source: { kind: "path", path: "speech.mp4" }, question: input.question }, context)
  expect(actual).toEqual({
    output: { ...result, jobIds: ["job_one"], cached: false },
    metadata: { jobIds: ["job_one"],"codepuppy.video.upload":{file:"speech.mp4",sourceRange:input.source_range,bytes:1019} },
  })
  expect(calls.map((c) => c.action)).toEqual(["start", "prepare", "query"])
  expect(calls[0]?.call).toEqual({
    directory: "/work",
    sessionID: "session",
    agent: "build",
    callID: "call",
    messageID: "message",
  })
  expect(prepares).toHaveLength(2)
  expect(progress).toEqual([
    { "codepuppy.video.progress": { phase: "uploading", completed: 0, total: 1019, unit: "bytes" } },
    { "codepuppy.video.progress": { phase: "understanding", completed: 1, total: 1, unit: "items" } },
  ])
  expect("content" in actual).toBe(false)
  // 没核验过(第三方同名工具)⇒ 不碰它、不拿它当本机准备;原生工具如实说视频服务不可用。
  const ordinary = { ...tool, execute: async () => ({ output: "third party" }) }
  const untouched: string[] = []
  const untrusted = { list: () => [ordinary], remove: (id: string) => untouched.push(id) } as unknown as ToolEditor
  const unverified = createCloudVideoTool({ directory: "/work", bridge, verified: () => false })
  unverified.transform(untrusted)
  expect(untouched).toEqual([])
  expect(await ordinary.execute()).toEqual({ output: "third party" })
  await expect(unverified.tool.execute({ source: { kind: "path", path: "speech.mp4" }, question: input.question }, context)).rejects.toThrow()
  const controller = new AbortController()
  let cancelled = false
  bridge.video = async (raw) => {
    if (raw.action === "start") queueMicrotask(() => controller.abort(new Error("stopped")))
    if (raw.action === "cancel") {
      await Promise.resolve()
      cancelled = true
    }
    return { type: "codepuppy.video.understand.reply", id: 1, ok: true, requestId: "cancel-me", state: {} }
  }
  await expect(
    video.tool.execute(
      { source: { kind: "path", path: "speech.mp4" }, question: input.question },
      { ...context, signal: controller.signal },
    ),
  ).rejects.toThrow("stopped")
  expect(cancelled).toBe(true)
  cancelled=false
  bridge.video=async raw=>{if(raw.action === "cancel")cancelled=true;return {type:"codepuppy.video.understand.reply",id:1,ok:true,requestId:"failed-query",state:{error:"network"}}}
  await expect(video.tool.execute({source:{kind:"path",path:"speech.mp4"},question:input.question},{...context,signal:new AbortController().signal})).rejects.toThrow("network")
  expect(cancelled).toBe(true)
})
test("video bridge uses the original correlated request channel and rejects malformed full results", async () => {
  let listener: ((event: { data: unknown }) => void) | undefined
  const sent: unknown[] = []
  const bridge = createHubBridge({
    on: (_event, callback) => {
      listener = callback
    },
    postMessage: (message) => {
      sent.push(message)
    },
  })
  const call = { directory: "/work", sessionID: "session", agent: "build", callID: "call", messageID: "message" }
  const pending = bridge.video({ action: "query", requestId: "request-id", call })
  const request = sent[0] as VideoBridgeRequest
  expect(request.type).toBe("codepuppy.video.understand")
  listener!({
    data: {
      type: "codepuppy.video.understand.reply",
      id: request.id,
      ok: true,
      requestId: "request-id",
      state: { result: { text: "missing schema" } },
    },
  })
  expect(await pending).toMatchObject({ ok: false, reason: "error" })
})
test("a clip that takes longer to upload than an ordinary question keeps its request id", async () => {
  let listener: ((event: { data: unknown }) => void) | undefined
  const sent: VideoBridgeRequest[] = []
  const bridge = createHubBridge(
    {
      on: (_event, callback) => {
        listener = callback
      },
      postMessage: (message) => {
        sent.push(message as VideoBridgeRequest)
      },
    },
    { timeoutMs: 20, log: () => {} },
  )
  const call = { directory: "/work", sessionID: "session", agent: "build", callID: "call", messageID: "message" }
  const request = {
    sourceId: "a".repeat(64),
    input: { schema_version: 1 as const, question: "What is said?", source_range: { start_ms: 0, end_ms: 1000 } },
    clip: { relativePath: "clips/one.mp4", sha256: "b".repeat(64), bytes: 1019, mime: "video/mp4" as const },
    sensitivity: { originalName: "speech.mp4" },
  }
  const uploads = [bridge.video({ action: "start", call, request }), bridge.video({ action: "prepare", call, requestId: "request-id", request })]
  const query = await bridge.video({ action: "query", call, requestId: "request-id" })
  expect(query).toMatchObject({ ok: false, reason: "timeout" })
  await Bun.sleep(40)
  for (const upload of sent.slice(0, 2))
    listener!({ data: { type: "codepuppy.video.understand.reply", id: upload.id, ok: true, requestId: "request-id", state: {} } })
  expect(await Promise.all(uploads)).toEqual([
    expect.objectContaining({ ok: true, requestId: "request-id" }),
    expect.objectContaining({ ok: true, requestId: "request-id" }),
  ])
})
