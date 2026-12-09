// REQ-131 / #1130 —— Settings「工具」节的 IPC wire(main ↔ preload ↔ renderer)。
//
// 数据形状**不在这里重述**:inventory / record / selector 全部是引擎 wire 契约
// (`@opencode/schema/codepuppy-tool-inventory` / `codepuppy-tool-policy`)的类型再导出,renderer 与
// main 拿到的就是引擎 decode 过的那份;本文件只补 IPC 一层的结果包装(成功 / 稳定失败码)。
// 失败码是闭集且不携带路径、栈或引擎原文 —— renderer 只需要决定「显示哪句人话」。
import type {
  EffectiveToolPolicyReasonV1,
  EffectiveToolPolicyV1,
  ToolPolicyInventoryServiceV1,
  ToolPolicyInventoryToolV1,
  ToolPolicyInventoryV1,
} from "@opencode/schema/codepuppy-tool-inventory"
import type {
  ToolClass,
  ToolPolicyRecord,
  ToolPolicySelector,
  ToolPolicyState,
} from "@opencode/schema/codepuppy-tool-policy"

export type {
  EffectiveToolPolicyReasonV1,
  EffectiveToolPolicyV1,
  ToolClass,
  ToolPolicyInventoryServiceV1,
  ToolPolicyInventoryToolV1,
  ToolPolicyInventoryV1,
  ToolPolicyRecord,
  ToolPolicySelector,
  ToolPolicyState,
}

/**
 * 读侧失败:
 *  · `engine-unavailable` —— 引擎进程还没就绪 / 已退出;
 *  · `not-wired`          —— 引擎回 503:这台引擎没接 tool policy 面(standalone server);
 *  · `invalid-shape`      —— 引擎回了 200 但形状不合 wire 契约(main 侧再 decode 一次自证);
 *  · `request-failed`     —— 传输失败或其它非 2xx。
 * 四种都 fail-closed:renderer 不显示任何清单、也不放宽任何工具。
 */
export type ToolPolicyReadFailureCode = "engine-unavailable" | "not-wired" | "invalid-shape" | "request-failed"

/**
 * #1994 / DESIGN-desktop-sole-authority-and-ux §4.5.1:非 git 位置(含默认用户工作区)的工具记录与能力规则都落在这一个分区键下;
 * git 项目的分区键是项目 id。ext 的 `policyWorkspace` 与 main 的能力规则文件共用它。
 */
export const USER_GLOBAL_WORKSPACE = "user-global"

/** 三键审批的唯一词汇(联网卡与工具/目录/命令卡同名同义)。 */
export type ApprovalDecision = "deny" | "allow_once" | "allow_always"
export const isApprovalDecision = (value: unknown): value is ApprovalDecision =>
  value === "deny" || value === "allow_once" || value === "allow_always"

/** 能力规则(目录 / 命令 / 能力类)的持久作用域;由 ext 依请求真实 Location 决定,写进请求 metadata 的 `APPROVAL_SCOPE_KEY`。 */
export type ApprovalScope =
  | { kind: "project"; projectID: string; workspaceKey: string }
  | { kind: "user"; workspaceKey: typeof USER_GLOBAL_WORKSPACE }
export const APPROVAL_SCOPE_KEY = "codepuppyApprovalScope"

/**
 * 窗口内的「工具与网络」变化通知(#1994):审批卡的「始终允许」或设置页的写入成功后,渲染进程发一个同名
 * `CustomEvent`(`detail.origin` = 发出方),打开着的设置页据此静默重读。不过 preload,也不跨窗口。
 */
export const TOOL_POLICY_CHANGED_EVENT = "codepuppy:tool-policy-changed"
export type ToolPolicyChangedDetail = { origin: string }

export function parseApprovalScope(value: unknown): ApprovalScope | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined
  const record = value as Record<string, unknown>
  const keys = Object.keys(record).sort().join(",")
  if (record.kind === "user" && keys === "kind,workspaceKey" && record.workspaceKey === USER_GLOBAL_WORKSPACE)
    return { kind: "user", workspaceKey: USER_GLOBAL_WORKSPACE }
  if (record.kind === "project" && keys === "kind,projectID,workspaceKey" && typeof record.projectID === "string" && record.projectID.trim() && record.workspaceKey === record.projectID && record.projectID !== USER_GLOBAL_WORKSPACE)
    return { kind: "project", projectID: record.projectID, workspaceKey: record.projectID }
  return undefined
}

/**
 * Permission V2 形状的持久放行规则;`resource` 是请求 `save` 里的一项(可带 `*`)。`match: "exact"`:只放行与 `resource` 一字不差的那一条
 * (#2000:连接器声明的附加组件安装命令,main 保存时标上;`*`、`?` 都按原字符读)。
 */
export type CapabilityRule = { action: string; resource: string; effect: "allow"; match?: "exact" }
export type CapabilityRuleEntry = CapabilityRule & { at: string }

export function parseCapabilityRule(value: unknown): CapabilityRule | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined
  const record = value as Record<string, unknown>
  const keys = Object.keys(record).sort().join(",")
  if (keys !== "action,effect,resource" && keys !== "action,effect,match,resource") return undefined
  if (typeof record.action !== "string" || !record.action || typeof record.resource !== "string" || !record.resource || record.effect !== "allow") return undefined
  if (record.match !== undefined && record.match !== "exact") return undefined
  return { action: record.action, resource: record.resource, effect: "allow", ...(record.match === "exact" ? { match: "exact" as const } : {}) }
}

export function parseCapabilityRuleEntry(value: unknown): CapabilityRuleEntry | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined
  const { at, ...rest } = value as Record<string, unknown>
  const rule = parseCapabilityRule(rest)
  return rule && typeof at === "string" && !Number.isNaN(Date.parse(at)) ? { ...rule, at } : undefined
}

/**
 * `<userData>/state/policy/capability-rules.json`:main 独写,ext 只读。按 `account → workspaceKey` 分区;
 * 任一处不合形状 = 整份不可读(读方不放行任何规则,写方拒写),不在坏文件上猜。
 */
export type CapabilityRulesDocument = {
  version: 1
  partitions: Record<string, Record<string, CapabilityRuleEntry[]>>
}

export function parseCapabilityRulesDocument(value: unknown): CapabilityRulesDocument | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined
  const record = value as Record<string, unknown>
  if (Object.keys(record).sort().join(",") !== "partitions,version" || record.version !== 1) return undefined
  const partitions = record.partitions
  if (typeof partitions !== "object" || partitions === null || Array.isArray(partitions)) return undefined
  const out: CapabilityRulesDocument["partitions"] = {}
  for (const [account, workspaces] of Object.entries(partitions)) {
    if (!account || typeof workspaces !== "object" || workspaces === null || Array.isArray(workspaces)) return undefined
    out[account] = {}
    for (const [workspace, rules] of Object.entries(workspaces)) {
      if (!workspace || !Array.isArray(rules)) return undefined
      const parsed = rules.map(parseCapabilityRuleEntry)
      if (parsed.some((rule) => rule === undefined)) return undefined
      out[account]![workspace] = parsed as CapabilityRuleEntry[]
    }
  }
  return { version: 1, partitions: out }
}

export const capabilityRuleKey = (rule: CapabilityRule) => JSON.stringify([rule.action, rule.resource])

/** 清单分区 → 能力规则作用域:非 git 位置的分区键就是用户全局,其余是项目。 */
export function approvalScopeOfWorkspace(workspace: string): ApprovalScope {
  return workspace === USER_GLOBAL_WORKSPACE
    ? { kind: "user", workspaceKey: USER_GLOBAL_WORKSPACE }
    : { kind: "project", projectID: workspace, workspaceKey: workspace }
}

/** 引擎项目 id → 策略分区键:非 git 位置是引擎的 `global` 项目,归用户全局。ext(请求的 Location)与审批卡宿主(会话的项目)共用这一条。 */
export function workspaceOfProject(projectID: string): string {
  return projectID === "global" ? USER_GLOBAL_WORKSPACE : projectID
}

export const approvalScopeOfProject = (projectID: string): ApprovalScope => approvalScopeOfWorkspace(workspaceOfProject(projectID))

/**
 * 一次询问要看哪些分区里的「始终允许」(DESIGN §4.5.1:`managed-deny > every-time > project > user-global > default`)。
 * 规则只有 allow,deny 与每次确认在更前面判,所以 git 项目里依次看项目分区与用户全局分区即是这个顺序;非 git 位置只有用户全局。
 */
export function capabilityRuleWorkspaces(scope: ApprovalScope): readonly string[] {
  return scope.kind === "project" ? [scope.workspaceKey, USER_GLOBAL_WORKSPACE] : [USER_GLOBAL_WORKSPACE]
}

/**
 * 工具记录读写的分区选择(编排器裁决 r1):缺省 = 按 `directory` 所在位置(git 项目按项目、其余按用户全局);
 * `{ kind: "user" }` = 无论在哪都读写用户全局分区。`directory` 始终用于把请求路由到那个位置的引擎实例。
 */
export type ToolPolicyScope = { kind: "user" } | { kind: "project"; directory: string }
export type ToolPolicyTarget = { directory: string; scope?: ToolPolicyScope }

export type CapabilityScopeRules = { scope: ApprovalScope; rules: readonly CapabilityRuleEntry[]; unreadable?: true }

export type ToolPolicyInventoryResult =
  | {
      ok: true
      inventory: ToolPolicyInventoryV1
      /**
       * 已允许的文件夹与命令:先是清单分区自己的作用域,项目分区再跟一份用户全局的(两者都对这个项目生效)。
       * `unreadable` = 规则文件坏了,一条都不生效。
       */
      capabilities: readonly CapabilityScopeRules[]
    }
  | { ok: false; code: ToolPolicyReadFailureCode }

/**
 * 写侧失败(在读侧之上再加三种):
 *  · `quarantined`    —— 引擎回 409:策略文档待恢复,先「重置为安全默认」;
 *  · `invalid-record` —— 引擎回 400:记录不合 schema(例:service 层 enabled 未带 bindingDigest);
 *  · `write-failed`   —— 引擎回 500:落盘失败。
 */
export type ToolPolicyWriteFailureCode = ToolPolicyReadFailureCode | "quarantined" | "invalid-record" | "write-failed"

export type ToolPolicyWriteResult = { ok: true } | { ok: false; code: ToolPolicyWriteFailureCode }

export type ToolPolicyResetResult =
  | { ok: true; backup?: string }
  | { ok: false; code: ToolPolicyReadFailureCode | "write-failed" }

export type ToolPolicyApi = {
  inventory: (input: ToolPolicyTarget) => Promise<ToolPolicyInventoryResult>
  setRecord: (
    input: (ToolPolicyTarget & { record: ToolPolicyRecord }) | { capabilityScope: ApprovalScope; rules: readonly CapabilityRule[] },
  ) => Promise<ToolPolicyWriteResult>
  removeRecord: (
    input: (ToolPolicyTarget & { selector: ToolPolicySelector }) | { capabilityScope: ApprovalScope; rule: CapabilityRule },
  ) => Promise<ToolPolicyWriteResult>
  reset: (input: ToolPolicyTarget) => Promise<ToolPolicyResetResult>
}
