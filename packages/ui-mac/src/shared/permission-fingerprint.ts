// Slice 2c(#1910,ADR-056 决定 2「目录写审批指纹 directory-write-approval」):审批请求指纹与目录写授权的自有契约。
//
// 逐字承接 `engine-adapter/contract/receipts.ts`(ADR-033 回执合同的快照指纹)与冻结包 `permission-v1-adapter.ts`
// 的 v1 卡片指纹,零 import:main(`directory-write-approval.ts` 的回复前复核)与 renderer(审批卡点击)读同一份,
// 适配层随 2e 删除后指纹算法不变。
//
// 指纹 = 交给界面的那份请求的 `{sessionID, permission, patterns, always, metadata, tool}` 经 `canonicalJson`
// 序列化后的 sha256(小写十六进制)。任何一个字节的差异都换指纹 —— 回复前重读到的请求与所显示的不同即判冲突。

/** 指纹覆盖的请求事实(引擎 PermissionRequest 的子集;多余字段结构兼容即忽略)。 */
export type PermissionFingerprintFacts = {
  id: string
  sessionID: string
  permission: string
  patterns: string[]
  metadata: { [key: string]: unknown }
  always: string[]
  tool?: { messageID: string; callID: string }
}

export type PermissionDecision = "once" | "always" | "reject"

export const PERMISSION_V1_FINGERPRINT_PREFIX = "engine-v1:"

/** 冻结界面 v1 通道给卡片铸的指纹(wire 上不带回;回复前复核时与快照指纹二者择一相等即可)。 */
export function permissionV1Fingerprint(requestID: string): string {
  return `${PERMISSION_V1_FINGERPRINT_PREFIX}${requestID}`
}

/** Canonical JSON:键按 localeCompare 排序、丢 undefined、数组保序。 */
export function canonicalJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`
  if (value && typeof value === "object") {
    const entries = Object.entries(value)
      .filter(([, item]) => item !== undefined)
      .sort(([left], [right]) => left.localeCompare(right))
    return `{${entries.map(([key, item]) => `${JSON.stringify(key)}:${canonicalJson(item)}`).join(",")}}`
  }
  const encoded = JSON.stringify(value)
  if (encoded === undefined) throw new Error("permission request contains a non-JSON value")
  return encoded
}

/** 所显示请求的快照指纹。 */
export async function requestFingerprint(request: PermissionFingerprintFacts) {
  const facts = {
    sessionID: request.sessionID,
    permission: request.permission,
    patterns: request.patterns,
    always: request.always,
    metadata: request.metadata,
    tool: request.tool,
  }
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(canonicalJson(facts)))
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("")
}

/** 一个引擎源一张:只有审批卡上真实点下的那次「写这个目录」才登记授权动作,普通回复没有。 */
const directoryApprovals = new Map<string, { decision: PermissionDecision; approve: () => Promise<void> }>()

/** 审批卡点击时登记;返回撤销函数(只撤销自己仍持有的那一条)。 */
export function prepareDirectoryWriteApproval(origin: string, requestID: string, decision: PermissionDecision, approve: () => Promise<void>) {
  const key = JSON.stringify([new URL(origin).origin, requestID])
  const entry = { decision, approve }
  directoryApprovals.set(key, entry)
  return () => {
    if (directoryApprovals.get(key) === entry) directoryApprovals.delete(key)
  }
}

/** 回复前执行登记过的授权:同源同请求、决定一致且不是拒绝才执行。 */
export async function approveDirectoryBeforeReply(origin: string, input: { requestID: string; decision: PermissionDecision }) {
  const entry = directoryApprovals.get(JSON.stringify([new URL(origin).origin, input.requestID]))
  if (input.decision !== "reject" && entry?.decision === input.decision) await entry.approve()
}
