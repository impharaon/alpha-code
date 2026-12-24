// DESIGN-desktop-sole-authority-and-ux §4.1.4 (#1994), AC-01: the upstream capabilities the real engine registers equal
// the closed ledger row for row. Integration: every internal plugin of the real engine (before the hosted Console
// exclusion) is activated in core's plugin test host; what each one adds is read back from the real registries.
import { expect, test } from "bun:test"
import { createHash } from "node:crypto"
import os from "node:os"
import { Effect } from "effect"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { Location } from "@opencode/core/location"
import { PluginInternal } from "@opencode/core/plugin/internal"
import { Plugin } from "@opencode/core/plugin"
import { PluginHost } from "@opencode/core/plugin/host"
import { Tool } from "@opencode/core/tool"
import { definition } from "@opencode/core/tool/runtime"
import { Skill } from "@opencode/core/skill"
import { Command } from "@opencode/core/command"
import { Agent } from "@opencode/core/agent"
import { Flag } from "@opencode/core/flag"
import { tempLocationLayer } from "../../../core/test/fixture/location"
import { offlineModels } from "../../../core/test/fixture/models"
import { testEffect } from "../../../core/test/lib/effect"
import { PluginTestLayer } from "../../../core/test/plugin/fixture"
import { define } from "@opencode/plugin/effect/plugin"
import { AbsolutePath } from "@opencode/core/schema"
import { ECOSYSTEM_COMPATIBILITY_PLUGIN, UPSTREAM_ONLY_PLUGINS } from "../../../ext/host/main/codepuppy-config-injection"
import { classifyUpstreamCapabilities, DEFAULT_TOOL_NAMESPACE, REHOMED_TOOL_NAMESPACES, UNCLASSIFIED_UPSTREAM_CAPABILITY, UPSTREAM_PERCEPTION_DISPOSITIONS, type UpstreamCapability } from "../../../ext/host/main/upstream-perception-dispositions"

const it = testEffect(PluginTestLayer)

const canonical = (value: unknown): string =>
  Array.isArray(value) ? `[${value.map(canonical).join(",")}]`
  : value && typeof value === "object" ? `{${Object.keys(value).filter((key) => (value as Record<string, unknown>)[key] !== undefined).sort().map((key) => `${JSON.stringify(key)}:${canonical((value as Record<string, unknown>)[key])}`).join(",")}}`
  : JSON.stringify(value)
const digest = (value: unknown) => `sha256:${createHash("sha256").update(canonical(value)).digest("hex")}`

const PROBE_MODELS = ["ledger", "claude-ledger", "gpt-ledger", "kimi-ledger", "trinity-ledger", "muse-ledger"]

// #1994 R1: every feature flag on (`OPENCODE_FLAGS=all`), so a plugin's conditional surface — schedules, artifacts, todo —
// is hashed as it reads when that flag is on, not as the empty surface a release build shows. Red before R1: those rows
// held the empty-surface digest, and a change to their prompts or tool schemas went unclassified.
const extract = (extra: readonly { id: string; effect: (host: never) => Effect.Effect<void, never, never> }[] = []) => Effect.gen(function* () {
  const location = yield* Location.Service
  const internal = yield* PluginInternal.list()
  const plugins = yield* Plugin.Service
  const tools = yield* Tool.Service
  const skills = yield* Skill.Service
  const commands = yield* Command.Service
  const agents = yield* Agent.Service
  const normalize = (value: unknown): unknown =>
    typeof value === "string" ? value.replaceAll(location.directory, "<project>").replaceAll(os.homedir(), "<home>")
    : Array.isArray(value) ? value.map(normalize)
    : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).map(([key, item]) => [key, normalize(item)]))
    : value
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
}).pipe(Effect.provideService(Flag.Overrides, "all"))

const engine = AppNodeBuilder.build(PluginInternal.requirements, [Location.node.replace(tempLocationLayer), offlineModels])
const report = (result: ReturnType<typeof classifyUpstreamCapabilities>) => result.ok ? [] : result.deltas.map((delta) => `${delta.reason} ${delta.capability.kind} ${delta.capability.id} ${delta.capability.surfaceDigest}`)

it.live("the engine's upstream capabilities equal the closed ledger, each with its surface digest", () =>
  Effect.gen(function* () {
    const actual = yield* extract()
    // On failure the delta names each row to decide (and the digest the ledger needs once it is decided).
    expect(report(classifyUpstreamCapabilities(actual))).toEqual([])
  }).pipe(Effect.provide(engine)),
)

it.live("a new skill, and a changed system part under an unchanged plugin ID, are unclassified", () =>
  Effect.gen(function* () {
    const newSkill = define({
      id: "ledger.new-skill",
      effect: (ctx) => ctx.skill.transform((editor) => editor.add(Skill.Info.make({ id: Skill.ID.make("new"), name: Skill.Name.make("New"), description: "new", path: AbsolutePath.make("skill://new/SKILL.md"), content: "new" }))),
    })
    const actual = yield* extract([newSkill as never])
    const result = classifyUpstreamCapabilities(actual)
    expect(result.ok).toBe(false)
    if (result.ok) return
    expect(result.error).toBe(UNCLASSIFIED_UPSTREAM_CAPABILITY)
    expect(result.deltas.map((delta) => `${delta.reason} ${delta.capability.kind} ${delta.capability.id}`)).toEqual(["new plugin ledger.new-skill", "new skill skill://new/SKILL.md"])
    // The worktree hint opencode.tools adds, rewritten: same plugin ID, new text.
    const tools = actual.find((capability) => capability.kind === "plugin" && capability.id === "opencode.tools")!
    const changed = JSON.parse(JSON.stringify(tools.surface).replaceAll("tools.opencode.session_move", "tools.opencode.session_relocate"))
    expect(changed).not.toEqual(tools.surface)
    const swapped = actual.filter((capability) => !capability.id.startsWith("ledger.") && capability.id !== "skill://new/SKILL.md").map((capability) => capability === tools ? { ...tools, surfaceDigest: digest(changed) } : capability)
    expect(report(classifyUpstreamCapabilities(swapped))).toEqual([`changed plugin opencode.tools ${digest(changed)}`])
    // A row the engine no longer registers is unclassified too.
    expect(report(classifyUpstreamCapabilities(swapped.filter((capability) => capability !== tools && capability.id !== "opencode.tools")))).toEqual([`missing plugin opencode.tools ${tools.surfaceDigest}`])
  }).pipe(Effect.provide(engine)),
)

test("the ledger is one closed set: unique rows, no wildcard, retirements agree with what the engine config removes", () => {
  const keys = UPSTREAM_PERCEPTION_DISPOSITIONS.map((row) => `${row.capability.kind}\0${row.capability.id}`)
  expect(new Set(keys).size).toBe(keys.length)
  for (const row of UPSTREAM_PERCEPTION_DISPOSITIONS) {
    expect(row.capability.id).not.toMatch(/[*?]/)
    expect(row.capability.surfaceDigest).toMatch(/^sha256:[0-9a-f]{64}$/)
  }
  const retired = UPSTREAM_PERCEPTION_DISPOSITIONS.filter((row) => row.capability.kind === "plugin" && row.disposition.kind === "retire-upstream-only").map((row) => row.capability.id).toSorted()
  // Every plugin the injected config removes is retired here, and only those plus Console (excluded before generations).
  expect(retired).toEqual([...UPSTREAM_ONLY_PLUGINS, ECOSYSTEM_COMPATIBILITY_PLUGIN, "opencode.provider.opencode"].toSorted())
  expect(REHOMED_TOOL_NAMESPACES).toEqual(["opencode"])
})
