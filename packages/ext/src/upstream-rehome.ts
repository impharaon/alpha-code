// DESIGN-desktop-sole-authority-and-ux §4.1.2 (#1994): the engine's own management tools (sessions, worktrees, models, MCP
// resources) keep working under Code Puppy's name. L0 only (ADR-029): the extension's tool.transform moves each tool of a
// rehomed namespace to `codepuppy` with get → remove → add, keeping the engine's executor, schemas and options; no upstream
// tool file is taken over. The rehomed namespaces are main's closed ledger (upstream-perception-dispositions.ts). A tool of
// a nested namespace keeps the rest of its path in its name (`opencode.session` + `move` is `codepuppy` + `session_move`), so
// the ID people's saved policies and the settings page know does not depend on how upstream groups its tools. The
// worktree hint the engine adds to the system prompt is rewritten to the new path by the shared request assembler
// (prompt-rebrand.ts `worktree-hint`).
//
// Order (I3): registered after `registerPolicy`, whose first transform records the early registry with the upstream IDs,
// and before its `seal()`, whose display and masking wrappers then see the rehomed IDs.
import type { Plugin } from "@opencode/plugin"
import { REHOMED_TOOL_NAMESPACES } from "../../ui-mac/src/main/upstream-perception-dispositions"
import { contextText, REHOME_NAMESPACE_DESCRIPTION_ID } from "./context-injection"

export const REHOMED_NAMESPACE = "codepuppy"

/**
 * Each rehomed tool carries a token only this module mints, bound to the upstream ID it was moved from and to the tool it
 * became: its name, its ID and the `codepuppy` namespace. A token copied onto another tool names a different tool.
 */
const MARK = Symbol.for("codepuppy.rehomed-tool")
/** `opencode.session` + `move` → `session_move`; a tool directly under `opencode` keeps its name. */
const rehomedName = (namespace: string, name: string) => [...namespace.split(".").slice(1), name].join("_")
type Minted = { readonly upstreamId: string; readonly name: string; readonly id: string; readonly namespace: string }
const minted = new WeakMap<object, Minted>()

/** The upstream effective name a tool was moved from, when this module moved this very tool; a forged or copied mark is not one. */
export function rehomedFrom(tool: { readonly name?: string; readonly id?: string; readonly options?: { readonly namespace?: string } }): string | undefined {
  const token = (tool as Record<symbol, unknown>)[MARK]
  const record = typeof token === "object" && token !== null ? minted.get(token) : undefined
  if (!record || tool.name !== record.name || tool.options?.namespace !== record.namespace) return
  if (tool.id !== undefined && tool.id !== record.id) return
  return record.upstreamId
}

type Context = Parameters<Plugin.Plugin["setup"]>[0]

export async function registerUpstreamRehome(context: Pick<Context, "tool">) {
  await context.tool.transform((editor) => {
    const moved = editor.list().filter((tool) => tool.options?.namespace !== undefined && REHOMED_TOOL_NAMESPACES.includes(tool.options.namespace))
    if (!moved.length) return
    editor.namespace({ name: REHOMED_NAMESPACE, description: contextText(REHOME_NAMESPACE_DESCRIPTION_ID) })
    for (const { id } of moved) {
      const tool = editor.get(id)
      if (!tool) continue
      const token = {}
      editor.remove(id)
      editor.add({ ...tool, name: rehomedName(tool.options!.namespace!, tool.name), options: { ...tool.options, namespace: REHOMED_NAMESPACE }, [MARK]: token } as typeof tool)
      // The ID the engine gave it; a tool the engine refused is not found, and its token vouches for nothing.
      const added = editor.list().find((entry) => (entry as Record<symbol, unknown>)[MARK] === token)
      if (added) minted.set(token, { upstreamId: id, name: added.name, id: added.id, namespace: REHOMED_NAMESPACE })
    }
  })
}
