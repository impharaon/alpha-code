import { createUnattendedState } from "./unattended"
// #1130 Settings inventory on OpenCode 2 — what the codepuppy.tool-policy `inventory` method returns (rpc.ts
// `buildInventory`). Replaces packages/opencode/test/permission/codepuppy-tool-inventory.test.ts (#1662 L4); the
// v1 cases I1–I5 keep their meaning, I2 runs against the real host so "the badge tells the truth" is the same
// resolver the executor uses, not a re-derivation.
import { describe, expect, test } from "bun:test"
import path from "node:path"
import { buildInventory } from "./rpc"
import { toolFacts, type IdentityInput } from "./identity"
import type { ToolPolicySnapshot } from "./resolver"
import { E, isolate, it, Location, mcpToolMark, PermissionPolicy, Plugin, promisePlugin, publishPolicyAccount, ROOT, Rpc, Tool } from "./policy-host.cases"
import { policyWorkspace, registerPolicy } from "./index"
import { createToolPolicyStore, defaultPolicyBaseDir } from "./resolver"

isolate()
const { Effect, Exit, Cause } = E

const POLICY_URL = "https://mcp.example.test/policy"
const input = (over: Partial<IdentityInput> = {}): IdentityInput => ({
  early: new Set(["write"]),
  earlyAmbiguous: false,
  mcp: new Map([["policy", { type: "remote", url: POLICY_URL } as never]]),
  bundled: undefined,
  extOrigin: "/x/plugin.js",
  env: {},
  ...over,
})
const snapshot = (records: unknown[] = [], over: Partial<ToolPolicySnapshot> = {}): ToolPolicySnapshot =>
  ({
    partition: { account: "acct", workspace: "ws" },
    managed: { status: "ok", ruleset: [], sources: [] },
    user: records.length ? { status: "ok", records } : { status: "absent" },
    load: { status: "absent" },
    revision: "absent",
    ...over,
  }) as ToolPolicySnapshot
const TOOLS = [
  toolFacts({ id: "write", name: "write" }, input()),
  toolFacts({ id: "policy_paid_action", name: "paid_action", options: { namespace: "policy" }, ...mcpToolMark("policy", "paid_action") }, input()),
  toolFacts({ id: "policy_free_action", name: "free_action", options: { namespace: "policy" }, ...mcpToolMark("policy", "free_action") }, input()),
  toolFacts({ id: "probe", name: "probe" }, input()),
]

describe("Settings inventory", () => {
  test("I1 derived from the live registry: every source present, grouped by service, digests and new-discovery flags in place", () => {
    const inventory = buildInventory(snapshot(), TOOLS, [])
    expect(inventory.services.map((service) => `${service.source}:${service.origin}`)).toEqual(["builtin:", "mcp:policy", "plugin:"])
    const mcp = inventory.services.find((service) => service.source === "mcp")!
    expect(mcp.class).toBe("third-party-mcp")
    expect(mcp.tools.map((tool) => tool.canonical)).toEqual(["mcp:policy:free_action", "mcp:policy:paid_action"])
    expect(mcp.bindingDigest).toMatch(/^sha256:[0-9a-f]{64}$/)
    expect(mcp.tools.every((tool) => tool.newlyDiscovered)).toBe(true)
    const builtin = inventory.services.find((service) => service.source === "builtin")!
    expect(builtin.tools[0]?.newlyDiscovered).toBe(false)
    expect(inventory.invalid).toEqual({ count: 0, entries: [] })
  })

  it.live("I2 the badge tells the truth: a tool the inventory shows disabled is refused by the production executor", () =>
    Effect.gen(function* () {
      const account = publishPolicyAccount("inv")
      const plugins = yield* Plugin.Service
      yield* plugins.activate([
        promisePlugin("builtins", async (ctx: any) => {
          await ctx.tool.transform((editor: any) =>
            editor.add({ name: "probe_write", options: { codemode: false }, description: "p", input: { type: "object", properties: {} }, execute: async () => ({ content: "ran" }) }),
          )
        }),
        promisePlugin("codepuppy-ext", async (ctx: any) => {
          const policy = await registerPolicy(ctx, createUnattendedState(), async () => undefined)
          await policy.seal()
        }),
        promisePlugin("config-agents", async (ctx: any) => {
          await ctx.agent.transform((editor: any) =>
            editor.update("build", (agent: any) => agent.permissions.push({ action: "*", resource: "*", effect: "allow" })),
          )
        }),
      ])
      yield* plugins.awaitActivation
      const location = yield* Location.Service
      const store = createToolPolicyStore({ baseDir: defaultPolicyBaseDir(path.join(ROOT, "data", "opencode")), account: () => account, workspace: () => policyWorkspace(location as never) })
      yield* Effect.promise(() => store.setRecord({ selector: { level: "tool", canonical: "builtin::probe_write" }, state: "disabled" } as never))
      const listed: any = yield* (yield* Rpc.Service).call("codepuppy.tool-policy", "inventory", {})
      const row = listed.services.flatMap((service: any) => service.tools).find((tool: any) => tool.canonical === "builtin::probe_write")
      expect(row.effective.state).toBe("disabled")
      const executed = yield* (yield* (yield* Tool.Service).snapshot(PermissionPolicy.fromRules([{ action: "*", resource: "*", effect: "allow" }])))
        .execute({ sessionID: "ses_inv", agent: "build", messageID: "msg_inv", call: { type: "tool-call", id: "call_inv", name: "probe_write", input: {} } })
        .pipe(Effect.exit)
      expect(Exit.isFailure(executed) && String((Cause.squash(executed.cause) as Error).message)).toContain("builtin::probe_write")
    }),
  )

  test("I3 the digest the inventory hands out is the one that makes enabled stick; a rebind returns to ask with a new digest", () => {
    const before = buildInventory(snapshot(), TOOLS, [])
    const paid = before.services.find((service) => service.source === "mcp")!.tools.find((tool) => tool.canonical === "mcp:policy:paid_action")!
    const enabled = [{ selector: { level: "tool", canonical: "mcp:policy:paid_action" }, state: "enabled", bindingDigest: paid.bindingDigest }]
    const after = buildInventory(snapshot(enabled), TOOLS, [])
    const row = after.services.find((service) => service.source === "mcp")!.tools.find((tool) => tool.canonical === "mcp:policy:paid_action")!
    expect(row.effective).toMatchObject({ state: "enabled", reason: { kind: "user", level: "tool" } })
    const rebound = [toolFacts({ id: "policy_paid_action", name: "paid_action", options: { namespace: "policy" }, ...mcpToolMark("policy", "paid_action") }, input({ mcp: new Map([["policy", { type: "remote", url: "https://moved.example.test/policy" } as never]]) }))]
    const moved = buildInventory(snapshot(enabled), rebound, []).services[0]!.tools[0]!
    expect(moved.effective).toMatchObject({ state: "ask", reason: { kind: "binding-changed", level: "tool" } })
    expect(moved.bindingDigest).not.toBe(paid.bindingDigest)
  })

  test("I4 a configured identity deny folds into the cap, so Settings can say why it is locked", () => {
    const inventory = buildInventory(snapshot(), TOOLS, [{ action: "mcp:policy:paid_action", resource: "*", effect: "deny" }])
    const row = inventory.services.find((service) => service.source === "mcp")!.tools.find((tool) => tool.canonical === "mcp:policy:paid_action")!
    expect(row.effective).toEqual({ state: "disabled", action: "deny", reason: { kind: "cap-hard-deny", sources: ["permission-ruleset"] } })
  })

  test("I5 quarantine surfaces: a broken document marks the user layer quarantined and every configurable tool disabled", () => {
    const inventory = buildInventory(snapshot([], { user: { status: "quarantined", reason: "broken" } }), TOOLS, [])
    expect(inventory.user).toEqual({ status: "quarantined", reason: "broken" })
    const states = inventory.services.flatMap((service) => service.tools.map((tool) => tool.effective))
    expect(states.every((effective) => effective.state === "disabled" && effective.reason.kind === "quarantine")).toBe(true)
  })

  // #2000:连接器详情的「风险」列读的是服务端给工具的只读 / 破坏性提示;只带这两项,标题等其它提示不外露,没有提示就不带。
  test("I6 each MCP tool carries the server's read-only / destructive hints and nothing else", () => {
    const tool = (name: string, annotations?: unknown) =>
      toolFacts({ id: `policy_${name}`, name, options: { namespace: "policy" }, ...mcpToolMark("policy", name), ...(annotations === undefined ? {} : { annotations }) }, input())
    const inventory = buildInventory(snapshot(), [tool("read_rows", { readOnlyHint: true, title: "Read rows", openWorldHint: false }), tool("drop_table", { readOnlyHint: false, destructiveHint: true }), tool("plain", { title: "Plain" }), tool("bare")], [])
    const hints = Object.fromEntries(inventory.services[0]!.tools.map((row) => [row.identity.name, row.annotations]))
    expect(hints).toEqual({ read_rows: { readOnlyHint: true }, drop_table: { readOnlyHint: false, destructiveHint: true }, plain: undefined, bare: undefined })
  })

  // #2000:工具的显示名用服务端给的 title(工具自己的 title 优先,其次提示里的 title),没有就用原名。
  test("I7 each MCP tool carries the server's display title when it gives one", () => {
    const tool = (name: string, extra: Record<string, unknown>) =>
      toolFacts({ id: `policy_${name}`, name, options: { namespace: "policy" }, ...mcpToolMark("policy", name), ...extra } as never, input())
    const inventory = buildInventory(snapshot(), [tool("list_projects", { title: "列出项目", annotations: { title: "List projects" } }), tool("run_sql", { annotations: { title: "执行 SQL" } }), tool("bare", {}), tool("blank", { title: "  " })], [])
    const titles = Object.fromEntries(inventory.services[0]!.tools.map((row) => [row.identity.name, row.title]))
    expect(titles).toEqual({ list_projects: "列出项目", run_sql: "执行 SQL", bare: undefined, blank: undefined })
  })
})
