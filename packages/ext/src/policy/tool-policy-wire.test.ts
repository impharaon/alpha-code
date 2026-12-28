// What tools go by, held to the sample the native client is held to as well
// (codepuppy-desktop/crates/codepuppy-permissions/src/tool_inventory.rs): its page of the tools says what this resolver decides.
import { expect, test } from "bun:test"
import wire from "../../../../codepuppy-desktop/crates/codepuppy-permissions/testdata/tool-policy.json"
import { canonicalToolIdentity } from "../../../schema/src/tool-identity"
import {
  classifyTool,
  parseToolPolicyDocument,
  selectorKey,
  type ToolPolicySelector,
  type ToolPolicySubject,
} from "../../../schema/src/codepuppy-tool-policy"
import { resolveToolPolicy, type ToolPolicyUserLayer } from "./resolver"

function layer(rules: unknown): ToolPolicyUserLayer {
  if (rules === undefined) return { status: "absent" }
  if (rules === "damaged") return { status: "quarantined", reason: "r" }
  return { status: "ok", records: parseToolPolicyDocument({ version: 1, partition: { account: "a", workspace: "w" }, records: rules }).records }
}

test("the engine decides each case as the sample has it", () => {
  const tools = wire.tools as unknown as Record<string, ToolPolicySubject & { class: string; canonical: string }>
  for (const one of wire.cases as { case: string; tool: string; project?: unknown; everywhere?: unknown; state: string }[]) {
    const tool = tools[one.tool]!
    expect(classifyTool(tool) as string, one.case).toBe(tool.class)
    expect(canonicalToolIdentity(tool.identity), one.case).toBe(tool.canonical)
    const caps = { managed: { status: "ok", ruleset: [], sources: [] } } as const
    const decided = resolveToolPolicy({ subject: tool, caps, user: layer(one.project), fallback: layer(one.everywhere) })
    expect(decided.state as string, one.case).toBe(one.state)
  }
})

test("a rule is told from every other by its key", () => {
  for (const rule of wire.rules) expect(selectorKey(rule.selector as ToolPolicySelector)).toBe(rule.key)
  expect(new Set(wire.rules.map((rule) => rule.key)).size).toBe(wire.rules.length)
})
