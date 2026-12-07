// DESIGN-desktop-sole-authority-and-ux §4.1.2 (#1994): the engine's own management tools (sessions, worktrees, models, MCP
// resources) keep working under Code Puppy's name. L0 only (ADR-029): the extension's tool.transform moves each tool of a
// rehomed namespace to `codepuppy` with get → remove → add, keeping the engine's executor, schemas and options; no upstream
// tool file is taken over. The rehomed namespaces are main's closed ledger (upstream-perception-dispositions.ts). The
// worktree hint the engine adds to the system prompt is rewritten to the new path by the shared request assembler
// (prompt-rebrand.ts `worktree-hint`).
//
// Order (I3): registered after `registerPolicy`, whose first transform records the early registry with the upstream IDs,
// and before its `seal()`, whose display and masking wrappers then see the rehomed IDs.
import type { Plugin } from "@opencode/plugin"
import { REHOMED_TOOL_NAMESPACES } from "../../ui-mac/src/main/upstream-perception-dispositions"
import { contextText, REHOME_NAMESPACE_DESCRIPTION_ID } from "./context-injection"

export const REHOMED_NAMESPACE = "codepuppy"

/** Each rehomed tool carries a token only this module mints, bound to the upstream ID it was moved from. */
const MARK = Symbol.for("codepuppy.rehomed-tool")
const minted = new WeakMap<object, string>()

/** The upstream effective name a tool was moved from, when this module moved it; a forged mark is not one. */
export function rehomedFrom(tool: object): string | undefined {
  const token = (tool as Record<symbol, unknown>)[MARK]
  return typeof token === "object" && token !== null ? minted.get(token) : undefined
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
      minted.set(token, id)
      editor.remove(id)
      editor.add({ ...tool, options: { ...tool.options, namespace: REHOMED_NAMESPACE }, [MARK]: token } as typeof tool)
    }
  })
}
