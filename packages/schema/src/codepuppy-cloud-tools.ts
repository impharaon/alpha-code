// Code Puppy 自有文件(basename `codepuppy-*`,ADR-043 谓词因子②)。
//
// #1897(DESIGN-desktop-cloud-standardization §4 第 6、8、9 项,D-11/D-16/D-18):原生云工具的名单、服务来源、
// 云操作名与识别谓词,以及模型可见的失败形状。ext(注册与策略)、ui-mac 主进程(执行)与渲染层(时间线、卡片)
// 共用这一份;它与 ToolDisplaySnapshotV1 同包,只放纯数据与纯函数。
import type { ToolDisplaySnapshotV1 } from "./tool-identity.js"

/** ADR-004 §4.1 规范名:6 个同步 + 4 个异步/视频。 */
export const CLOUD_NATIVE_TOOLS = [
  "cloud_web_search",
  "cloud_web_fetch",
  "cloud_vision",
  "cloud_image_generate",
  "cloud_decide",
  "cloud_account_status",
  "cloud_dispatch",
  "cloud_status",
  "cloud_cancel",
  "cloud_video_understand",
] as const
export type CloudNativeTool = (typeof CLOUD_NATIVE_TOOLS)[number]

/** 免费的只读状态查询:在交互「只读」与「请求审批」档里放行(AC-09)。 */
export const CLOUD_READ_ONLY_TOOLS = ["cloud_account_status", "cloud_status"] as const satisfies readonly CloudNativeTool[]

/** 原生云工具独立的服务来源,不与随包扩展插件合并。 */
export const CLOUD_SERVICE_ORIGIN = "codepuppy-cloud"

/** 历史 MCP 时代云服务的 server 名(0.2.8 / 0.3.0 会话里的工具记录仍带它)。 */
export const LEGACY_CLOUD_MCP_ORIGIN = "codepuppy"

/** 云操作名:新旧记录统一到 MCP 时代的短名,供时间线、run 核心与卡片规则使用。 */
export type CloudOperation =
  | "web_search"
  | "web_fetch"
  | "vision"
  | "image_generate"
  | "decide"
  | "account_status"
  | "dispatch"
  | "status"
  | "cancel"
  | "video_understand"

const NATIVE_PREFIX = "cloud_"

export function isCloudNativeTool(name: string): name is CloudNativeTool {
  return (CLOUD_NATIVE_TOOLS as readonly string[]).includes(name)
}

type CloudDisplay = Pick<ToolDisplaySnapshotV1, "identity" | "authority">

/** 判定只读持久化快照,不看扩展模块路径字符串。 */
export function isCloudFacadeTool(display: CloudDisplay): boolean {
  const { identity, authority } = display
  if (identity.source === "plugin")
    return identity.origin === CLOUD_SERVICE_ORIGIN && authority.kind === "codepuppy-cloud" && isCloudNativeTool(identity.name)
  return identity.source === "mcp" && identity.origin === LEGACY_CLOUD_MCP_ORIGIN // 既有分支原样保留,不改写历史
}

/**
 * 原生:去掉 `cloud_` 前缀;历史 MCP:identity.name 本身即短名;非云工具返回 undefined。
 * 历史记录可能带 `CloudOperation` 之外的短名(0.2.8 的 `await`、`artifacts`、`schedule_*`):原样返回,
 * 由消费方的规则表决定怎么显示。
 */
export function cloudFacadeOperationName(display: CloudDisplay): CloudOperation | undefined {
  if (!isCloudFacadeTool(display)) return undefined
  const name = display.identity.name
  return (display.identity.source === "plugin" ? name.slice(NATIVE_PREFIX.length) : name) as CloudOperation
}

/** 只约束 2.x 规则动作、模型可见文字与第一方技能正文;历史会话记录照常显示。 */
export const RETIRED_MODEL_IDENTIFIERS = [
  "codepuppy_register",
  "codepuppy_await",
  "codepuppy_artifacts",
  "codepuppy_dispatch",
  "codepuppy_status",
  "codepuppy_cancel",
  "codepuppy_video_understand",
  "codepuppy_web_search",
  "codepuppy_web_fetch",
  "codepuppy_vision",
  "codepuppy_decide",
  "codepuppy_account_status",
] as const

/**
 * 只约束 2.x `Permission.Rule.action` 与第一方技能正文;外部 Claude 包别名映射(Bash → shell)
 * 与 v1 配置迁移(bash → shell、task → subagent)照常接受旧键。
 */
export const RETIRED_PERMISSION_KEYS = ["bash", "task", "list"] as const

/** `codepuppy-cloud` 对一次云调用是否已执行并扣费的域判定（I-46），经线缆原样传给工具。 */
export type CloudCallCertaintyV1 = "not-run" | "charged-unsaved" | "ran-result-lost" | "outcome-unknown"

/** 原生云工具失败时交给模型的输出(§4 第 6 项)。`code` / `message` 原样取自 `ApiErrorV1`。 */
export type CloudToolFailureV1 = {
  ok: false
  code: string
  message: string
  certainty?: CloudCallCertaintyV1
  retryable?: boolean
  request_id?: string
  allowance?: Record<string, unknown>
  next: "codepuppy_access" | "cloud_account_status" | "none"
}

/** `cloud_image_generate` 的入参与结果(§4 第 9 项)。`output_path` 相对会话项目根。 */
export type CloudImageGenerateInputV1 = { prompt: string; output_path?: string }
export type CloudImageGenerateResultV1 = { saved_path: string; width: 1024; height: 1024; sha256: string }
