// #1897(ADR-055,AC-02 R2):随包视频服务的 `understand` 只做本机准备(选段、抽帧、裁剪);模型看到的是原生工具
// `cloud_video_understand`(恒在工具表里,入参 schema 取自随包契约),它把核验过的 `understand` 执行体当 prepare 用,
// 多段编排、上传与云端作业都在 main 的视频服务里。`understand` 本身从模型工具表移除;随包视频服务没连上时调用如实说不可用。
import {
  contextText,
  renderTemplate,
  TOOL_TEXT,
  VIDEO_UNDERSTANDING_FAILED_ID,
  VIDEO_UNDERSTANDING_UNAVAILABLE_ID,
} from "./context-injection"
import type { Info as ToolInfo, ToolEditor, ToolContext } from "@opencode/plugin/promise/tool"
import type { Tool } from "../../schema/src/tool"
import { Error } from "@opencode/plugin/promise/tool"
import { VIDEO_PROGRESS_KEY } from "../../schema/src/codepuppy-video-progress"
import { unattendedDenialCopy } from "../../schema/src/codepuppy-unattended"
import { videoUnderstandingResultSchema } from "@codepuppy/contracts-consumer"
import { preparedVideo, inputs, videoToolDefinitions } from "../../ui-mac/resources/video-mcp/contracts"
import type { VideoCall, VideoCloudRequest, VideoBridgeReply } from "../../ui-mac/src/shared/video-understanding"
import type { HubBridge } from "./hub-bridge"

export const CLOUD_VIDEO_TOOL = "cloud_video_understand"

export function createCloudVideoTool(deps: {
  directory: string
  bridge: HubBridge
  verified: (tool: ToolEditor["list"] extends () => readonly (infer Item)[] ? Item : never) => boolean
}): { tool: ToolInfo; transform: (editor: ToolEditor) => void } {
  type Execute = ToolInfo["execute"]
  /** 最近一次重建里核验过的随包 `understand` 执行体(本机准备);没有 = 随包视频服务没连上。 */
  let execute: Execute | undefined
  const transform = (editor: ToolEditor) => {
    execute = undefined
    for (const registered of editor.list()) {
      if (!deps.verified(registered)) continue
      execute = registered.execute
      editor.remove(registered.id)
    }
  }
  const output = {
    ...videoUnderstandingResultSchema,
    properties: {
      ...videoUnderstandingResultSchema.properties,
      jobIds: { type: "array", items: { type: "string" } },
      cached: { type: "boolean" },
    },
    required: [...videoUnderstandingResultSchema.required, "jobIds", "cached"],
  } as Tool.Info["output"]
  const next: Execute = async (raw, context) => {
    if (
      ["readonly", "standard"].includes(
        (await deps.bridge.unattended.unattendedProfile(
          context.sessionID,
          context.agent,
          async () => context.agent,
        )) ?? "none",
      )
    )
      throw new Error({ message: unattendedDenialCopy("refused", CLOUD_VIDEO_TOOL) })
    const prepareLocally = execute
    if (!deps.bridge.available || !prepareLocally) throw new Error({ message: contextText(VIDEO_UNDERSTANDING_UNAVAILABLE_ID) })
    const input = inputs.understand.parse(raw)
    const call: VideoCall = {
      directory: deps.directory,
      sessionID: context.sessionID,
      agent: context.agent,
      callID: context.id,
      messageID: context.messageID,
    }
    const prepare = async (range?: { start_ms: number; end_ms: number }): Promise<VideoCloudRequest> => {
      context.signal.throwIfAborted()
      const result = await prepareLocally(
        { ...input, ...(range ? { range: { startMs: range.start_ms, endMs: range.end_ms } } : {}) },
        context,
      )
      const prepared = preparedVideo.parse(result.output)
      return {
        sourceId: prepared.sourceId,
        input: {
          schema_version: 1,
          question: input.question,
          ...(input.model ? { model: input.model } : {}),
          source_range: { start_ms: prepared.sourceRange.startMs, end_ms: prepared.sourceRange.endMs },
        },
        clip: prepared.clip,
        sensitivity: { originalName: prepared.sensitivity.originalName },
      }
    }
    let requestId: string | undefined
    let completed=false
    const reply = (value: Awaited<ReturnType<HubBridge["video"]>>) => {
      if (!value.ok)
        throw new Error({
          message: renderTemplate(VIDEO_UNDERSTANDING_FAILED_ID, {
            name: "error" in value ? value.error : value.reason,
          }),
        })
      return value as Extract<VideoBridgeReply, { ok: true }>
    }
    const cancel = () => {
      if (requestId) void deps.bridge.video({ action: "cancel", call, requestId })
    }
    context.signal.addEventListener("abort", cancel, { once: true })
    try {
      let current = reply(await deps.bridge.video({ action: "start", call, request: await prepare() }))
      requestId = current.requestId
      if (context.signal.aborted) {
        await deps.bridge.video({ action: "cancel", call, requestId })
        context.signal.throwIfAborted()
      }
      for (;;) {
        context.signal.throwIfAborted()
        if (current.state.progress) await context.progress({ [VIDEO_PROGRESS_KEY]: current.state.progress })
        if (current.state.result){completed=true;return { output: current.state.result, metadata: { jobIds: current.state.result.jobIds,"codepuppy.video.upload":current.state.upload } }}
        if (current.state.error)
          throw new Error({
            message: renderTemplate(VIDEO_UNDERSTANDING_FAILED_ID, { name: current.state.error }),
          })
        if (current.state.prepare)
          current = reply(
            await deps.bridge.video({
              action: "prepare",
              call,
              requestId,
              request: await prepare(current.state.prepare),
            }),
          )
        else await delay(context)
        current = reply(await deps.bridge.video({ action: "query", call, requestId }))
      }
    } finally {
      context.signal.removeEventListener("abort", cancel)
      if (!completed && requestId) await deps.bridge.video({ action: "cancel", call, requestId })
    }
  }
  return {
    transform,
    tool: {
      name: CLOUD_VIDEO_TOOL,
      description: TOOL_TEXT.cloud_video_understand.description,
      // 与随包视频服务给 `understand` 声明的是同一份 schema(同一个契约函数生成)。
      input: videoToolDefinitions().find((definition) => definition.name === "understand")!.inputSchema as ToolInfo["input"],
      output,
      options: { codemode: false },
      execute: next,
    },
  }
}
async function delay(context: ToolContext) {
  await new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => {
      context.signal.removeEventListener("abort", abort)
      resolve()
    }, 250)
    const abort = () => {
      clearTimeout(timer)
      context.signal.removeEventListener("abort", abort)
      reject(context.signal.reason)
    }
    context.signal.addEventListener("abort", abort, { once: true })
    if (context.signal.aborted) abort()
  })
}
