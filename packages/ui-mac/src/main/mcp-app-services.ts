import type { McpUiResourceRead } from "@opencode/util/codepuppy-mcp-runtime"
import { resolveMcpIcons, type SafeIcon } from "../shared/mcp-safe-icons"
import type { McpAppServices } from "./mcp-app-bridge"
import type { createMcpRuntimeClient, McpRuntimeRequest } from "../../../ext/host/main/mcp-runtime-message"

type Runtime = Pick<ReturnType<typeof createMcpRuntimeClient>, "request">
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)

/**
 * AC-06 / §4.6: raw tool icons become SafeIcon here and nowhere else. Each tool keeps its first icon that passes
 * validation (theme-matching first); a tool without one gets no entry, so the card keeps its placeholder.
 */
export function mcpToolIconsOf(serverKey: string, raw: unknown, theme: "light" | "dark"): Record<string, SafeIcon> {
  const out: Record<string, SafeIcon> = {}
  if (!record(raw)) return out
  for (const [tool, icons] of Object.entries(raw)) {
    const safe = resolveMcpIcons({ serverKey, icons })
    const pick = safe.find((icon) => icon.theme === theme) ?? safe.find((icon) => !icon.theme) ?? safe[0]
    if (pick) out[tool] = pick
  }
  return out
}

/** The key of a (project Location, server) pair main resolved from that project's tool card. */
export const mcpAppBindingKey = (directory: string, serverKey: string) => JSON.stringify([directory, serverKey])

/**
 * App services over the runtime relay (§4.5 R-D). Every call goes to the Location of the view's own project
 * (`owner.directory`), never to whichever project last used the same serverKey.
 */
export function createMcpAppServices(runtime: () => Runtime | undefined): McpAppServices {
  const ask = <T>(request: McpRuntimeRequest, signal?: AbortSignal) => {
    const live = runtime()
    if (!live) return Promise.reject(new Error("This MCP server is no longer connected."))
    return live.request<T>(request, signal)
  }
  return {
    resource: (owner, uri) => ask<McpUiResourceRead | undefined>({ op: "apps.resource", directory: owner.directory, serverKey: owner.serverKey, uri }),
    toolVisibility: (owner, name) =>
      ask<readonly ("model" | "app")[] | undefined>({ op: "apps.toolVisibility", directory: owner.directory, serverKey: owner.serverKey, name }),
    callTool: (owner, name, args, signal) =>
      ask(
        {
          op: "apps.callTool",
          directory: owner.directory,
          owner: { serverKey: owner.serverKey, sessionID: owner.sessionID, toolCallID: owner.toolCallID },
          name,
          args,
        },
        signal,
      ),
    readResource: (owner, uri, signal) => ask({ op: "apps.readResource", directory: owner.directory, serverKey: owner.serverKey, uri }, signal),
    setModelContext: (owner, viewId, context) =>
      ask<void>({ op: "apps.modelContext", directory: owner.directory, sessionID: owner.sessionID, viewId, context }),
  }
}

