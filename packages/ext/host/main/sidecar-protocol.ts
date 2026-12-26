// main ↔ sidecar 控制协议的唯一属主(DESIGN-desktop-build-and-delivery-tiers §4.6 R-06)。
// sidecar.ts 顶层 registerHooks / getParentPort() 让它不能被 import,所以协议类型与解析器住在这里:sidecar、server 与发版级
// 围栏 harness(native/codepuppy-fence/test/packaged-*.ts)消费同一份导出 —— 改了启动或修订字段而未同步发送方,typecheck 即红。
// 本模块无副作用:解析只校验,不发布 bootstrap / 凭据 / 包管理环境(发布仍由 sidecar 的 start 生命周期做)。
import type { EgressProxyEnvV1 } from "./sidecar-env"
import { parseCodePuppyBootstrap, type CodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { parseCodePuppyCredentials, type CodePuppyCredentials } from "@opencode/util/codepuppy-credentials"
import type { PluginMcpProxies } from "@opencode/util/codepuppy-plugin-mcp"
import type {
  ConnectorLaunchSidecarMessage,
  PinnedFileCancel,
  PinnedFileRequest,
} from "../../../util/src/codepuppy-connector-launch"
import {
  parsePackageManagerEnvironment,
  type PackageManagerEnvironment,
  type PackageManagerEnvironmentRequest,
} from "../shared/package-manager-environment"
import type { ExtensionRuntimeSnapshotV1 } from "../shared/extension-runtime-snapshot"
import type { HostCodeBeginRequest, HostCodeSettle, RuntimePluginRefusal } from "../shared/host-code"
import { parseFenceRevision, type FenceRevisionAck, type FenceRevisionCommand, type UnfenceRequest } from "../shared/execution-wire"
import type { ProcessFenceStartInput } from "./process-fence-apply"
import { parseSidecarStopCommand, type SidecarStopCommand } from "./sidecar-stop"
import { parseWriteProbeCommand, type WorkspaceWriteProbeCommand, type WorkspaceWriteProbeReply } from "./workspace-write-probe"
import {
  parseProjectConfigViewRequest,
  type ProjectConfigViewReply,
  type ProjectConfigViewRequest,
} from "./project-config-view-message"
import {
  parseCredentialsMessage,
  type CredentialsMessage,
  type CredentialsPublished,
  type CredentialsRequest,
  type CredentialsUnavailable,
} from "./sidecar-credentials"
import type { SidecarReadyMessage } from "./sidecar-ready-message"
import type { SkillConsentRequestMessage } from "./skill-consent-message"
import type { McpRuntimeSidecarMessage } from "./mcp-runtime-message"

export type { FenceRevisionCommand, FenceRevisionAck } from "../shared/execution-wire"

export type StartCommand = {
  type: "start"
  hostname: string
  port: number
  /** 密钥:只在这里,永不进启动文档,也不进 sidecar 环境(I1)。 */
  password: string
  /**
   * REQ-159 `#1321`:进程围栏 —— main 已试编译通过的 profile 全文 + 原生模块绝对路径 + 启动前的代理环境快照。
   * darwin 上**必须**在场:缺席即拒绝启动(没有围栏的引擎不许起)。非 darwin 没有 seatbelt,不带。
   */
  fence?: ProcessFenceStartInput & { originalProxyEnvironment: Record<string, string | undefined> }
  /** `#1698`:这一代的启动文档,main 用 codepuppy-bootstrap-build.ts 构建。 */
  bootstrap: CodePuppyBootstrap
  packageManagerEnvironment: PackageManagerEnvironment
  /** DESIGN-stored-credentials-fence §4.2 T1:Code Puppy 凭据存放点的整表(`{}` 合法)。 */
  credentials: CodePuppyCredentials
  runtimeSnapshot?: ExtensionRuntimeSnapshotV1
  pluginMcpProxies?: PluginMcpProxies
}

export type PluginMcpProxyUpdate = { type: "plugin-mcp-proxies"; revision: number; bindings: PluginMcpProxies }

/** main → sidecar 的全部控制消息。 */
export type SidecarControlMessage =
  | StartCommand
  | SidecarStopCommand
  | WorkspaceWriteProbeCommand
  | FenceRevisionCommand
  | ProjectConfigViewRequest
  | CredentialsMessage
  | PluginMcpProxyUpdate
  | { type: "egress-proxy"; environment: EgressProxyEnvV1 }

/** sidecar → main 的全部消息(#613:ready 携带注入失败与 prewarm 结局,形状在 sidecar-ready-message.ts)。 */
export type SidecarMessage =
  /** `revision`:包插件列表在本进程里最近一次送达的那一版;读不到列表时没有。 */
  | { type: "engine.heartbeat"; refusals: RuntimePluginRefusal[]; revision?: number }
  | HostCodeBeginRequest
  | HostCodeSettle
  | { type: "plugin-mcp-proxies-ready"; revision: number }
  | SidecarReadyMessage
  | { type: "stopped" }
  | { type: "error"; error: { message: string; stack?: string } }
  | WorkspaceWriteProbeReply
  | FenceRevisionAck
  | UnfenceRequest
  | ProjectConfigViewReply
  | CredentialsRequest
  | PackageManagerEnvironmentRequest
  | CredentialsUnavailable
  | CredentialsPublished
  | ConnectorLaunchSidecarMessage
  | PinnedFileRequest
  | PinnedFileCancel
  | SkillConsentRequestMessage
  | McpRuntimeSidecarMessage

export interface SidecarControlPort {
  post(message: SidecarControlMessage): void
}

export type SidecarCommandParseResult =
  | { kind: "command"; command: SidecarControlMessage }
  | { kind: "ignored" }
  /** 带 `type:"start"` 但必需字段或嵌套文档不合法:sidecar 立即 error + exit(1),不让 main 等到 ready 超时。 */
  | { kind: "invalid-start"; detail: string }

const isRecord = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === "object" && !Array.isArray(value)

/** 无副作用:只校验并返回 typed 命令;未知消息 ⇒ ignored。 */
export function parseSidecarCommand(value: unknown): SidecarCommandParseResult {
  if (!isRecord(value)) return { kind: "ignored" }
  const command = (parsed: SidecarControlMessage | undefined): SidecarCommandParseResult =>
    parsed ? { kind: "command", command: parsed } : { kind: "ignored" }
  switch (value.type) {
    case "egress-proxy": {
      const env = value.environment
      if (!isRecord(env) || typeof env.NO_PROXY !== "string" || typeof env.no_proxy !== "string" || [env.HTTP_PROXY, env.HTTPS_PROXY].some(v => v !== undefined && typeof v !== "string")) return { kind: "ignored" }
      return command({ type: "egress-proxy", environment: env as EgressProxyEnvV1 })
    }
    case "plugin-mcp-proxies":
      // bindings 的逐条判据在 publishPluginMcpProxies(坏了只丢这一条更新,不停引擎)。
      return Number.isSafeInteger(value.revision) && "bindings" in value
        ? command({ type: "plugin-mcp-proxies", revision: Number(value.revision), bindings: value.bindings as PluginMcpProxies })
        : { kind: "ignored" }
    case "stop":
      return command(parseSidecarStopCommand(value))
    case "write-probe":
      return command(parseWriteProbeCommand(value))
    case "fence-revision":
      return command(parseFenceRevision(value))
    case "project-config-view":
      return command(parseProjectConfigViewRequest(value))
    case "credentials": {
      const message = parseCredentialsMessage(value)
      if (!message) console.warn("Code Puppy credentials: a malformed credentials message from main was dropped")
      return command(message)
    }
    case "start":
      try {
        return { kind: "command", command: parseStartCommand(value) }
      } catch (error) {
        return { kind: "invalid-start", detail: error instanceof Error ? error.message : String(error) }
      }
    default:
      return { kind: "ignored" }
  }
}

function parseStartCommand(value: Record<string, unknown>): StartCommand {
  if (typeof value.hostname !== "string") throw new Error("start command: hostname must be a string")
  if (typeof value.port !== "number") throw new Error("start command: port must be a number")
  if (typeof value.password !== "string") throw new Error("start command: password must be a string")
  if (value.pluginMcpProxies !== undefined && !isRecord(value.pluginMcpProxies))
    throw new Error("start command: pluginMcpProxies must be an object")
  const fence = value.fence === undefined ? undefined : parseFence(value.fence)
  return {
    type: "start",
    hostname: value.hostname,
    port: value.port,
    password: value.password,
    ...(fence ? { fence } : {}),
    bootstrap: parseCodePuppyBootstrap(value.bootstrap),
    packageManagerEnvironment: parsePackageManagerEnvironment(value.packageManagerEnvironment),
    credentials: parseCodePuppyCredentials(value.credentials),
    ...(value.pluginMcpProxies === undefined ? {} : { pluginMcpProxies: value.pluginMcpProxies as PluginMcpProxies }),
  }
}

function parseFence(value: unknown): NonNullable<StartCommand["fence"]> {
  if (!isRecord(value) || typeof value.profile !== "string" || typeof value.addonPath !== "string")
    throw new Error("start command: fence needs profile and addonPath strings")
  const proxies = value.originalProxyEnvironment
  if (!isRecord(proxies) || Object.values(proxies).some((entry) => entry !== undefined && typeof entry !== "string"))
    throw new Error("start command: fence.originalProxyEnvironment must map names to strings")
  return {
    profile: value.profile,
    addonPath: value.addonPath,
    originalProxyEnvironment: proxies as Record<string, string | undefined>,
  }
}
