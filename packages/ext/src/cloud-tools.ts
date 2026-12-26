// cloud-tools — #1897(ADR-055;DESIGN-desktop-cloud-standardization §4「API」第 6 项,D-11/D-12):原生 `cloud_*` 工具。
//
// 本机调接口、外部用 MCP(owner U-04):桌面引擎里的云能力不再经远端 MCP 服务,而是本插件注册的原生工具,执行时把
// 「哪个工具、什么入参、哪个会话的哪次调用」经 hubBridge 交给主进程(`ui-mac/src/main/cloud-native-tools.ts`)。
// 凭据(按用途的 `platform_access`)、目的地、上行守卫与产物落盘都在 main;本模块不读令牌、不出网、不写盘。
//
// · 是否可用只看 main 推来的云能力就绪态(CloudAccessState),与平台 / 自带密钥模式无关;变化不重启引擎,下一次调用即生效。
//   本机已知未登录 / 续期中 ⇒ 不发请求,直接给 `not-authenticated`(next: codepuppy_access);main 收到时也照同一判据再判一次。
// · 失败一律是模型可见的 CloudToolFailureV1(ApiErrorV1 的 code / message / request_id 原样),以工具错误交出;
//   UI 从 metadata 的 `codepuppyCloudFailure` 读同一份。
// · `codemode: false`:与随包工具一样是一等工具,不进 Code Mode 目录。
// · 识图(`cloud_vision`)由 cloud-vision-hooks.ts 提供 —— 它要用本会话的图片登记簿解析 `image` 引用;
//   视频理解(`cloud_video_understand`)由 video-understanding.ts 提供 —— 它要用随包视频服务做本机准备。
import path from "node:path"
import type { Plugin } from "@opencode/plugin"
import { Error, type Info as ToolInfo, type ToolContext } from "@opencode/plugin/promise/tool"
import { SessionMessage } from "@opencode/schema/session-message"
import { cloudToolRequestSchema } from "@codepuppy/contracts-consumer"
import type { CloudToolFailureV1 } from "../../schema/src/codepuppy-cloud-tools"
import type { CloudCallTool, CloudRunAdmissionStatus } from "../host/shared/cloud-native-bridge"
import { CLOUD_RUN_RETURN_ID, renderWrapper, TOOL_TEXT } from "./context-injection"
import type { HubBridge } from "./hub-bridge"
import { sessionNotFound } from "./session-not-found"

/** 桥上的超时 = main 侧超时(cloud-native-tools.ts)+ 余量;生图、视频不用桥的默认 20 秒(计划风险 3)。 */
export const BRIDGE_TIMEOUT_MS: Record<Exclude<CloudCallTool, "cloud_vision">, number> = {
  cloud_web_search: 100_000,
  cloud_web_fetch: 100_000,
  cloud_decide: 100_000,
  cloud_image_generate: 200_000,
  cloud_account_status: 30_000,
  cloud_dispatch: 30_000,
  cloud_status: 30_000,
  cloud_cancel: 30_000,
}

export const CLOUD_FAILURE_METADATA_KEY = "codepuppyCloudFailure"

/** 本机判出的未登录 / 续期中:与 main 的同一句同一形状。 */
export const NOT_AUTHENTICATED: CloudToolFailureV1 = {
  ok: false,
  code: "not-authenticated",
  message: "Code Puppy is not signed in, or the sign-in is still recovering.",
  certainty: "not-run",
  next: "codepuppy_access",
}

/**
 * 第 3 层(ADR-005,`#1897`,I-46):模型读到的那一句 —— 直接读取线缆上传来的 `CloudCallCertainty`
 * (`not-run` / `charged-unsaved` / `ran-result-lost` / `outcome-unknown`),不再从失败文本猜确定性,
 * 也不由适配器私造重试次数。
 * 不含「{」:时间线与生图卡从失败正文的第一个「{」读 JSON(timeline-model.ts `cloudErrorBodyOf`)。
 */
export function cloudFailureGuidance(failure: CloudToolFailureV1): string {
  const certainty = failure.certainty ?? "not-run"
  if (certainty === "charged-unsaved") {
    if (failure.next === "codepuppy_access")
      return `The Code Puppy cloud already ran and charged this call (${failure.code}), but its result was not saved locally. Do not retry it unchanged: call codepuppy_access, tell the user what happened, and share the failure details.`
    return `The Code Puppy cloud already ran and charged this call (${failure.code}), but its result was not saved locally. Do not retry it unchanged: tell the user what happened and share the failure details.`
  }
  if (certainty === "ran-result-lost") {
    return `The Code Puppy cloud already ran and charged this call (${failure.code}), but its answer was lost. Do not retry it unchanged: tell the user what happened before asking for it again.`
  }
  if (certainty === "outcome-unknown") {
    if (failure.next === "codepuppy_access")
      return `The outcome of this Code Puppy cloud call is unknown (${failure.code}); it may already have run or been charged under the previous account. Do not retry it unchanged: call codepuppy_access, then check with the user before sending it again.`
    return `The outcome of this Code Puppy cloud call is unknown (${failure.code}); it may already have run or been charged. Do not retry it unchanged: follow the failure message and check with the user before sending it again.`
  }
  const boundary = `The Code Puppy cloud did not run this call (${failure.code}).`
  if (failure.next === "codepuppy_access")
    return `${boundary} Cloud tools need a signed-in Code Puppy account. Do not retry it unchanged: call codepuppy_access, then ask the user to sign in to Code Puppy if it says so.`
  if (failure.next === "cloud_account_status")
    return `${boundary} The signed-in account cannot pay for it now; this is not a fault in your request. Do not retry it unchanged: call cloud_account_status for the allowance and wallet, then tell the user.`
  return failure.retryable === true
    ? `${boundary} The cloud marked this failure temporary; follow the cloud's message, not in a loop, and tell the user if it persists.`
    : `${boundary} Do not retry it unchanged: correct the input if the message points at it, otherwise tell the user what failed.`
}

/**
 * CloudToolFailureV1 → 工具错误:第一行是 {@link cloudFailureGuidance},第二行是失败体本身(模型按 code / next 行事);
 * metadata 给 UI 同一份(`metadata` 是调用方另外要带的,例如识图的视频画面引用)。
 */
export function cloudToolError(failure: CloudToolFailureV1, metadata: Record<string, unknown> = {}): Error {
  return new Error({ message: `${cloudFailureGuidance(failure)}\n${JSON.stringify(failure)}`, metadata: { ...metadata, [CLOUD_FAILURE_METADATA_KEY]: failure } })
}

/** 一次经 main 的云调用;成功给 main 回答的原文,失败抛 {@link cloudToolError}。 */
export async function callCloud(
  bridge: Pick<HubBridge, "cloudAccess" | "cloudCall">,
  input: { tool: CloudCallTool; args: unknown; directory: string; ctx: ToolContext; timeoutMs: number },
): Promise<unknown> {
  const state = bridge.cloudAccess()?.state
  if (state === "logged-out" || state === "recovering") throw cloudToolError(NOT_AUTHENTICATED)
  const reply = await bridge.cloudCall({
    tool: input.tool,
    input: input.args,
    call: {
      directory: input.directory,
      sessionID: input.ctx.sessionID,
      agent: input.ctx.agent,
      callID: input.ctx.id,
      messageID: input.ctx.messageID,
    },
    timeoutMs: input.timeoutMs,
    signal: input.ctx.signal,
  })
  if (reply.ok) return reply.output
  if ("failure" in reply) throw cloudToolError(reply.failure)
  input.ctx.signal.throwIfAborted()
  throw cloudToolError({
    ok: false,
    code: reply.reason === "timeout" ? "cloud-bridge-timeout" : "cloud-bridge-unavailable",
    message: reply.detail,
    certainty: "outcome-unknown",
    next: "none",
  })
}

const objectInput = (properties: Record<string, unknown>, required: string[] = []) => ({
  type: "object",
  properties,
  ...(required.length ? { required } : {}),
  additionalProperties: false,
})
const describe = <T extends Record<string, unknown>>(schema: T, args: Record<string, string>): T => {
  const properties = { ...(schema.properties as Record<string, Record<string, unknown>>) }
  for (const [key, description] of Object.entries(args)) if (properties[key]) properties[key] = { ...properties[key], description }
  return { ...schema, properties }
}
const jobIdInput = (description: string) =>
  objectInput({ job_id: { type: "string", pattern: "^[A-Za-z0-9._-]{1,128}$", description } }, ["job_id"])

/** cloud_dispatch 的入参:CloudJobRequestV1 去掉 main 自己写的 schema_version / idempotency_key / artifact_policy。 */
const dispatchInput = objectInput(
  {
    autonomy: { type: "string", enum: ["pipeline", "bounded-agent"], description: TOOL_TEXT.cloud_dispatch.args.autonomy },
    kind: { type: "string", minLength: 1, maxLength: 128, description: TOOL_TEXT.cloud_dispatch.args.kind },
    input: { type: "object", description: TOOL_TEXT.cloud_dispatch.args.input },
    objective: { type: "string", minLength: 1, description: TOOL_TEXT.cloud_dispatch.args.objective },
    capabilities: { type: "array", items: { type: "string" }, description: TOOL_TEXT.cloud_dispatch.args.capabilities },
    budget: {
      type: "object",
      properties: {
        max_iter: { type: "integer", minimum: 1, maximum: 50 },
        max_tokens: { type: "integer", minimum: 1000, maximum: 500000 },
        max_wall_clock_sec: { type: "integer", minimum: 10, maximum: 1800 },
      },
      additionalProperties: false,
      description: TOOL_TEXT.cloud_dispatch.args.budget,
    },
    constraints: {
      type: "object",
      properties: {
        allowed_tools: { type: "array", items: { type: "string" } },
        denied_paths: { type: "array", items: { type: "string" } },
        network: { type: "string", enum: ["restricted"] },
      },
      additionalProperties: false,
      description: TOOL_TEXT.cloud_dispatch.args.constraints,
    },
  },
  ["autonomy"],
)

/**
 * 8 个经 main 直接执行的云工具(识图、视频理解见文件头)。`directory` 取本 Location —— 2.x 的工具上下文没有 directory,
 * 插件 setup 按 Location 跑(codepuppy-tools.ts 同一做法);生图落盘与派发的回流都以它为项目根。
 * `imageGenerated`:生图落盘后把本会话、这次写下的路径与 sha256 报给识图登记簿(cloud-vision-hooks.ts)—— 它只认这份记录,
 * 不认历史里的生图结果本身。
 */
export function createCloudTools(
  bridge: Pick<HubBridge, "cloudAccess" | "cloudCall">,
  context: Pick<Plugin.Context, "location">,
  imageGenerated?: (sessionID: string, image: { saved_path: string; sha256: string }) => void,
): ToolInfo[] {
  const directory = context.location.directory
  const tool = (
    name: Exclude<CloudCallTool, "cloud_vision">,
    input: Record<string, unknown>,
  ): ToolInfo => ({
    name,
    description: TOOL_TEXT[name].description,
    input,
    options: { codemode: false },
    async execute(args: unknown, ctx: ToolContext) {
      const output = await callCloud(bridge, { tool: name, args, directory, ctx, timeoutMs: BRIDGE_TIMEOUT_MS[name] })
      const saved = output as { saved_path?: unknown; sha256?: unknown } | null
      if (name === "cloud_image_generate" && imageGenerated && typeof saved?.saved_path === "string" && saved.saved_path && typeof saved.sha256 === "string")
        imageGenerated(ctx.sessionID, { saved_path: saved.saved_path, sha256: saved.sha256 })
      return { content: JSON.stringify(output), metadata: {} }
    },
  })
  return [
    tool("cloud_web_search", describe(cloudToolRequestSchema("WebSearchRequestV1"), TOOL_TEXT.cloud_web_search.args)),
    tool("cloud_web_fetch", describe(cloudToolRequestSchema("WebFetchRequestV1"), TOOL_TEXT.cloud_web_fetch.args)),
    tool("cloud_decide", describe(cloudToolRequestSchema("DecideRequestV1"), TOOL_TEXT.cloud_decide.args)),
    tool(
      "cloud_image_generate",
      (() => {
        const schema = describe(cloudToolRequestSchema("ImageGenerationInputV1"), TOOL_TEXT.cloud_image_generate.args)
        return {
          ...schema,
          properties: {
            ...(schema.properties as Record<string, unknown>),
            output_path: { type: "string", minLength: 1, description: TOOL_TEXT.cloud_image_generate.args.output_path },
          },
        }
      })(),
    ),
    tool("cloud_account_status", objectInput({ task: { type: "string", maxLength: 128, description: TOOL_TEXT.cloud_account_status.args.task } })),
    tool("cloud_dispatch", dispatchInput),
    tool("cloud_status", jobIdInput(TOOL_TEXT.cloud_status.args.job_id)),
    tool("cloud_cancel", jobIdInput(TOOL_TEXT.cloud_cancel.args.job_id)),
  ]
}

/** 回流消息上的标记:同一个 run 在本会话里只投一条(重推、重启后都靠它认出已投过)。 */
export const CLOUD_RUN_METADATA_KEY = "codepuppyCloudRun"

/**
 * #1897(AC-02 N5):main 把核验落盘的云任务产物推来,这里投进发起会话 —— 精确 ID 的 synthetic 消息、排队投递并续跑
 * (先例 document-check.ts subscribeDocumentChecks)。答复:`admitted` 已投(或此前已投过);`missing` 本 Location 的
 * 目录对得上、会话不在;`elsewhere` 不是本 Location 的目录。投递失败抛出 ⇒ 桥按 `elsewhere` 答,main 留着下次再推。
 */
export function subscribeCloudRuns(
  context: Pick<Plugin.Context, "location" | "session">,
  bridge: Pick<HubBridge, "onCloudRun">,
): () => void {
  const notifications = new Map<string, SessionMessage.ID>()
  return bridge.onCloudRun(async (run): Promise<CloudRunAdmissionStatus> => {
    if (run.directory !== context.location.directory) return "elsewhere"
    let stored: ReadonlyArray<{ metadata?: Record<string, unknown> }>
    try {
      stored = (await context.session.context({ sessionID: run.sessionID as never })) as unknown as ReadonlyArray<{ metadata?: Record<string, unknown> }>
    } catch (error) {
      if (sessionNotFound(error)) return "missing"
      throw error
    }
    const already = stored.some((message) => {
      const mark = message.metadata?.[CLOUD_RUN_METADATA_KEY] as { runId?: unknown } | undefined
      return mark?.runId === run.runId
    })
    if (already) return "admitted"
    const key = `${run.sessionID}\0${run.runId}`
    const id = notifications.get(key) ?? SessionMessage.ID.create()
    notifications.set(key, id)
    const text = renderWrapper(CLOUD_RUN_RETURN_ID, {
      label: run.runId,
      body: run.files.map((file) => path.join(run.dir, file)).join("\n"),
    })
    try {
      await context.session.synthetic({
        sessionID: run.sessionID as never,
        id,
        text,
        metadata: { [CLOUD_RUN_METADATA_KEY]: { runId: run.runId, dir: run.dir, files: run.files } },
        delivery: "queue",
        resume: true,
      })
    } catch (error) {
      if (sessionNotFound(error)) return "missing"
      throw error
    }
    notifications.delete(key)
    return "admitted"
  })
}
