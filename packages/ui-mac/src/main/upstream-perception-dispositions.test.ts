// DESIGN-desktop-sole-authority-and-ux §4.1.4 (#1994), AC-01: the upstream capabilities the real engine registers equal
// the closed ledger row for row. Integration: every internal plugin of the real engine (before the hosted Console
// exclusion) is activated in core's plugin test host; what each one adds is read back from the real registries.
import { expect, test } from "bun:test"
import { createHash } from "node:crypto"
import os from "node:os"
import { Effect, Layer, Schema } from "effect"
import { ConfigFlag } from "@opencode/schema/config/flag"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { Location } from "@opencode/core/location"
import { PluginInternal } from "@opencode/core/plugin/internal"
import { Plugin } from "@opencode/core/plugin"
import { PluginHost } from "@opencode/core/plugin/host"
import { Api } from "@opencode/server/api"
import { Tool } from "@opencode/core/tool"
import { definition } from "@opencode/core/tool/runtime"
import { ShellSelect } from "@opencode/core/shell/select"
import { Skill } from "@opencode/core/skill"
import { Command } from "@opencode/core/command"
import { Agent } from "@opencode/core/agent"
import { Flag } from "@opencode/core/flag"
import { tempLocationLayer } from "../../../core/test/fixture/location"
import { offlineModels } from "../../../core/test/fixture/models"
import { testEffect } from "../../../core/test/lib/effect"
import { PluginTestLayer } from "../../../core/test/plugin/fixture"
import { define } from "@opencode/plugin/effect/plugin"
import type { ToolEditor } from "@opencode/plugin/effect/tool"
import { AbsolutePath } from "@opencode/core/schema"
import { ECOSYSTEM_COMPATIBILITY_PLUGIN, ENGINE_EXPERIMENTAL_FLAGS, HELD_UPSTREAM_PLUGINS, UPSTREAM_ONLY_PLUGINS } from "../../../ext/host/main/codepuppy-config-injection"
import { UPSTREAM_ROUTES } from "../../../ext/host/shared/upstream-routes"
import { classifyUpstreamCapabilities, DEFAULT_TOOL_NAMESPACE, ENGINE_FLAG_HOLDS, REHOMED_TOOL_NAMESPACES, UNCLASSIFIED_UPSTREAM_CAPABILITY, UPSTREAM_PERCEPTION_DISPOSITIONS, type UpstreamCapability } from "../../../ext/host/main/upstream-perception-dispositions"

const it = testEffect(PluginTestLayer)

const canonical = (value: unknown, path = "$"): string => {
  if (value === null || typeof value === "boolean" || typeof value === "string") return JSON.stringify(value)
  if (typeof value === "number") {
    if (!Number.isFinite(value)) throw new Error(`canonical cannot serialize non-finite number at ${path}: ${value}`)
    return JSON.stringify(value)
  }
  if (Array.isArray(value)) return `[${value.map((item, i) => canonical(item, `${path}[${i}]`)).join(",")}]`
  if (typeof value === "object") {
    const symbols = Object.getOwnPropertySymbols(value)
    if (symbols.length > 0) throw new Error(`canonical cannot serialize symbol keys at ${path}: ${symbols.map(String).join(", ")}`)
    const entries = Object.keys(value)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${canonical((value as Record<string, unknown>)[key], `${path}.${key}`)}`)
    return `{${entries.join(",")}}`
  }
  throw new Error(`canonical cannot serialize ${typeof value} at ${path}`)
}
const digest = (value: unknown) => `sha256:${createHash("sha256").update(canonical(value)).digest("hex")}`

// Production builds Code Mode tool definitions with `definition(tool, true)` (`packages/core/src/codemode/tool.ts:1347`,
// `packages/core/src/tool.ts:1103`). Materialize `options.codemode.{input,output}` JSON schemas for every tool across all
// namespaces while keeping every other option untouched; raw Schema functions are never left to serialize as `undefined`.
const toolOptions = (tool: Tool.Info & { readonly id: string }) => {
  const options = tool.options
  if (options === undefined) return undefined
  const cm = options.codemode
  if (typeof cm !== "object" || cm === null) return options
  const overridden = definition(tool, true)
  const codemode: Record<string, unknown> = { ...cm }
  if (cm.input !== undefined) codemode.input = overridden.inputSchema
  if (cm.output !== undefined) codemode.output = overridden.outputSchema
  return { ...options, codemode }
}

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
  const normalize = (value: unknown): unknown => {
    if (typeof value === "string") return value.replaceAll(location.directory, "<project>").replaceAll(os.homedir(), "<home>")
    if (Array.isArray(value)) return value.map(normalize)
    if (value && typeof value === "object") {
      const symbols = Object.getOwnPropertySymbols(value)
      if (symbols.length > 0) throw new Error(`normalize cannot preserve symbol keys: ${symbols.map(String).join(", ")}`)
      return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, normalize(item)]))
    }
    return value
  }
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
    const opts = toolOptions(tool)
    byNamespace.set(ns, [...(byNamespace.get(ns) ?? []), { ...definition(tool), ...(opts === undefined ? {} : { options: opts }) }])
  }
  for (const [ns, list] of byNamespace) {
    const desc = namespaces.get(ns)
    const surface = normalize({ ...(desc === undefined ? {} : { description: desc }), tools: list.sort((a: any, b: any) => a.name.localeCompare(b.name)) })
    capabilities.push({ kind: "tool-namespace", id: ns, surfaceDigest: digest(surface), surface })
  }
  return capabilities
})

const PINNED_SHELL = "/bin/bash"
const fixedShell = (program: string) =>
  ShellSelect.node.replace(
    Layer.sync(ShellSelect.Service, () => {
      let configured: string | undefined
      return ShellSelect.Service.of({
        transform: (update) =>
          Effect.sync(() => {
            update({ configure: (next) => { configured = next } })
            return { dispose: Effect.void }
          }),
        reload: () => Effect.void,
        resolve: () => Effect.succeed(configured ?? program),
      })
    }),
  )

const engine = (flags: string, shell = PINNED_SHELL) =>
  AppNodeBuilder.build(PluginInternal.requirements, [Location.node.replace(tempLocationLayer), fixedShell(shell), offlineModels]).pipe(Layer.provide(Layer.succeed(Flag.Overrides, flags)))
const flagged = (on: (key: string) => boolean) => Object.keys(ConfigFlag.registry).map((key) => (on(key) ? key : `-${key}`)).join(",")
/**
 * #1994 R1: read twice — with the flags Code Puppy ships, and with every flag on, so a surface behind a flag (artifacts,
 * todo, full Code Mode) is pinned as it reads when that flag is on. A capability that reads the same both ways has one
 * digest of that surface; one that differs has the digest of both. `subagent_join` hides the wait tool, so it stays off.
 * `ShellSelect` is pinned (`PINNED_SHELL`) so the ledger digest does not depend on the caller's `SHELL` environment.
 */
const inventory = (extra: Parameters<typeof extract>[0] = [], shell = PINNED_SHELL) => Effect.gen(function* () {
  // `local`: each reading gets its own registries.
  const read = (flags: string) => Effect.scoped(extract(extra)).pipe(Effect.provide(Layer.mergeAll(engine(flags, shell), PluginTestLayer.pipe(Layer.provide(Layer.succeed(Flag.Overrides, flags)))), { local: true }))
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
})
const report = (result: ReturnType<typeof classifyUpstreamCapabilities>) => result.ok ? [] : result.deltas.map((delta) => `${delta.reason} ${delta.capability.kind} ${delta.capability.id} ${delta.capability.surfaceDigest}`)

const HOST_OS = process.platform === "darwin" ? "macOS" : process.platform === "win32" ? "Windows" : process.platform === "linux" ? "Linux" : process.platform
const replaceShellSentence = (text: string, from: string, to: string) => {
  const needle = `Commands run on ${HOST_OS} using ${from}.`
  expect(text).toContain(needle)
  return text.replace(needle, `Commands run on ${HOST_OS} using ${to}.`)
}

it.live("the engine's upstream capabilities equal the closed ledger, each with its surface digest", () =>
  Effect.gen(function* () {
    const actual = yield* inventory()
    // On failure the delta names each row to decide (and the digest the ledger needs once it is decided).
    expect(report(classifyUpstreamCapabilities(actual))).toEqual([])
  }),
)

const DEFAULT_LEDGER_DIGEST = UPSTREAM_PERCEPTION_DISPOSITIONS.find(
  (row) => row.capability.kind === "tool-namespace" && row.capability.id === DEFAULT_TOOL_NAMESPACE,
)!.capability.surfaceDigest

it.live("under Zsh, only <default>'s shell tool descriptions differ from the Bash ledger", () =>
  Effect.gen(function* () {
    const zsh = yield* inventory([], "/bin/zsh")
    const zshDefault = zsh.find((capability) => capability.kind === "tool-namespace" && capability.id === DEFAULT_TOOL_NAMESPACE)!
    expect(zshDefault.surfaceDigest).not.toBe(DEFAULT_LEDGER_DIGEST)
    // Every other plugin, skill and tool-namespace matches the Bash ledger verbatim.
    expect(report(classifyUpstreamCapabilities(zsh))).toEqual([`changed tool-namespace ${DEFAULT_TOOL_NAMESPACE} ${zshDefault.surfaceDigest}`])
    // Rewriting only `shell`'s active-shell sentence (`zsh` -> `bash`) restores the exact pinned `<default>` digest,
    // proving no other tool, field or byte differs between Bash and Zsh.
    const toBash = (list: any[]) =>
      list.map((tool) =>
        tool.name !== "shell"
          ? tool
          : {
              ...tool,
              description: replaceShellSentence(tool.description, "zsh", "bash"),
              options:
                typeof tool.options?.codemode === "object" && tool.options.codemode !== null
                  ? { ...tool.options, codemode: { ...tool.options.codemode, description: replaceShellSentence(tool.options.codemode.description, "zsh", "bash") } }
                  : tool.options,
            },
      )
    const surface = zshDefault.surface as { shipped: { description?: string; tools: any[] }; flagged: { description?: string; tools: any[] } }
    const asBash = {
      shipped: { ...surface.shipped, tools: toBash(surface.shipped.tools) },
      flagged: { ...surface.flagged, tools: toBash(surface.flagged.tools) },
    }
    expect(digest(asBash)).toBe(DEFAULT_LEDGER_DIGEST)
  }),
)

const TOOL_MUTATIONS: readonly [string, (editor: ToolEditor) => void][] = [
  ["name", (editor) => {
    const shell = editor.get("shell")
    expect(shell).toBeDefined()
    editor.remove("shell")
    editor.add({ ...shell!, name: "shell_renamed" })
  }],
  ["description", (editor) => {
    editor.update("shell", (tool) => {
      tool.description = replaceShellSentence(tool.description, "bash", "bash-changed")
    })
  }],
  ["schema", (editor) => {
    editor.update("shell", (tool) => {
      tool.input = Schema.Struct({ command: Schema.String, dryRun: Schema.optionalKey(Schema.Boolean) })
    })
  }],
  ["codemode-input", (editor) => {
    editor.update("shell", (tool) => {
      const cm = tool.options?.codemode
      if (typeof cm !== "object" || cm === null) return
      // Drop only the Code Mode `timeout` parameter (mirrors CodeModeTimeoutInput -> CodeModeInput).
      tool.options = {
        ...tool.options,
        codemode: {
          ...cm,
          input: Schema.Struct({
            command: Schema.String.annotate({ description: "Shell command string to execute" }),
            workdir: Schema.optionalKey(Schema.String).annotate({
              description:
                "Working directory to execute the command in. Defaults to the current working directory. When possible, avoid changing directories in the command and set the working directory here instead.",
            }),
          }),
        },
      }
    })
  }],
  ["codemode-output", (editor) => {
    editor.update("shell", (tool) => {
      const cm = tool.options?.codemode
      if (typeof cm !== "object" || cm === null) return
      tool.options = {
        ...tool.options,
        codemode: {
          ...cm,
          output: Schema.Struct({
            exitCode: Schema.NullOr(Schema.Number),
            truncated: Schema.Boolean,
            wallTimeSeconds: Schema.Number,
            output: Schema.String,
          }),
        },
      }
    })
  }],
  ["added", (editor) => {
    editor.add({
      name: "ledger_added_tool",
      description: "added tool",
      input: Schema.Struct({}),
      execute: () => Effect.succeed({ content: "" }),
    })
  }],
  ["missing", (editor) => {
    expect(editor.get("read")).toBeDefined()
    editor.remove("read")
  }],
]

for (const [kind, mutate] of TOOL_MUTATIONS) {
  it.live(`a real tool mutation in <default> (${kind}) is unclassified`, () =>
    Effect.gen(function* () {
      const id = `ledger.tool-mutation.${kind}`
      const beforeCounts: number[] = []
      const plugin = define({
        id,
        effect: (ctx) =>
          ctx.tool.transform((editor) => {
            beforeCounts.push(editor.list().filter((t) => (t.options?.namespace ?? DEFAULT_TOOL_NAMESPACE) === DEFAULT_TOOL_NAMESPACE).length)
            mutate(editor)
          }),
      })
      const actual = (yield* inventory([plugin as never])).filter((capability) => !(capability.kind === "plugin" && capability.id === id))
      const mutated = actual.find((capability) => capability.kind === "tool-namespace" && capability.id === DEFAULT_TOOL_NAMESPACE)!
      expect(mutated.surfaceDigest).not.toBe(DEFAULT_LEDGER_DIGEST)
      const deltas = report(classifyUpstreamCapabilities(actual))
      const expected = `changed tool-namespace ${DEFAULT_TOOL_NAMESPACE} ${mutated.surfaceDigest}`
      // Renaming `shell` also shifts `opencode.prompt.openai`'s prompt hook, which branches on the presence of `shell`.
      if (kind === "name") {
        const surface = mutated.surface as { shipped: { tools: { name: string }[] }; flagged: { tools: { name: string }[] } }
        expect(beforeCounts).toHaveLength(2)
        for (const [tools, expectedCount] of [[surface.shipped.tools, beforeCounts[0]!], [surface.flagged.tools, beforeCounts[1]!]] as const) {
          const names = tools.map((t) => t.name)
          expect(names).toContain("shell_renamed")
          expect(names).not.toContain("shell")
          expect(names).toHaveLength(expectedCount)
        }
        expect(deltas).toContain(expected)
        expect(deltas.every((line) => line.startsWith("changed "))).toBe(true)
      } else {
        expect(deltas).toEqual([expected])
      }
    }),
  )
}

it.live("Code Mode schema overrides on a non-<default> tool namespace are hashed and caught", () =>
  Effect.gen(function* () {
    const baselineDigest = UPSTREAM_PERCEPTION_DISPOSITIONS.find((row) => row.capability.kind === "tool-namespace" && row.capability.id === "opencode")!.capability.surfaceDigest
    const id = "ledger.tool-mutation.opencode-codemode"
    const plugin = define({
      id,
      effect: (ctx) =>
        ctx.tool.transform((editor) => {
          editor.update("opencode_models", (tool) => {
            const cm = typeof tool.options?.codemode === "object" && tool.options.codemode !== null ? tool.options.codemode : {}
            tool.options = {
              ...tool.options,
              codemode: { ...cm, input: Schema.Struct({ filter: Schema.optionalKey(Schema.String) }), output: Schema.Struct({ count: Schema.Number }) },
            }
          })
        }),
    })
    const actual = (yield* inventory([plugin as never])).filter((capability) => !(capability.kind === "plugin" && capability.id === id))
    const row = actual.find((capability) => capability.kind === "tool-namespace" && capability.id === "opencode")!
    expect(row.surfaceDigest).not.toBe(baselineDigest)
    expect(report(classifyUpstreamCapabilities(actual))).toEqual([`changed tool-namespace opencode ${row.surfaceDigest}`])
    const surface = row.surface as { shipped: { tools: any[] }; flagged: { tools: any[] } }
    const models = surface.shipped.tools.find((tool) => tool.name === "opencode_models")
    expect(models?.options?.codemode?.input?.properties).toHaveProperty("filter")
    expect(models?.options?.codemode?.output?.properties).toHaveProperty("count")
  }),
)

test("canonical fails on values it cannot serialize (function, symbol, undefined, bigint, non-finite)", () => {
  expect(() => canonical(undefined)).toThrow(/undefined/)
  expect(() => canonical([1, undefined])).toThrow(/undefined/)
  expect(() => canonical({ a: undefined })).toThrow(/undefined/)
  expect(() => canonical(() => {})).toThrow(/function/)
  expect(() => canonical({ schema: Schema.Struct({ x: Schema.String }) })).toThrow(/function/)
  expect(() => canonical(Symbol("s"))).toThrow(/symbol/)
  expect(() => canonical({ a: Symbol("s") })).toThrow(/symbol/)
  expect(() => canonical({ [Symbol("k")]: 1 })).toThrow(/symbol/)
  expect(() => canonical(1n)).toThrow(/bigint/)
  expect(() => canonical(Number.NaN)).toThrow(/non-finite/)
  expect(() => canonical(Number.POSITIVE_INFINITY)).toThrow(/non-finite/)
})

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
