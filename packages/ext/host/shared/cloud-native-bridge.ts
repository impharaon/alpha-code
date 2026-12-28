// #1897(DESIGN-desktop-cloud-standardization §4 第 6、7 项,D-11/D-12):ext 原生云工具 ↔ main 的 parentPort 消息。
// ext 只发「哪个工具、什么入参、哪个会话的哪次调用」;凭据、目的地与落盘全在 main。形状同 video-understanding.ts:
// 收方逐键校验,多一个键或少一个必填值即丢弃。
import {
  CLOUD_NATIVE_TOOLS,
  type CloudNativeTool,
  type CloudToolFailureV1,
} from "../../../schema/src/codepuppy-cloud-tools"

/** main 侧执行的工具(视频理解另走 `codepuppy.video.understand`,本地准备在 sidecar)。 */
export type CloudCallTool = Exclude<CloudNativeTool, "cloud_video_understand">
export const CLOUD_CALL_TOOLS = CLOUD_NATIVE_TOOLS.filter((name): name is CloudCallTool => name !== "cloud_video_understand")

export type CloudAccessStateV1 = "ready" | "recovering" | "logged-out"

/**
 * 云能力就绪态的唯一判定(D-12):只看凭据(登录与否)与续期态,不看对话模型走平台还是自带密钥。
 * main(`cloudAccessState`)与渲染层(定制中心)都调它,不各写一遍。
 */
export function cloudAccessOfAuth(state: { status: "logged-in" | "logged-out"; platformStatus?: "ready" | "recovering" }): CloudAccessStateV1 {
  if (state.status !== "logged-in") return "logged-out"
  return state.platformStatus === "ready" ? "ready" : "recovering"
}
export type CloudCallContext = { directory: string; sessionID: string; agent: string; callID: string; messageID: string }

export type CloudCallRequest = { type: "codepuppy.cloud.call"; id: number; call: CloudCallContext; tool: CloudCallTool; input: unknown }
export type CloudCallCancel = { type: "codepuppy.cloud.call.cancel"; id: number }
export type CloudCallReply = { type: "codepuppy.cloud.call.reply"; id: number } & (
  | { ok: true; output: unknown }
  | { ok: false; failure: CloudToolFailureV1; status?: number }
)
export type CloudAccessQuery = { type: "codepuppy.cloud.access.get"; id: number }
/** main → ext:请求的回复带 `id`;状态变化与 sidecar 接上时的推送不带。 */
export type CloudAccessMessage = { type: "codepuppy.cloud.access"; id?: number; state: CloudAccessStateV1; host?: string }
/** main → ext:带会话来源的云任务产物已核验落盘,交给发起会话。 */
export type CloudRunReady = {
  type: "codepuppy.cloud.run-ready"
  run: { directory: string; sessionID: string; runId: string; dir: string; files: string[] }
}
/**
 * ext → main:这个引擎对一次回流的答复。`admitted` = 已投进发起会话;`missing` = 该目录在本引擎里、会话却不在(不再重试);
 * `elsewhere` = 本引擎没有该目录的 Location(另一个引擎或之后接上的 sidecar 再收)。main 只在前两种时停推。
 */
export type CloudRunAdmissionStatus = "admitted" | "missing" | "elsewhere"
export type CloudRunAdmission = { type: "codepuppy.cloud.run-admission"; directory: string; runId: string; status: CloudRunAdmissionStatus }
const ADMISSIONS: readonly string[] = ["admitted", "missing", "elsewhere"]

const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
const text = (value: unknown, max = 4096): value is string => typeof value === "string" && value.length > 0 && value.length <= max
const id = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 1
const only = (value: Record<string, unknown>, keys: readonly string[]) => Object.keys(value).every((key) => keys.includes(key))
const STATES: readonly string[] = ["ready", "recovering", "logged-out"]
const NEXT: readonly string[] = ["codepuppy_access", "cloud_account_status", "none"]
const CERTAINTIES: readonly string[] = ["not-run", "charged-unsaved", "ran-result-lost", "outcome-unknown"]

function callContext(value: unknown): value is CloudCallContext {
  return (
    record(value) &&
    only(value, ["directory", "sessionID", "agent", "callID", "messageID"]) &&
    [value.directory, value.sessionID, value.agent, value.callID, value.messageID].every((item) => text(item))
  )
}

/** main 侧:ext 发来的云消息;别的一律 undefined。 */
export function parseCloudInbound(value: unknown): CloudCallRequest | CloudCallCancel | CloudAccessQuery | CloudRunAdmission | undefined {
  if (!record(value) || typeof value.type !== "string") return
  if (value.type === "codepuppy.cloud.call")
    return only(value, ["type", "id", "call", "tool", "input"]) &&
      id(value.id) &&
      callContext(value.call) &&
      (CLOUD_CALL_TOOLS as readonly unknown[]).includes(value.tool) &&
      "input" in value
      ? (value as CloudCallRequest)
      : undefined
  if (value.type === "codepuppy.cloud.call.cancel" || value.type === "codepuppy.cloud.access.get")
    return only(value, ["type", "id"]) && id(value.id) ? (value as CloudCallCancel | CloudAccessQuery) : undefined
  if (value.type === "codepuppy.cloud.run-admission")
    return only(value, ["type", "directory", "runId", "status"]) && text(value.directory) && text(value.runId, 128) && ADMISSIONS.includes(String(value.status))
      ? (value as CloudRunAdmission)
      : undefined
}

export function isCloudToolFailure(value: unknown): value is CloudToolFailureV1 {
  if (!record(value) || value.ok !== false || !text(value.code, 128) || typeof value.message !== "string") return false
  if (!NEXT.includes(String(value.next))) return false
  if (value.certainty !== undefined && !CERTAINTIES.includes(String(value.certainty))) return false
  if (value.retryable !== undefined && typeof value.retryable !== "boolean") return false
  if (value.request_id !== undefined && !text(value.request_id, 256)) return false
  if (value.allowance !== undefined && !record(value.allowance)) return false
  return only(value, ["ok", "code", "message", "certainty", "retryable", "request_id", "allowance", "next"])
}

/** ext 侧:main 发来的云消息;别的一律 undefined。 */
export function parseCloudOutbound(value: unknown): CloudCallReply | CloudAccessMessage | CloudRunReady | undefined {
  if (!record(value) || typeof value.type !== "string") return
  if (value.type === "codepuppy.cloud.call.reply") {
    if (!id(value.id)) return
    if (value.ok === true) return only(value, ["type", "id", "ok", "output"]) ? (value as CloudCallReply) : undefined
    return value.ok === false &&
      only(value, ["type", "id", "ok", "failure", "status"]) &&
      (value.status === undefined || (Number.isSafeInteger(value.status) && Number(value.status) >= 400 && Number(value.status) <= 599)) &&
      isCloudToolFailure(value.failure)
      ? (value as CloudCallReply)
      : undefined
  }
  if (value.type === "codepuppy.cloud.access")
    return only(value, ["type", "id", "state", "host"]) &&
      (value.id === undefined || id(value.id)) &&
      STATES.includes(String(value.state)) &&
      (value.host === undefined || text(value.host, 253))
      ? (value as CloudAccessMessage)
      : undefined
  if (value.type === "codepuppy.cloud.run-ready") {
    const run = value.run
    return only(value, ["type", "run"]) &&
      record(run) &&
      only(run, ["directory", "sessionID", "runId", "dir", "files"]) &&
      [run.directory, run.sessionID, run.dir].every((item) => text(item)) &&
      text(run.runId, 128) &&
      Array.isArray(run.files) &&
      run.files.every((file) => text(file))
      ? (value as CloudRunReady)
      : undefined
  }
}
