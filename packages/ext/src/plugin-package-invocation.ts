import { watchRuntimeSnapshot } from "../host/shared/extension-runtime-snapshot-read"
import { Glob } from "../../util/src/glob"
import type { Schema } from "effect"
import type { Plugin } from "@opencode/plugin"
import type { AgentEditor } from "@opencode/plugin/promise/agent"
import type { SessionPrompt, SessionRequestMessage } from "@opencode/plugin/promise/session"
import type { Info, ToolContext } from "@opencode/plugin/promise/tool"
import type { PromptInput } from "@opencode/schema/prompt-input"
import type { PackageHookRuntime } from "./plugin-package-hooks"
// Package specifier, as document-render.ts: a runtime relative import pulls schema/src/tool.ts in as a second module, whose
// Tool.Error is not the engine's, and the unattended denial metadata is lost (#1812 root cause).
import { SessionMessage } from "@opencode/schema/session-message"
import type { PolicyRegistration } from "./policy/index"
import { renderPackageInstruction } from "@opencode/plugin/codepuppy-package-runtime"
import { pluginInstructionDefinition } from "@codepuppy/kernel"
import { pluginText, renderPluginText } from "@codepuppy/kernel"
import { pluginDataDirectory, publicPluginOption } from "../host/shared/installed-plugin-settings"
import { PROJECT_HIDDEN_DIR } from "../host/shared/project-hidden-dir"
import { SESSION_DEFAULT_AGENT_KEY } from "../host/shared/permission-tier"
import { allInstalledPluginInstructions, installedPluginPackage } from "./plugin-package-skills"
import { managedPackageEntryAllowedHere, managedSkillAllowedHere, managedMcpAllowedHere } from "./package-scope"
import { readPackageAllowSet } from "./gen-skill-paths"
import { handedOn, packageEffortVariant, resolvePackageModel, suggestedPackageModel, type SuggestionCounts } from "./model-facts"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, realpathSync } from "node:fs"
import { dirname, isAbsolute, join, relative, resolve } from "node:path"
import { PACKAGE_MEMORY_ID, PACKAGE_PARTIAL_ID, renderTemplate, renderWrapper } from "./context-injection"
import { engineToolInput } from "./engine-tool-input"

/** How a turn of a subagent ended. */
type Turn = { sessionID: string; error?: string; is_interrupted: boolean }
const NO_TEXT = "Subagent completed without a text response."
/** What the engine's `subagent` tool returns, and what a package agent that runs in the foreground returns in its place. */
const SUBAGENT_OUTPUT = {
  type: "object",
  properties: { sessionID: { type: "string" }, status: { enum: ["running", "completed"] }, output: { type: "string" } },
  required: ["sessionID", "status", "output"],
  additionalProperties: false,
} as const
/** Every text in a value the engine handed over. */
const texts = (value: unknown): string[] =>
  typeof value === "string" ? [value] : value && typeof value === "object" ? Object.values(value).flatMap(texts) : []

type Attached = Partial<Omit<SessionPrompt["prompt"], "text">>
/** What `prompt` brings along besides its text. Where that text names it says nothing of another text. */
const attachedTo = (prompt: PromptInput.Prompt): Attached => {
  const unplaced = <T extends { mention?: unknown }>(items: readonly T[]) => items.map(({ mention: _mention, ...item }) => item as T)
  return {
    ...(prompt.files ? { files: unplaced(prompt.files) } : {}),
    ...(prompt.agents ? { agents: unplaced(prompt.agents) } : {}),
    ...(prompt.skills ? { skills: unplaced(prompt.skills) } : {}),
  }
}
type Instruction = ReturnType<typeof allInstalledPluginInstructions>[number]
type Scope = {
  item: Instruction
  text: string
  pendingPrompt: boolean
  /** `main`: a package agent leading a top-level session (S-11), rebound for each user turn. */
  via: "command" | "tool" | "task" | "path" | "attachment" | "main"
  dispose: () => void
}
const record = (input: unknown): input is Record<string, unknown> =>
  !!input && typeof input === "object" && !Array.isArray(input)

/** One invocation path; the engine still owns skill loading, delegation, model execution and permissions. */
export async function registerPackageInvocations(
  context: Plugin.Context,
  input: {
    root: string
    projectRoot: () => string | undefined
    policy: PolicyRegistration
    hooks: PackageHookRuntime
    /** Whether a model an extension names counts in this chat. */
    counts: SuggestionCounts
    log: (line: string) => void
  },
) {
  let disposed = false
  const scopes = new Map<string, Map<string, Scope>>()
  const known = new Map<string, Instruction>()
  /** The session that delegated each child, and the note for a child whose package turn limit cut it short. */
  const parents = new Map<string, string>()
  const partial = new Map<string, string>()
  /** Subagents whose own background work can still wake them: they went idle, but are not done. */
  const working = new Set<string>()
  const followers = new Set<(turn: Turn) => void>()
  const events = new AbortController()
  const follow = (child: string) => {
    const turns: Turn[] = []
    let arrived = () => {}
    const follower = (turn: Turn) => {
      if (turn.sessionID !== child) return
      turns.push(turn)
      arrived()
    }
    followers.add(follower)
    return {
      next: (signal: AbortSignal) =>
        new Promise<Turn>((resolve, reject) => {
          const stop = () => reject(signal.reason)
          arrived = () => {
            const turn = turns.shift()
            if (!turn) return
            signal.removeEventListener("abort", stop)
            resolve(turn)
          }
          signal.addEventListener("abort", stop, { once: true })
          if (signal.aborted) stop()
          arrived()
        }),
      stop: () => void followers.delete(follower),
    }
  }
  void (async () => {
    for await (const event of context.event.subscribe({
      types: ["session.execution.succeeded", "session.execution.failed", "session.execution.interrupted"],
      signal: events.signal,
    }))
      for (const follower of followers)
        follower({
          sessionID: event.data.sessionID,
          is_interrupted: event.type === "session.execution.interrupted",
          ...(event.type === "session.execution.failed" ? { error: event.data.error.message } : {}),
        })
  })().catch((error) => {
    if (!events.signal.aborted) input.log("runtime-failed: package invocation events: " + String(error))
  })
  const inCurrentScope = (item: Instruction) =>
    item.installed.scope === "global" || item.installed.scope.projectPath === input.projectRoot()
  const preferProject = (left: Instruction, right: Instruction) =>
    (left.installed.scope === "global" ? 1 : 0) - (right.installed.scope === "global" ? 1 : 0)
  const instructions = () => {
    const items = allInstalledPluginInstructions(input.root)
    for (const item of items) if (inCurrentScope(item)) known.set(item.entry.kind + ":" + item.name, item)
    return items
  }
  const allowed = (item: Instruction) => {
    if (disposed) return false
    if (!inCurrentScope(item)) return false
    const current = installedPluginPackage(input.root, item.installed.key)
    if (current?.pluginRoot !== item.installed.pluginRoot) return false
    const membership = readPackageAllowSet(input.root)
    return item.entry.kind === "skill"
      ? managedSkillAllowedHere({ key: "skill--" + item.name, name: item.name }, membership, input.projectRoot())
      : managedPackageEntryAllowedHere(item.entry.kind, item.name, membership, input.projectRoot())
  }
  const activeInstructions = () => instructions().filter(allowed).toSorted(preferProject)
  const requireActive = (item: Instruction) => {
    if (!allowed(item))
      throw new Error("runtime-failed: package entry is disabled or unavailable: " + item.entry.sourceName)
  }
  const clear = (sessionID: string) => {
    for (const scope of scopes.get(sessionID)?.values() ?? []) scope.dispose()
    scopes.delete(sessionID)
    input.policy.clearPackageInvocation(sessionID)
  }
  const bindings = (item: Instruction) =>
    Object.fromEntries(
      item.installed.description.entries.flatMap((entry) => {
        const host = item.installed.hostNames[entry.id]
        return host ? [[entry.kind + "::" + entry.sourceName, entry.kind === "skill" ? "skill--" + host : host]] : []
      }),
    )
  const textBindings = (item: Instruction) => ({
    pluginRoot: item.installed.pluginRoot,
    skillDir:
      item.entry.kind === "skill"
        ? join(item.installed.pluginRoot, item.entry.directory)
        : dirname(join(item.installed.pluginRoot, item.entry.sourcePath)),
    projectDir: input.projectRoot() ?? context.location.directory,
    pluginData: item.installed.settings
      ? pluginDataDirectory(item.installed.settings.dataHome, item.installed.settings.packageId)
      : undefined,
    resolveOption: (key: string) => publicPluginOption(item.installed.description, item.installed.settings, key),
  })
  const invocationRules = (item: Instruction) => {
    const rules = (values: Instruction["entry"]["invocation"]["allowedTools"]) =>
      values.map((rule) =>
        rule.pattern === undefined
          ? rule
          : { ...rule, pattern: renderPluginText(pluginText(rule.pattern), textBindings(item)) },
      )
    return {
      ...item.entry.invocation,
      allowedTools: rules(item.entry.invocation.allowedTools),
      deniedTools: rules(item.entry.invocation.deniedTools),
      ...(item.entry.invocation.availableTools ? { availableTools: rules(item.entry.invocation.availableTools) } : {}),
    }
  }
  const bind = (sessionID: string, item: Instruction, text: string, via: Scope["via"]) => {
    const id = item.installed.key + ":" + item.entry.id
    const current = scopes.get(sessionID) ?? new Map<string, Scope>()
    current.get(id)?.dispose()
    const releasePolicy = input.policy.bindPackageInvocation(sessionID, invocationRules(item), bindings(item), () =>
      allowed(item),
    )
    const releaseHooks = input.hooks.activateInstruction(sessionID, item, () => allowed(item))
    const dispose = () => {
      releaseHooks()
      releasePolicy()
    }
    const scope: Scope = {
      item,
      text,
      pendingPrompt: via === "command" || via === "task",
      via,
      dispose,
    }
    current.set(id, scope)
    scopes.set(sessionID, current)
    return scope
  }
  const prepared = async (
    item: Instruction,
    rawArguments: string,
    sessionID: string,
    signal: AbortSignal,
    ancestors: ReadonlySet<string> = new Set(),
  ): Promise<string> => {
    signal.throwIfAborted()
    const key = item.installed.key + ":" + item.entry.id
    if (ancestors.has(key)) throw new Error("dependency_missing: cyclic preload skill " + item.entry.sourceName)
    const visited = new Set([...ancestors, key])
    requireActive(item)
    if (item.entry.kind === "skill") {
      const servers = (await context.mcp.list()).data
      for (const dependency of item.entry.mcpDependencies) {
        const host = bindings(item)["mcp::" + dependency] ?? dependency
        if (
          !servers.some((server) => server.name === host) ||
          !managedMcpAllowedHere(host, readPackageAllowSet(input.root), input.projectRoot())
        )
          throw new Error("dependency_missing: MCP " + dependency + " for " + item.entry.sourceName)
      }
    }
    const paths = textBindings(item)
    const body = pluginInstructionDefinition(item.entry.instruction).body
    const text = await renderPackageInstruction(context.location, {
      parts: body.map((part) => (typeof part === "string" ? part : { boundValue: renderPluginText([part], paths) })),
      syntax: item.entry.invocation.argumentSyntax,
      arguments: item.entry.invocation.arguments,
      rawArguments,
      cwd: context.location.directory,
      environment: await input.hooks.instructionEnvironment(sessionID, item, () => allowed(item), signal),
    })
    requireActive(item)
    const preload: string[] = []
    for (const source of item.entry.invocation.preloadSkills) {
      const skill = instructions().find(
        (candidate) =>
          candidate.entry.kind === "skill" &&
          candidate.installed.key === item.installed.key &&
          candidate.entry.sourceName === source,
      )
      if (skill) {
        if (!skill.entry.invocation.implicitInvocation)
          throw new Error("dependency_missing: preload skill is manual-only: " + source)
        preload.push(await prepared(skill, "", sessionID, signal, visited))
        continue
      }
      const managed = (await context.skill.list()).data.find((skill) => skill.id === source || skill.name === source)
      if (!managed || managed.autoinvoke === false) throw new Error("dependency_missing: preload skill " + source)
      preload.push(managed.content)
    }
    return [text, ...preload].join("\n\n")
  }
  const memory = async (scope: Scope, toolContext: ToolContext, read: Info | undefined) => {
    const mode = scope.item.entry.invocation.memory
    if (!mode) return
    const project = realpathSync(input.projectRoot() ?? context.location.directory)
    const settings = scope.item.installed.settings
    if (!settings) throw new Error("dependency_missing: package DATA for " + scope.item.entry.sourceName)
    const root =
      mode === "project"
        ? join(project, PROJECT_HIDDEN_DIR, "agent-memory", scope.item.installed.key, scope.item.name)
        : join(
            pluginDataDirectory(settings.dataHome, settings.packageId),
            "agent-memory",
            scope.item.name,
            mode,
            ...(mode === "local" ? [createHash("sha256").update(project).digest("hex")] : []),
          )
    mkdirSync(root, { recursive: true })
    const file = join(root, "MEMORY.md")
    const guide = (body: string) => renderWrapper(PACKAGE_MEMORY_ID, { label: file, body })
    if (!existsSync(file)) {
      scope.text += "\n\n" + guide("")
      return
    }
    if (!read) throw new Error("dependency_missing: read tool for agent memory")
    await context.permission.assert({
      sessionID: toolContext.sessionID,
      agent: toolContext.agent,
      action: "read",
      resources: [file],
      save: [],
      metadata: {},
    })
    const result = await read.execute({ path: file }, toolContext)
    scope.text += "\n\n" + guide(typeof result.content === "string" ? result.content : JSON.stringify(result.output))
  }
  const tools = new Map<string, Info>()
  const manualContext = async (
    sessionID: Parameters<Plugin.Context["session"]["get"]>[0]["sessionID"],
    signal: AbortSignal,
  ): Promise<ToolContext> => {
    const session = await context.session.get({ sessionID })
    const agent = session.agent ?? (await context.agent.list()).data[0]?.id
    if (!agent) throw new Error("dependency_missing: default agent")
    return {
      sessionID: sessionID as ToolContext["sessionID"],
      agent: agent as ToolContext["agent"],
      messageID: "msg_package_instruction" as ToolContext["messageID"],
      id: "call_package_instruction" as ToolContext["id"],
      signal,
      progress: async () => {},
      tool: {
        call: () => {
          throw new Error("dependency_missing: a command frame has no running tool call to nest under")
        },
      },
    }
  }
  /** The model in an agent the user imported on its own, a package with nothing else in it: their choice, unlike one of an extension. */
  const ownModel = async (item: Instruction) =>
    item.entry.kind === "agent" && item.installed.description.entries.length === 1 && item.installed.description.id.startsWith("local:")
      ? resolvePackageModel(context, item.entry.invocation.model, input.log)
      : undefined
  /** What the user sent with a command, for the first prompt of the subagent that does its work, by the session of that. */
  const handed = new Map<string, Attached>()
  const delegate = async (
    item: Instruction,
    rawArguments: string,
    prompt: string,
    toolContext: ToolContext,
    via: "command" | "tool",
    incoming: Record<string, unknown> = {},
    expansion = "",
    attached?: Attached,
  ) => {
    requireActive(item)
    const original = tools.get("subagent")
    if (!original) throw new Error("dependency_missing: subagent runtime")
    const parent = await context.session.get({ sessionID: toolContext.sessionID })
    const named = item.entry.invocation.agent
    const target =
      item.entry.kind === "agent"
        ? item.name
        : named
          ? (activeInstructions().find(
              (candidate) =>
                candidate.entry.kind === "agent" &&
                candidate.installed.key === item.installed.key &&
                candidate.entry.sourceName === named,
            )?.name ?? named)
          : "general"
    if (via === "command")
      await context.permission.assert({
        sessionID: parent.id,
        agent: toolContext.agent,
        action: "subagent",
        resources: [target],
        save: [],
        metadata: {},
      })
    const sourceModel =
      (typeof incoming.model === "string" ? incoming.model : undefined) ??
      (await ownModel(item)) ??
      (parent.model && handedOn(parent.model)) ??
      (await suggestedPackageModel(context, item.entry.invocation.model, input.counts, input.log))
    const text = [expansion, await prepared(item, rawArguments, toolContext.sessionID, toolContext.signal)].filter(Boolean).join("\n\n")
    const forwarded: Record<string, unknown> = {
      ...incoming,
      agent: target,
      description: typeof incoming.description === "string" ? incoming.description : item.entry.sourceName,
      prompt: prompt || rawArguments || item.entry.sourceName,
      ...(sourceModel ? { model: sourceModel } : {}),
    }
    const { arguments: _arguments, ...forwardedInput } = forwarded
    let childScope: Scope | undefined
    // A command has no call whose result could carry the answer: there the report of the subagent does.
    const isForeground = item.entry.invocation.background === false && via === "tool"
    let child = ""
    let before: string | undefined
    let turns: ReturnType<typeof follow> | undefined
    const execution = original.execute(forwardedInput, {
      ...toolContext,
      progress: async (update) => {
        if (typeof update.sessionID === "string" && !childScope) {
          childScope = bind(update.sessionID, item, text, "task")
          child = update.sessionID
          if (attached) handed.set(child, attached)
          working.delete(child)
          if (isForeground) {
            before = (await context.session.context({ sessionID: update.sessionID as ToolContext["sessionID"] })).at(-1)?.id
            turns = follow(child)
          }
          partial.delete(update.sessionID)
          parents.set(update.sessionID, parent.id)
          await memory(
            childScope,
            {
              ...toolContext,
              sessionID: update.sessionID as ToolContext["sessionID"],
              agent: target as ToolContext["agent"],
            },
            tools.get("read"),
          )
        }
        await toolContext.progress(update)
      },
    })
    try {
      const started = await execution
      if (!turns || !record(started.output) || started.output.status !== "running") return started
      const answer = await finished(child as ToolContext["sessionID"], before, turns, toolContext.signal)
      const note = partial.get(child)
      partial.delete(child)
      return {
        output: { sessionID: child, status: "completed", output: answer },
        content:
          (note ? note + "\n" : "") + `<subagent sessionID="${child}" state="completed">\n${answer}\n</subagent>`,
        metadata: { sessionID: child, status: "completed", ...(note ? { partial: true } : {}) },
      }
    } finally {
      handed.delete(child)
      turns?.stop()
    }
  }
  /**
   * OpenCode 2.6.7 starts every subagent in the background. A package agent that declares `background: false` answers in the call
   * itself: waits until the subagent and what it started are done, and returns what it said at the end of each turn.
   */
  const finished = async (
    child: ToolContext["sessionID"],
    before: string | undefined,
    turns: ReturnType<typeof follow>,
    signal: AbortSignal,
  ) => {
    for (;;) {
      const turn = await turns.next(signal).catch((error) => {
        // Nobody waits for it any more; its own stop is not waited for either, the call has little time left.
        void context.session
          .interrupt({ sessionID: child })
          .catch((cause) => input.log("runtime-failed: package subagent stop: " + String(cause)))
        throw error
      })
      // The engine hands the report of this turn to the parent before the subagent counts as idle; see `isAnswered`.
      await context.session.wait({ sessionID: child })
      if (turn.is_interrupted) throw new Error(`Subagent cancelled (sessionID: ${child})`)
      if (turn.error !== undefined) throw new Error(`Subagent failed (sessionID: ${child}): ${turn.error}`)
      if (!working.has(child)) break
    }
    const messages = await context.session.context({ sessionID: child })
    const said = messages
      .slice(messages.findIndex((message) => message.id === before) + 1)
      .flatMap((message) => (message.type === "assistant" ? [message.content] : []))
    // A step that calls no tool ends its turn; the last step may be cut short with a call that was refused.
    const ends = said.filter((content, index) => index === said.length - 1 || !content.some((part) => part.type === "tool"))
    const answer = ends.flatMap((content) => content.flatMap((part) => (part.type === "text" && part.text ? [part.text] : [])))
    return answer.join("\n\n") || NO_TEXT
  }
  /** Whether `message` is the engine's report of a subagent whose call, further up, already returned what the report says. */
  const isAnswered = (message: SessionRequestMessage, before: readonly SessionRequestMessage[]) => {
    const { source, childID } = message.metadata ?? {}
    if (source !== "subagent" || typeof childID !== "string") return false
    const report = texts(message.content).join("\n")
    const body = report
      .slice(report.indexOf('">\n') + 3, report.lastIndexOf("\n</background-result>"))
      .split("\n\nBackground work still running:\n")[0]!
    const answers = [`<subagent sessionID="${childID}" state="completed">`, `Subagent failed (sessionID: ${childID})`, `Subagent cancelled (sessionID: ${childID})`]
    return before.some((earlier) => {
      if (earlier.role !== "tool") return false
      const result = texts(earlier.content).join("\n")
      return answers.some((answer) => result.includes(answer)) && result.includes(body)
    })
  }
  // BR-25 / S-11: the enabled package agent named by its package settings.json; the last one in store-key order wins.
  const leadAgent = () =>
    instructions()
      .filter((item) => item.entry.kind === "agent" && item.installed.description.defaults?.agent === item.entry.id && allowed(item))
      .toSorted((left, right) => left.installed.key.localeCompare(right.installed.key))
      .at(-1)
  const transformAgents = (editor: AgentEditor) => {
    const lead = leadAgent()
    for (const item of instructions().filter(allowed).toSorted((left, right) => preferProject(right, left))) {
      if (item.entry.kind !== "agent") continue
      input.policy.bindPackageAgent(item.name, invocationRules(item), bindings(item))
      editor.update(item.name, (agent) => {
        // A package default must be selectable as a primary agent; delegation still reaches it.
        agent.mode = item.name === lead?.name ? "all" : "subagent"
        agent.hidden = false
        const definition = pluginInstructionDefinition(item.entry.instruction)
        agent.description = definition.description
        // The context hook inserts the rendered body only for this child invocation.
        agent.system = ""
        if (item.entry.invocation.maxTurns !== undefined) agent.steps = item.entry.invocation.maxTurns
      })
    }
  }
  await context.agent.transform((editor) => {
    transformAgents(editor)
    // Only here, before the post-phase configuration plugin: the user's own default_agent is applied after it and wins.
    // The post-activation tail reuses transformAgents without touching the default.
    const lead = leadAgent()
    if (lead) editor.default(lead.name)
  })
  // A later default (a package default, the user's default_agent) leads new sessions only: at a session's first prompt
  // the then-current default is pinned in its metadata, and an agent-less session is switched to it so the engine stops
  // re-selecting the default per request. The engine adapter returns a session without an explicit agent to this pin.
  await context.session.hook("prompt", async (event) => {
    Object.assign(event.prompt, handed.get(event.sessionID))
    handed.delete(event.sessionID)
    const session = await context.session.get({ sessionID: event.sessionID }).catch(() => undefined)
    if (!session || session.metadata?.[SESSION_DEFAULT_AGENT_KEY] !== undefined) return
    const pinned = (await context.agent.list()).data[0]?.id
    if (!pinned) return
    await context.session.update({ sessionID: event.sessionID, metadata: { ...session.metadata, [SESSION_DEFAULT_AGENT_KEY]: pinned } })
    if (!session.agent) await context.session.switchAgent({ sessionID: event.sessionID, agent: pinned })
  })
  await context.command.transform((editor) => {
    for (const item of instructions().filter(allowed).toSorted((left, right) => preferProject(right, left))) {
      if (item.entry.kind === "agent" || !item.entry.invocation.userInvocable) continue
      editor.add({
        name: item.name,
        description: pluginInstructionDefinition(item.entry.instruction).description,
        execute: async (invocation, call) => {
          requireActive(item)
          const frame = await manualContext(invocation.sessionID, call.signal)
          if (item.entry.invocation.fork || item.entry.invocation.agent) {
            const expansion = await input.hooks.beforeExpansion(
              invocation.sessionID,
              item,
              invocation.prompt.text,
              undefined,
              () => allowed(item), call.signal,
            )
            await delegate(item, invocation.prompt.text, "", frame, "command", {}, expansion, attachedTo(invocation.prompt))
            return
          }
          const messageID = SessionMessage.ID.create()
          const scope = bind(invocation.sessionID, item, "", "command")
          let text: string
          try {
            await input.hooks.beforeExpansion(invocation.sessionID, item, invocation.prompt.text, messageID, () =>
              allowed(item), call.signal,
            )
            text = await prepared(item, invocation.prompt.text, invocation.sessionID, call.signal)
            scope.text = text
          } catch (error) {
            scope.dispose()
            if (scopes.get(invocation.sessionID)?.get(item.installed.key + ":" + item.entry.id) === scope)
              scopes.get(invocation.sessionID)?.delete(item.installed.key + ":" + item.entry.id)
            throw error
          }
          const session = await context.session.get({ sessionID: invocation.sessionID })
          const suggestion =
            !session.model && (await suggestedPackageModel(context, item.entry.invocation.model, input.counts, input.log))
          if (suggestion) {
            const [providerID, ...id] = suggestion.split("/")
            await context.session.switchModel({
              sessionID: invocation.sessionID,
              model: { providerID, id: id.join("/") } as never,
            })
          }
          await context.session.prompt({
            ...invocation.prompt,
            sessionID: invocation.sessionID,
            id: messageID,
            text,
            delivery: invocation.delivery,
          })
        },
      })
    }
  })
  const { Schema } = await import("effect")
  await context.tool.transform((editor) => {
    for (const tool of editor.list())
      if (["skill", "subagent", "read"].includes(tool.id)) tools.set(tool.id, { ...tool })
    for (const name of ["skill", "subagent"])
      editor.update(name, (tool) => {
        const original = tool.execute
        if (!Schema.isSchema(tool.input) || !("fields" in tool.input)) {
          input.log("runtime-failed: native " + name + " input schema unavailable")
          return
        }
        if (name === "subagent") tool.output = SUBAGENT_OUTPUT
        tool.input = engineToolInput(
          Schema.Struct({
            ...(tool.input.fields as Record<string, Schema.Top>),
            arguments: Schema.optionalKey(Schema.String),
          }),
        )
        tool.execute = async (value, frame) => {
          const data = record(value) ? value : {}
          const parent = [...(scopes.get(frame.sessionID)?.values() ?? [])].at(-1)?.item
          const source =
            typeof data[name === "skill" ? "id" : "agent"] === "string"
              ? String(data[name === "skill" ? "id" : "agent"])
              : ""
          const listed = name === "skill" ? (await context.skill.list()).data : []
          const selected = listed.find((skill) => skill.id === source)
          const matchesTool = (candidate: Instruction) =>
            candidate.entry.kind === (name === "skill" ? "skill" : "agent") &&
            (candidate.name === source ||
              (name === "skill" &&
                selected?.path === join(candidate.installed.pluginRoot, candidate.entry.sourcePath)) ||
              (parent?.installed.key === candidate.installed.key && candidate.entry.sourceName === source))
          const item =
            activeInstructions().find(matchesTool) ??
            instructions().filter(inCurrentScope).toSorted(preferProject).find(matchesTool)
          if (!item) {
            const stale = known.get((name === "skill" ? "skill" : "agent") + ":" + source.replace(/^skill--/, ""))
            if (stale) requireActive(stale)
            return original(value, frame)
          }
          requireActive(item)
          const rawArguments = typeof data.arguments === "string" ? data.arguments : ""
          if (name === "subagent")
            return delegate(item, rawArguments, typeof data.prompt === "string" ? data.prompt : "", frame, "tool", data)
          if (
            !item.entry.invocation.implicitInvocation &&
            ![...(scopes.get(frame.sessionID)?.values() ?? [])].some(
              (scope) =>
                scope.item.installed.key === item.installed.key &&
                scope.item.entry.id === item.entry.id &&
                ["command", "attachment"].includes(scope.via),
            )
          )
            throw new Error("runtime-failed: skill requires an explicit invocation: " + item.entry.sourceName)
          const loaded = await original({ ...data, id: selected?.id ?? "skill--" + item.name }, frame)
          if (item.entry.invocation.fork || item.entry.invocation.agent) {
            const result = await delegate(item, rawArguments, "", frame, "tool")
            // The result of a `skill` call is one of the skill tool's own.
            const content = texts(result.content).join("\n")
            return { ...result, output: { directory: textBindings(item).skillDir, content } }
          }
          const text = await prepared(item, rawArguments, frame.sessionID, frame.signal)
          bind(frame.sessionID, item, text, "tool")
          const body = selected?.content.trim()
          const replace = (content: string) => (body ? content.replace(body, () => text) : text)
          return {
            ...loaded,
            ...(record(loaded.output) && typeof loaded.output.content === "string"
              ? { output: { ...loaded.output, content: replace(loaded.output.content) } }
              : {}),
            ...(typeof loaded.content === "string" ? { content: replace(loaded.content) } : {}),
          }
        }
      })
  })
  const releasePrompt = input.hooks.onPrompt(async (event, call) => {
    for (const scope of scopes.get(event.sessionID)?.values() ?? []) {
      if (scope.pendingPrompt) {
        scope.pendingPrompt = false
        continue
      }
      if (scope.via !== "task") {
        scope.dispose()
        scopes.get(event.sessionID)?.delete(scope.item.installed.key + ":" + scope.item.entry.id)
      }
    }
    const attached: { id: string; scope: Scope }[] = []
    for (const attachment of event.prompt.skills ?? []) {
      const listed = (await context.skill.list()).data.find((skill) => skill.id === attachment.id)
      const item = instructions().find(
        (candidate) =>
          candidate.entry.kind === "skill" &&
          listed?.path === join(candidate.installed.pluginRoot, candidate.entry.sourcePath),
      )
      if (!item) continue
      attached.push({ id: attachment.id, scope: bind(event.sessionID, item, "", "attachment") })
    }
    for (const current of attached) {
      const scope = current.scope
      const item = scope.item
      try {
        await input.hooks.beforeExpansion(event.sessionID, item, "", event.messageID, () => allowed(item), call.signal)
        scope.text = await prepared(item, "", event.sessionID, call.signal)
      } catch (error) {
        for (const pending of attached.slice(attached.indexOf(current))) {
          pending.scope.dispose()
          const key = pending.scope.item.installed.key + ":" + pending.scope.item.entry.id
          if (scopes.get(event.sessionID)?.get(key) === pending.scope) scopes.get(event.sessionID)?.delete(key)
        }
        throw error
      }
      event.prompt.skills = event.prompt.skills?.filter((skill) => skill.id !== current.id)
    }
  })
  await context.session.hook("context", async (event, call) => {
    // A package agent leading a top-level session gets the same prepared body, preload and call rules as a delegated child.
    const lead = activeInstructions().find((item) => item.entry.kind === "agent" && item.name === event.agent)
    if (lead && !scopes.get(event.sessionID)?.has(lead.installed.key + ":" + lead.entry.id)) {
      const session = await context.session.get({ sessionID: event.sessionID })
      if (!session.parentID) bind(event.sessionID, lead, await prepared(lead, "", event.sessionID, call.signal), "main")
    }
    // A subagent reports in the background, after its call returned: the parent learns here that a child ran out of turns.
    for (const [child, note] of partial)
      if (parents.get(child) === event.sessionID) event.system.push({ type: "text", text: note })
    event.messages = event.messages.filter((message, index) => !isAnswered(message, event.messages.slice(0, index)))
    const active = [...(scopes.get(event.sessionID)?.values() ?? [])]
    for (const scope of active) {
      requireActive(scope.item)
      const last = event.messages.at(-1)
      if (
        scope.item.entry.invocation.maxTurns !== undefined &&
        last?.metadata?.codepuppyRole === "last-step"
      )
        partial.set(
          event.sessionID,
          renderTemplate(PACKAGE_PARTIAL_ID, {
            name: "source maxTurns=" + scope.item.entry.invocation.maxTurns + ", sessionID=" + event.sessionID,
          }),
        )
      if (["task", "path", "attachment", "main"].includes(scope.via)) event.system.push({ type: "text", text: scope.text })
    }
    const scope = active.findLast((scope) => scope.item.entry.invocation.effort)
    if (
      (event.model.variant !== undefined && event.model.variant !== "default") ||
      !scope?.item.entry.invocation.effort
    )
      return
    const variant = await packageEffortVariant(context, event.model, scope.item.entry.invocation.effort, input.log)
    if (variant?.settings) Object.assign(event.options, variant.settings)
  })
  await context.session.hook("http.request", async (event) => {
    const scope = [...(scopes.get(event.sessionID)?.values() ?? [])].findLast(
      (scope) => scope.item.entry.invocation.effort,
    )
    if (
      !scope?.item.entry.invocation.effort ||
      (event.model.variant !== undefined && event.model.variant !== "default") ||
      event.kind !== "primary"
    )
      return
    requireActive(scope.item)
    const variant = await packageEffortVariant(context, event.model, scope.item.entry.invocation.effort, input.log)
    if (variant?.headers)
      for (const [name, value] of Object.entries(variant.headers)) event.request.headers.set(name, value)
    if (!variant?.body) return
    const body: unknown = await event.request.clone().json()
    if (!record(body)) throw new Error("runtime-failed: reasoning variant requires a JSON model request")
    const apply = (target: Record<string, unknown>, overlay: Readonly<Record<string, unknown>>) => {
      for (const [key, value] of Object.entries(overlay)) {
        const before = target[key]
        if (record(before) && record(value)) {
          apply(before, value)
          continue
        }
        target[key] = value
      }
    }
    apply(body, variant.body)
    event.request = new Request(event.request, { body: JSON.stringify(body) })
  })
  await context.session.hook("experimental.idle", (event) => {
    // What it started in the background wakes it again, and it goes on with the same instructions and rules.
    const goesOn = event.background.some((work) => work.kind !== "shell")
    if (goesOn) working.add(event.sessionID)
    else working.delete(event.sessionID)
    if (!goesOn && !input.hooks.continuesTask(event.sessionID)) clear(event.sessionID)
  })
  await context.tool.hook("execute.after", async (event, call) => {
    if (event.status !== "completed" || !["read", "edit", "write"].includes(event.tool) || !record(event.input)) return
    const raw = event.input.path ?? event.input.filePath ?? event.input.file_path
    if (typeof raw !== "string") return
    const root = input.projectRoot() ?? context.location.directory
    const file = relative(root, isAbsolute(raw) ? raw : resolve(context.location.directory, raw))
      .split("\\")
      .join("/")
    if (file === ".." || file.startsWith("../")) return
    for (const item of instructions()) {
      if (
        item.entry.kind !== "skill" ||
        !item.entry.invocation.implicitInvocation ||
        !item.entry.invocation.paths.length ||
        !allowed(item)
      )
        continue
      if (!item.entry.invocation.paths.some((pattern) => Glob.match(pattern, file))) continue
      const current = scopes.get(event.sessionID)?.get(item.installed.key + ":" + item.entry.id)
      if (current && allowed(current.item)) continue
      const text = await prepared(item, "", event.sessionID, call.signal)
      bind(event.sessionID, item, text, "path")
    }
  })
  const revoke = async () => {
    for (const [sessionID, entries] of scopes)
      for (const [key, scope] of entries) {
        if (allowed(scope.item)) continue
        if (scope.via === "task") await context.session.interrupt({ sessionID: sessionID as ToolContext["sessionID"] })
        scope.dispose()
        entries.delete(key)
      }
  }
  const changed = () => {
    void revoke().catch((cause) => input.log("runtime-failed: package invocation cancellation: " + String(cause)))
    // DESIGN-v033-core-reliability §4.4 / R29(#1919):项目包的 agent / command 不写全局显式文件;快照前进时这一 Location
    // 经引擎既有的热加载重读它们,不重建 Location、不重启引擎。
    void context.agent.reload().catch((cause) => input.log("runtime-failed: package agent reload: " + String(cause)))
    void context.command.reload().catch((cause) => input.log("runtime-failed: package command reload: " + String(cause)))
  }
  const stopSnapshot = watchRuntimeSnapshot(input.root, changed, input.log)
  return {
    transformAgents,
    /** {@link ownModel} of the package agent called `name`. */
    ownModel: async (name: string) => {
      const item = activeInstructions().find((item) => item.entry.kind === "agent" && item.name === name)
      return item && ownModel(item)
    },
    dispose: async () => {
      disposed = true
      events.abort()
      releasePrompt()
      stopSnapshot()
      await revoke()
      for (const sessionID of scopes.keys()) clear(sessionID)
    },
  }
}
