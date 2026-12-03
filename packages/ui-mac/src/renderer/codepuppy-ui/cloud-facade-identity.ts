// #934 / #1897 — 第一方云工具的 identity 判定,时间线产物行、生图卡(timeline-model)与工具卡规则
// (tool-card-model)共用 schema 的同一枚铸币(`isCloudFacadeTool` / `cloudFacadeOperationName`),不各自手写。
//
// 两代记录都认:原生插件工具(source="plugin", origin="codepuppy-cloud", authority="codepuppy-cloud",
// 名字在 CLOUD_NATIVE_TOOLS 里)与 0.2.8 / 0.3.0 的云 MCP 记录(source="mcp", origin="codepuppy")。
// MCP 那支**不比对 authority**:#879 审计终轮裁定按 authority 判会误杀现网真实云产物行;原生那支的 authority
// 只有 ext 在随包清单核验通过时才铸得出(ADR-041 #1897 修订),第三方插件同名工具铸不出。
// 别名(part.tool)不参与判定;快照缺失(历史行)/形状非法 一律不认(fail-closed)。
import { cloudFacadeOperationName, type CloudOperation } from "@opencode/schema/codepuppy-cloud-tools"

type Snapshot = Parameters<typeof cloudFacadeOperationName>[0]

function snapshotOf(part: unknown): Snapshot | undefined {
  if (typeof part !== "object" || part === null) return undefined
  const display = (part as { display?: unknown }).display
  if (typeof display !== "object" || display === null) return undefined
  const { identity, authority } = display as { identity?: unknown; authority?: unknown }
  if (typeof identity !== "object" || identity === null) return undefined
  const record = identity as { source?: unknown; origin?: unknown; name?: unknown }
  if (typeof record.source !== "string" || typeof record.origin !== "string" || typeof record.name !== "string") return undefined
  const kind = typeof authority === "object" && authority !== null ? (authority as { kind?: unknown }).kind : undefined
  return {
    identity: { source: record.source, origin: record.origin, name: record.name },
    authority: { kind: typeof kind === "string" ? kind : "not-asserted" },
  } as Snapshot
}

/** 这次工具调用的云操作名(原生去掉 `cloud_`,历史 MCP 即短名);非第一方云工具 ⇒ undefined。 */
export function cloudOperationOfPart(part: unknown): CloudOperation | undefined {
  const snapshot = snapshotOf(part)
  return snapshot ? cloudFacadeOperationName(snapshot) : undefined
}

export function isCloudFacadeToolPart(part: unknown): boolean {
  return cloudOperationOfPart(part) !== undefined
}
