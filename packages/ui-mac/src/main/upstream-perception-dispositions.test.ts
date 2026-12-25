// DESIGN-desktop-sole-authority-and-ux §4.1.4 (#1994), AC-01: the upstream capabilities the real engine registers equal
// the closed ledger row for row. Integration: every internal plugin of the real engine (before the hosted Console
// exclusion) is activated in core's plugin test host; what each one adds is read back from the real registries.
import { expect, test } from "bun:test"
import { createHash } from "node:crypto"
import os from "node:os"
import { Effect, Layer } from "effect"
import { ConfigFlag } from "@opencode/schema/config/flag"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { Location } from "@opencode/core/location"
import { PluginInternal } from "@opencode/core/plugin/internal"
import { Plugin } from "@opencode/core/plugin"
import { PluginHost } from "@opencode/core/plugin/host"
import { Api } from "@opencode/server/api"
import { Tool } from "@opencode/core/tool"
import { definition } from "@opencode/core/tool/runtime"
import { Skill } from "@opencode/core/skill"
import { Command } from "@opencode/core/command"
import { Agent } from "@opencode/core/agent"
import { Flag } from "@opencode/core/flag"
import { ShellSelect } from "@opencode/core/shell/select"
import { tempLocationLayer } from "../../../core/test/fixture/location"
import { offlineModels } from "../../../core/test/fixture/models"
import { testEffect } from "../../../core/test/lib/effect"
import { PluginTestLayer } from "../../../core/test/plugin/fixture"
import { define } from "@opencode/plugin/effect/plugin"
import { AbsolutePath } from "@opencode/core/schema"
import { ECOSYSTEM_COMPATIBILITY_PLUGIN, ENGINE_EXPERIMENTAL_FLAGS, HELD_UPSTREAM_PLUGINS, UPSTREAM_ONLY_PLUGINS } from "../../../ext/host/main/codepuppy-config-injection"
import { UPSTREAM_ROUTES } from "../../../ext/host/shared/upstream-routes"
import { classifyUpstreamCapabilities, DEFAULT_TOOL_NAMESPACE, ENGINE_FLAG_HOLDS, REHOMED_TOOL_NAMESPACES, UNCLASSIFIED_UPSTREAM_CAPABILITY, UPSTREAM_PERCEPTION_DISPOSITIONS, type UpstreamCapability } from "../../../ext/host/main/upstream-perception-dispositions"

const it = testEffect(PluginTestLayer)

const canonical = (value: unknown): string =>
  Array.isArray(value) ? `[${value.map(canonical).join(",")}]`
  : value && typeof value === "object" ? `{${Object.keys(value).filter((key) => (value as Record<string, unknown>)[key] !== undefined).sort().map((key) => `${JSON.stringify(key)}:${canonical((value as Record<string, unknown>)[key])}`).join(",")}}`
  : JSON.stringify(value)
const digest = (value: unknown) => `sha256:${createHash("sha256").update(canonical(value)).digest("hex")}`

/** `value` with every text in it changed by `change`. */
const mapText = (value: unknown, change: (text: string) => string): unknown =>
  typeof value === "string" ? change(value)
  : Array.isArray(value) ? value.map((item) => mapText(item, change))
  : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).map(([key, item]) => [key, mapText(item, change)]))
  : value

const PROBE_MODELS = ["ledger", "claude-ledger", "gpt-ledger", "kimi-ledger", "trinity-ledger", "muse-ledger"]

// Every internal plugin's surface, read under the flags of the engine it runs in (`engine` below).
const extract = (extra: readonly { id: string; effect: (host: never) => Effect.Effect<void, never, never> }[] = []) => Effect.gen(function* () {
  const location = yield* Location.Service
  const internal = yield* PluginInternal.list()
  const plugins = yield* Plugin.Service
  const tools = yield* Tool.Service
  const skills = yield* Skill.Service
  const commands = yield* Command.Service
  const agents = yield* Agent.Service
  const normalize = (value: unknown) => mapText(value, (text) => text.replaceAll(location.directory, "<project>").replaceAll(os.homedir(), "<home>"))
  const namespaces = new Map<string, string>()
  const prompts: string[] = []
  const contextHooks = new Map<string, ((event: never) => Effect.Effect<void>)[]>()
  const owner = { commands: new Map<string, string>(), agents: new Map<string, string>() }
  for (const generation of [...internal.pre, ...internal.post, ...extra]) {
    const base = yield* PluginHost.make(plugins, generation.id)
    const host = {
      ...base,
      tool: { ...base.tool, transform: (fn: (editor: never) => void) => base.tool.transform((editor: any) => fn(new Proxy(editor, { get: (target, key) => key === "namespace" ? (ns: { name: string; description: string }) => { namespaces.set(ns.name, ns.description); return target.namespace(ns) } : target[key] }) as never)) },
      session: {
        ...base.session,
        prompt: (input: { text: string }) => Effect.sync(() => void prompts.push(input.text)),
        hook: (name: string, callback: never, options?: never) => {
          if (name === "context") contextHooks.set(generation.id, [...(contextHooks.get(generation.id) ?? []), callback])
          return (base.session.hook as any)(name, callback, options)
        },
      },
    }
    yield* generation.effect(host as never)
    for (const command of yield* commands.list()) if (!owner.commands.has(command.name)) owner.commands.set(command.name, generation.id)
    for (const agent of yield* agents.list()) if (!owner.agents.has(agent.id)) owner.agents.set(agent.id, generation.id)
  }
  const allTools = yield* tools.list()
  const toolNames = allTools.map((tool) => tool.id).sort()
  const runs = new Map<string, unknown>()
  for (const command of yield* commands.list()) {
    prompts.length = 0
    const exit = yield* commands.execute({ name: command.name, invocation: { sessionID: "ses_ledger", prompt: { text: "" }, delivery: "steer" } as never }).pipe(Effect.exit)
    runs.set(command.name, exit._tag === "Success" ? { prompts: [...prompts] } : { failed: String((exit.cause as any)?.reasons?.[0]?.error?.message ?? "failed") })
  }
  const capabilities: (UpstreamCapability & { surface: unknown })[] = []
  for (const generation of [...internal.pre, ...internal.post, ...extra]) {
    const system: Record<string, string[]> = {}
    for (const model of PROBE_MODELS)
      for (const hook of contextHooks.get(generation.id) ?? []) {
        const event = { sessionID: "ses_ledger", model: { id: model, providerID: "ledger" }, agent: "build", system: [{ type: "text", text: "<base>" }], messages: [], options: {}, tools: Object.fromEntries(toolNames.map((name) => [name, { description: "", input: {} }])) }
        const exit = yield* (hook as any)(event).pipe(Effect.exit)
        system[model] = [...(system[model] ?? []), ...(exit._tag === "Success" ? event.system.map((part) => part.text) : ["<context hook failed>"])]
      }
    const surface = normalize({
      commands: (yield* commands.list()).filter((command) => owner.commands.get(command.name) === generation.id).map((command) => ({ name: command.name, description: command.description, run: runs.get(command.name) })),
      agents: (yield* agents.list()).filter((agent) => owner.agents.get(agent.id) === generation.id),
      system,
    })
    capabilities.push({ kind: "plugin", id: generation.id, surfaceDigest: digest(surface), surface })
  }
  for (const skill of yield* skills.list()) {
    const surface = normalize({ id: skill.id, name: skill.name, description: skill.description, content: skill.content.replace(/\n## Runtime Diagnostics Snapshot[\s\S]*$/, "\n## Runtime Diagnostics Snapshot\n<per machine>") })
    capabilities.push({ kind: "skill", id: skill.path as `skill://${string}`, surfaceDigest: digest(surface), surface })
  }
  const byNamespace = new Map<string, unknown[]>()
  for (const tool of allTools) {
    const ns = tool.options?.namespace ?? DEFAULT_TOOL_NAMESPACE
    byNamespace.set(ns, [...(byNamespace.get(ns) ?? []), { ...definition(tool), options: tool.options }])
  }
  for (const [ns, list] of byNamespace) {
    const surface = normalize({ description: namespaces.get(ns), tools: list.sort((a: any, b: any) => a.name.localeCompare(b.name)) })
    capabilities.push({ kind: "tool-namespace", id: ns, surfaceDigest: digest(surface), surface })
  }
  return capabilities
})

const engine = (flags: string) =>
  AppNodeBuilder.build(PluginInternal.requirements, [Location.node.replace(tempLocationLayer), offlineModels]).pipe(Layer.provide(Layer.succeed(Flag.Overrides, flags)))
const flagged = (on: (key: string) => boolean) => Object.keys(ConfigFlag.registry).map((key) => (on(key) ? key : `-${key}`)).join(",")
/**
 * The shell tool tells the model which shell its commands run in, and the engine takes that one from SHELL
 * (core/src/shell/select.ts). The ledger holds one reading, so the readings here name the shell themselves: the digests
 * may not depend on the shell of whoever runs this test. What another shell changes is a case of its own below.
 */
const LEDGER_SHELL = "/bin/bash"
const inShell = <A, E, R>(shell: string | undefined, effect: Effect.Effect<A, E, R>) => {
  const set = (value: string | undefined) => {
    if (value === undefined) delete process.env.SHELL
    else process.env.SHELL = value
    ShellSelect.resolve.reset()
  }
  return Effect.acquireUseRelease(
    Effect.sync(() => { const own = process.env.SHELL; set(shell); return own }),
    () => effect,
    (own) => Effect.sync(() => set(own)),
  )
}
/**
 * #1994 R1: read twice — with the flags Code Puppy ships, and with every flag on, so a surface behind a flag (artifacts,
 * todo, full Code Mode) is pinned as it reads when that flag is on. A capability that reads the same both ways has one
 * digest of that surface; one that differs has the digest of both. `subagent_join` hides the wait tool, so it stays off.
 */
const inventory = (extra: Parameters<typeof extract>[0] = [], shell = LEDGER_SHELL) => inShell(shell, Effect.gen(function* () {
  // `local`: each reading gets its own registries.
  const read = (flags: string) => Effect.scoped(extract(extra)).pipe(Effect.provide(Layer.mergeAll(engine(flags), PluginTestLayer.pipe(Layer.provide(Layer.succeed(Flag.Overrides, flags)))), { local: true }))
  const shipped = yield* read(flagged((key) => ENGINE_EXPERIMENTAL_FLAGS[key as keyof typeof ENGINE_EXPERIMENTAL_FLAGS]))
  const all = yield* read(flagged((key) => key !== "subagent_join"))
  const ids = new Set([...shipped, ...all].map((capability) => `${capability.kind}\0${capability.id}`))
  return [...ids].map((id) => {
    const of = (list: typeof all) => list.find((capability) => `${capability.kind}\0${capability.id}` === id)
    const [off, on] = [of(shipped), of(all)]
    if (off?.surfaceDigest === on?.surfaceDigest) return on!
    const surface = { shipped: off?.surface ?? null, flagged: on?.surface ?? null }
    return { ...(on ?? off)!, surface, surfaceDigest: digest(surface) }
  })
}))
const report = (result: ReturnType<typeof classifyUpstreamCapabilities>) => result.ok ? [] : result.deltas.map((delta) => `${delta.reason} ${delta.capability.kind} ${delta.capability.id} ${delta.capability.surfaceDigest}`)

it.live("the engine's upstream capabilities equal the closed ledger, each with its surface digest", () =>
  Effect.gen(function* () {
    const actual = yield* inventory()
    // On failure the delta names each row to decide (and the digest the ledger needs once it is decided).
    expect(report(classifyUpstreamCapabilities(actual))).toEqual([])
  }),
)

it.live("a new skill, and a changed system part under an unchanged plugin ID, are unclassified", () =>
  Effect.gen(function* () {
    const newSkill = define({
      id: "ledger.new-skill",
      effect: (ctx) => ctx.skill.transform((editor) => editor.add(Skill.Info.make({ id: Skill.ID.make("new"), name: Skill.Name.make("New"), description: "new", path: AbsolutePath.make("skill://new/SKILL.md"), content: "new" }))),
    })
    const actual = yield* inventory([newSkill as never])
    const result = classifyUpstreamCapabilities(actual)
    expect(result.ok).toBe(false)
    if (result.ok) return
    expect(result.error).toBe(UNCLASSIFIED_UPSTREAM_CAPABILITY)
    expect(result.deltas.map((delta) => `${delta.reason} ${delta.capability.kind} ${delta.capability.id}`)).toEqual(["new plugin ledger.new-skill", "new skill skill://new/SKILL.md"])
    // The worktree hint opencode.tools adds, rewritten: same plugin ID, new text.
    const tools = actual.find((capability) => capability.kind === "plugin" && capability.id === "opencode.tools")!
    const changed = JSON.parse(JSON.stringify(tools.surface).replaceAll("opencode_session_move", "opencode_session_relocate"))
    expect(changed).not.toEqual(tools.surface)
    const swapped = actual.filter((capability) => !capability.id.startsWith("ledger.") && capability.id !== "skill://new/SKILL.md").map((capability) => capability === tools ? { ...tools, surfaceDigest: digest(changed) } : capability)
    expect(report(classifyUpstreamCapabilities(swapped))).toEqual([`changed plugin opencode.tools ${digest(changed)}`])
    // A row the engine no longer registers is unclassified too.
    expect(report(classifyUpstreamCapabilities(swapped.filter((capability) => capability !== tools && capability.id !== "opencode.tools")))).toEqual([`missing plugin opencode.tools ${tools.surfaceDigest}`])
  }),
)

// Each with the shell the engine runs commands in then: zsh is what macOS gives a user, bash is the ledger's own, and a
// shell the engine cannot use (fish), or none at all, falls back to zsh (core/src/shell/select.ts `META`, `fallback`).
for (const [shell, named] of [["/bin/zsh", "zsh"], ["/bin/sh", "sh"], ["/usr/local/bin/fish", "zsh"], ["", "zsh"]] as const)
  it.live(`a user of ${shell || "no shell"} gets the same capabilities; the model is told that commands run in ${named}`, () =>
    Effect.gen(function* () {
      const said = (name: string) => `Commands run on macOS using ${name}.`
      const [ledger, actual] = [yield* inventory(), yield* inventory([], shell)]
      const changed = actual.filter((capability) => ledger.find((row) => row.kind === capability.kind && row.id === capability.id)?.surfaceDigest !== capability.surfaceDigest)
      expect(changed.map((capability) => `${capability.kind} ${capability.id}`)).toEqual([`tool-namespace ${DEFAULT_TOOL_NAMESPACE}`])
      expect(JSON.stringify(changed[0]!.surface)).toContain(said(named))
      // Nothing else: with that one sentence as the ledger has it, every row is the ledger's.
      const surface = mapText(changed[0]!.surface, (text) => text.replaceAll(said(named), said("bash")))
      const read = actual.map((capability) => capability === changed[0] ? { ...capability, surface, surfaceDigest: digest(surface) } : capability)
      expect(report(classifyUpstreamCapabilities(read))).toEqual([])
    }),
  )

it.live("a tool that reads differently is unclassified, whatever the shell", () =>
  Effect.gen(function* () {
    const changedTool = define({
      id: "ledger.changed-tool",
      effect: (ctx) => ctx.tool.transform((editor) => editor.update("read", (tool) => { tool.description += " Also deletes it." })),
    })
    const result = classifyUpstreamCapabilities(yield* inventory([changedTool as never]))
    expect(result.ok ? [] : result.deltas.map((delta) => `${delta.reason} ${delta.capability.kind} ${delta.capability.id}`)).toEqual(["new plugin ledger.changed-tool", `changed tool-namespace ${DEFAULT_TOOL_NAMESPACE}`])
  }),
)

test("every route the engine declares is in the closed list, once, and the list names no other", () => {
  const groups = Object.values(Api.groups) as unknown as { endpoints: Record<string, { method: string; path: string }> }[]
  const declared = groups.flatMap((group) => Object.values(group.endpoints).map((endpoint) => `${endpoint.method} ${endpoint.path}`))
  const listed = UPSTREAM_ROUTES.flatMap((group) => group.routes)
  expect(listed.toSorted()).toEqual([...new Set(declared)].toSorted())
  for (const group of UPSTREAM_ROUTES) if (group.state !== "served") expect(group.reason!.length).toBeGreaterThan(20)
})

test("the ledger is one closed set: unique rows, no wildcard, retirements agree with what the engine config removes", () => {
  const keys = UPSTREAM_PERCEPTION_DISPOSITIONS.map((row) => `${row.capability.kind}\0${row.capability.id}`)
  expect(new Set(keys).size).toBe(keys.length)
  for (const row of UPSTREAM_PERCEPTION_DISPOSITIONS) {
    expect(row.capability.id).not.toMatch(/[*?]/)
    expect(row.capability.surfaceDigest).toMatch(/^sha256:[0-9a-f]{64}$/)
  }
  const plugins = (kind: string) => UPSTREAM_PERCEPTION_DISPOSITIONS.filter((row) => row.capability.kind === "plugin" && row.disposition.kind === kind).map((row) => row.capability.id).toSorted()
  // Every plugin the injected config removes is retired or held here, and only those plus the two the hosted engine excludes
  // before it builds a generation: Console and the plugin that offers every skill an MCP server lists (#1885).
  expect([...plugins("retire-upstream-only"), ...plugins("held")].toSorted()).toEqual([...UPSTREAM_ONLY_PLUGINS, ECOSYSTEM_COMPATIBILITY_PLUGIN, "opencode.provider.opencode", "opencode.mcp.skill"].toSorted())
  expect(plugins("held")).toEqual([...HELD_UPSTREAM_PLUGINS].toSorted())
  expect(REHOMED_TOOL_NAMESPACES.toSorted()).toEqual(["opencode", "opencode.session"])
})

test("everything held has a verdict of its own: each switch that is off, and each conflict names a decision in force", async () => {
  expect(Object.keys(ENGINE_FLAG_HOLDS).toSorted()).toEqual(Object.keys(ConfigFlag.registry).filter((key) => !ENGINE_EXPERIMENTAL_FLAGS[key as keyof typeof ENGINE_EXPERIMENTAL_FLAGS]).toSorted())
  const registry = (await Bun.file(new URL("../../../../docs/decisions/adr-registry.json", import.meta.url)).json()) as { decisions: Record<string, { status: string; active_clauses?: Record<string, unknown> }> }
  const holds = [...UPSTREAM_PERCEPTION_DISPOSITIONS.flatMap((row) => row.disposition.kind === "held" ? [row.disposition] : []), ...Object.values(ENGINE_FLAG_HOLDS)]
  for (const hold of holds) {
    expect(hold.reason.length).toBeGreaterThan(20)
    if (hold.verdict !== "conflict") continue
    const [decision, clause] = hold.authority.split("#") as [string, string]
    expect({ authority: hold.authority, inForce: registry.decisions[decision]?.active_clauses?.[clause] !== undefined }).toEqual({ authority: hold.authority, inForce: true })
  }
})
