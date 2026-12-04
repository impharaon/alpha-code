import type { McpStatus } from "../../shared/engine-types"

/** 引擎自己的 OAuth 集成负责授权、拉起系统浏览器与令牌存放(stores/engine-sync 的 `mcp.authenticate`)。 */
export type McpAuthenticator = { mcp: { authenticate(directory: string | undefined, name: string): Promise<McpStatus> } }

export async function authenticatePackageMcp(auth: McpAuthenticator | undefined, directory: string | undefined, name: string) {
  if (!auth) return { ok: false as const, reason: "no server" }
  try {
    const status = await auth.mcp.authenticate(directory, name)
    return status.status === "connected" || status.status === "disabled" ? { ok: true as const } : { ok: false as const, reason: "auth-failed" }
  } catch {
    return { ok: false as const, reason: "auth-failed" }
  }
}
