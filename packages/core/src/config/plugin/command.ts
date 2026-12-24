export * as ConfigCommandPlugin from "./command.js"

import { define } from "@opencode/plugin/effect/plugin"
import { registerPackageInstructionRenderer, type PreparedInstruction } from "@opencode/plugin/codepuppy-package-runtime"
import type { Entry } from "@opencode/schema/config"
import { ConfigCommand } from "@opencode/schema/config/command"
import { AppProcess } from "@opencode/util/process"
import path from "path"
import { randomUUID } from "node:crypto"
import { Effect, FiberSet, Result, SchemaIssue, SchemaParser } from "effect"
import { ChildProcess } from "effect/process"
import { Agent } from "../../agent.js"
import { Config } from "../../config.js"
import { Location } from "../../location.js"
import { Session } from "../../session.js"
import { SubagentJob } from "../../session/subagent-job.js"
import { SubagentTool } from "../../tool/plugin/subagent.js" // codepuppy(#1129)
import { ShellSelect } from "../../shell/select.js"
import { FSUtil } from "@opencode/util/fs-util"
import { CodePuppyProjectGate } from "../codepuppy-project-gate.js" // codepuppy(ADR-049)
import { ConfigMarkdown } from "../markdown.js"
import { ConfigEntryObserver } from "./entry-observer.js"

const decodeCommand = SchemaParser.decodeUnknownResult(ConfigCommand.Info)
const formatIssue = SchemaIssue.makeFormatterDefault()

export const Plugin = define({
  id: "opencode.config.command",
  effect: Effect.fn(function* (ctx) {
    const config = yield* Config.Service
    const fs = yield* FSUtil.Service
    // codepuppy(ADR-049) ── 保留项目命令正文,文件头控制字段暂缓,执行时沿用本代来源标记。
    const loadEntry = Effect.fnUntraced(function* (entry: Entry) {
      const gated = CodePuppyProjectGate.projectEntry(entry)
      if (entry.type === "document") return [{ commands: entry.info.commands, gated, file: entry.path }]
      if (entry.type !== "directory") return []
      const commands = yield* loadDirectory(fs, entry.path, CodePuppyProjectGate.markdown(ctx.location.directory, entry, "command"))
      return commands.map((command) => ({ commands: { [command.name]: command.info }, gated, file: command.filepath }))
    })
    // codepuppy ── end
    const location = yield* Location.Service
    const processes = yield* AppProcess.Service
    const shell = yield* ShellSelect.Service
    const sessions = yield* Session.Service
    const agents = yield* Agent.Service
    const subagents = yield* SubagentJob.Service
    // S-01: the Location owns the only renderer and its process service, including package invocations.
    const runInstruction = yield* FiberSet.makeRuntimePromise()
    yield* Effect.acquireRelease(
      Effect.sync(() => registerPackageInstructionRenderer(location, input =>
        runInstruction(evaluateTemplate(input, { location, processes, shell })), input =>
        runInstruction(Effect.gen(function* () {
          const executable = yield* shell.resolve({ priority: "compat" })
          const bound = bindTemplateNode({ kind: "shell", parts: input.parts.map(part => typeof part === "string" ? { source: part } : part) }, "literal", () => undefined)
          return { executable, argv: ShellSelect.args(executable, bound.text), env: bound.env }
        })))),
      registration => Effect.sync(() => registration.dispose()),
    )
    const load = Effect.fn("ConfigCommandPlugin.load")(function* () {
      return yield* CodePuppyProjectGate.observe(ctx.location.directory, "command", // codepuppy(ADR-049)
        Effect.forEach(yield* config.entries(), loadEntry).pipe(Effect.map((documents) => documents.flat())), // codepuppy(ADR-049)
      ) // codepuppy(ADR-049)
    })
    const loaded = yield* ConfigEntryObserver.observeSources({
      config,
      event: ctx.event,
      directories: sourceDirectories,
      load,
      reload: ctx.command.reload(),
    })
    yield* ctx.command.transform((editor) => {
      for (const document of loaded.documents) {
        for (const [name, command] of Object.entries(document.commands ?? {})) {
          const gated = CodePuppyProjectGate.interpolation(ctx.location.directory, name, document.gated, document.file, instructionNodes({ parts: [command.template], syntax: "opencode" }).some(node => node.kind === "shell")) // codepuppy(ADR-049)
          const subagent = command.subagent ?? command.subtask
          editor.add({
            name,
            description: command.description,
            execute: (input) =>
              Effect.gen(function* () {
                const agent = command.agent === undefined ? undefined : Agent.ID.make(command.agent)
                const commandAgent = agent === undefined ? undefined : (yield* ctx.agent.get({ agentID: agent })).data
                const model =
                  command.model === undefined
                    ? commandAgent?.model
                    : {
                        id: command.model.model,
                        providerID: command.model.providerID,
                        ...(command.model.variant === undefined ? {} : { variant: command.model.variant }),
                      }
                const text = yield* evaluateTemplate({ parts: [command.template], syntax: "opencode", rawArguments: input.prompt.text, arguments: [], cwd: location.directory }, {
                  location,
                  processes,
                  shell,
                }, gated) // codepuppy(ADR-049)
                if (subagent ?? commandAgent?.mode === "subagent") {
                  const parent = yield* sessions.get(input.sessionID)
                  const selected = yield* agents.select(agent ?? parent.agent)
                  // codepuppy(#1129 E6) ── a subtask command is a delegation without a tool call, so it takes the subagent
                  // tool's own permission path (tool/plugin/subagent.ts) before any child session exists: the extension's
                  // policy decides it like the tool's call (deny, or ask with its identity envelope), no second policy here.
                  yield* ctx.permission.assert({
                    sessionID: parent.id,
                    agent: parent.agent,
                    action: SubagentTool.name,
                    resources: [selected.id],
                    save: [selected.id],
                    metadata: {},
                  })
                  // codepuppy ── end
                  const child = yield* sessions.create({
                    parentID: parent.id,
                    title: command.description ?? name,
                    agent: selected.id,
                    // codepuppy(#1560): the model the user picked for the parent session out-ranks the command's and its agent's.
                    model: parent.model ?? model ?? selected.info?.model,
                  })
                  yield* sessions.prompt({
                    ...input.prompt,
                    sessionID: child.id,
                    text: ["You are a subagent spawned by another session.", text].join("\n"),
                    resume: false,
                  })
                  const recovery = {
                    kind: "subagent" as const,
                    parentSessionID: parent.id,
                    childSessionID: child.id,
                    agent: selected.id,
                    description: command.description ?? name,
                  }
                  yield* subagents.start(recovery)
                  return
                }
                // codepuppy(#1560) ── a model the user picked for this session (its `model`) out-ranks the command's and its
                // agent's: the command switches the model only in a session that has none.
                if (agent !== undefined || model !== undefined) {
                  const session = yield* ctx.session.get({ sessionID: input.sessionID })
                  if (agent !== undefined && session.agent !== agent) {
                    // codepuppy(#1573 E4) — running as another agent is a delegation: it takes the subagent tool's
                    // permission path, decided by the session's own agent (the user's tier), before the switch.
                    yield* ctx.permission.assert({
                      sessionID: session.id,
                      agent: session.agent,
                      action: SubagentTool.name,
                      resources: [agent],
                      save: [agent],
                      metadata: {},
                    })
                    yield* ctx.session.switchAgent({ sessionID: input.sessionID, agent })
                  }
                  if (model !== undefined && session.model === undefined)
                    yield* ctx.session.switchModel({ sessionID: input.sessionID, model })
                }
                // codepuppy ── end
                yield* ctx.session.prompt({
                  ...input.prompt,
                  sessionID: input.sessionID,
                  text,
                  delivery: input.delivery,
                })
              }).pipe(Effect.asVoid),
          })
        }
      }
    })
  }),
})

// Keep in sync with the loadDirectory scan pattern and the name-strip regex in decode.
const sourceDirectories = ["command", "commands"] as const

// codepuppy(ADR-049) ── 每份项目 md 先过同一闸门,再交上游解码器。
function loadDirectory(fs: FSUtil.Interface, directory: string, frontmatter: (filepath: string, content: string) => string | undefined) {
  return Effect.gen(function* () {
    const files = yield* fs
      .scan("{command,commands}/**/*.md", { cwd: directory, absolute: true, dot: true, symlink: true })
      .pipe(Effect.orElseSucceed(() => [] as string[]))
    return yield* Effect.forEach(files.toSorted(), (filepath) =>
      fs.readFileStringSafe(filepath).pipe(
        Effect.flatMap((content) =>
          content === undefined ? Effect.undefined : decode(directory, filepath, frontmatter(filepath, content)),
        ),
        Effect.orElseSucceed(() => undefined),
      ),
    ).pipe(
      Effect.map((commands) =>
        commands.filter((command): command is { name: string; info: ConfigCommand.Info; filepath: string } => command !== undefined),
      ),
    )
  })
}

const decode = Effect.fnUntraced(function* (directory: string, filepath: string, content: string | undefined) {
  if (content === undefined) return
  const markdown = ConfigMarkdown.parseOption(content)
  if (!markdown) {
    yield* Effect.logWarning("command file skipped", { filepath, reason: "markdown" })
    return
  }
  const info = decodeCommand({
    ...ConfigMarkdown.joinLegacyVariant(markdown.data),
    template: markdown.content.trim(),
  })
  if (Result.isFailure(info)) {
    yield* Effect.logWarning("command file skipped", {
      filepath,
      reason: "frontmatter",
      issue: formatIssue(info.failure),
    })
    return
  }
  return {
    name: path
      .relative(directory, filepath)
      .replaceAll("\\", "/")
      .replace(/^(command|commands)\//, "")
      .replace(/\.md$/, ""),
    info: info.success,
    filepath,
  }
})
// codepuppy ── end

type InstructionNode = { source: string } | { boundValue: string }

// codepuppy(#1944) ── a `$` that continues a word or another `$` is not a parameter (spreadsheet references `$B$5`,
// `A$7`), and a position must end at a word boundary (amounts `$5.00`, `$1,000`, `$5k`); such prose stays literal.
const PARAMETER_START = "(?<![\\w$])\\$"
const POSITION_END = "(?!\\w|[.,]\\d)"
const POSITIONS = new RegExp(PARAMETER_START + "([1-9]\\d*)" + POSITION_END, "g")
const CLAUDE_PARAMETERS = new RegExp(PARAMETER_START + "(?:ARGUMENTS(?:\\[\\d+\\])?|\\d+" + POSITION_END + "|[A-Za-z_][A-Za-z_0-9]*)", "g")
const PARAMETERS = new RegExp(PARAMETER_START + "(?:ARGUMENTS|[1-9]\\d*" + POSITION_END + ")", "g")
// codepuppy ── end
type TemplateNode = { kind: "text" | "shell"; parts: InstructionNode[]; delimiter?: "`" | "```" }

// Compile source boundaries before inserting values. A bound value can occur inside a static shell node.
function instructionNodes(input: Pick<PreparedInstruction, "parts" | "syntax">): TemplateNode[] {
  const characters = input.parts.flatMap<string | { boundValue: string }>(part => typeof part === "string" ? [...part] : [part])
  const nodes: TemplateNode[] = [{ kind: "text", parts: [] }]
  const matches = (index: number, text: string) => [...text].every((character, offset) => characters[index + offset] === character)
  const fence = (index: number) => (index === 0 || characters[index - 1] === "\n") && matches(index, "```")
  for (let index = 0; index < characters.length; index++) {
    const character = characters[index]!
    const node = nodes.at(-1)!
    if (input.syntax !== "literal" && node.kind === "text") {
      const delimiter = fence(index) && matches(index, "```!") ? "```" : matches(index, "!`") ? "`" : undefined
      const start = index + (delimiter === "```" ? 4 : 2)
      if (delimiter && characters.some((_, closing) => closing >= start && (delimiter === "```" ? fence(closing) : matches(closing, "`")))) {
        nodes.push({ kind: "shell", parts: [], delimiter })
        index = start - 1
        continue
      }
    }
    if (node.kind === "shell" && (node.delimiter === "```" ? fence(index) : matches(index, "`"))) {
      index += node.delimiter!.length - 1
      nodes.push({ kind: "text", parts: [] })
      continue
    }
    const previous = node.parts.at(-1)
    if (typeof character === "string" && previous && "source" in previous) previous.source += character
    else node.parts.push(typeof character === "string" ? { source: character } : character)
  }
  return nodes
}

function evaluateTemplate(
  input: PreparedInstruction,
  services: {
    readonly location: Location.Info
    readonly processes: AppProcess.Interface
    readonly shell: ShellSelect.Interface
  },
  gated = false,
) {
  return Effect.gen(function* () {
    const nodes = instructionNodes(input)
    const args = parseArguments(input.rawArguments, input.syntax)
    // codepuppy(#1944) ── a position is a parameter when an argument fills it or the template declares it as a slot
    // ($1..$k with no gap); anything else, such as the amount in "Budget $100.", is prose and stays literal.
    const positions = new Set(nodes.flatMap(node => node.parts.flatMap(part => "source" in part ? [...part.source.matchAll(POSITIONS)].map(match => Number(match[1])) : [])))
    let declared = 0
    while (positions.has(declared + 1)) declared++
    const last = Math.max(0, ...[...positions].filter(position => position <= args.length || position <= declared))
    // codepuppy ── end
    let hasArguments = false
    const parameter = (token: string, kind: TemplateNode["kind"]): string | string[] | undefined => {
      if (input.syntax === "literal") return
      if (token === "$ARGUMENTS") { hasArguments = true; return kind === "shell" ? args : input.rawArguments }
      const index = token.match(input.syntax === "claude" ? /^\$(?:ARGUMENTS\[(\d+)\]|(\d+))$/ : /^\$([1-9]\d*)$/)
      if (index) {
        const position = Number(index[1] ?? index[2])
        const offset = position - (input.syntax === "claude" ? 0 : 1)
        // codepuppy(#1944) ── only a filled position uses the arguments up; an unfilled one leaves them to be appended.
        if (offset >= args.length) return input.syntax === "opencode" && position <= declared ? "" : token
        hasArguments = true
        // codepuppy ── end
        return input.syntax === "opencode" && position === last ? kind === "shell" ? args.slice(offset) : args.slice(offset).join(" ") : args[offset]!
      }
      if (input.syntax !== "claude") return
      const named = input.arguments.indexOf(token.slice(1))
      if (named < 0) return
      hasArguments = true
      return args[named] ?? ""
    }
    const rendered = nodes.map(node => ({ kind: node.kind, delimiter: node.delimiter, ...bindTemplateNode(gated ? { ...node, kind: "text" } : node, input.syntax, parameter) }))
    const outputs = yield* Effect.forEach(rendered, node => {
      if (node.kind !== "shell") return Effect.succeed(node.text)
      if (gated) return Effect.succeed(node.delimiter === "```" ? "```!" + node.text + "```" : "!`" + node.text + "`")
      return Effect.gen(function* () {
        const shell = yield* services.shell.resolve({ priority: node.hasValues ? "compat" : "config" })
        return yield* services.processes.run(ChildProcess.make(shell, ShellSelect.args(shell, node.text), { cwd: input.cwd, stdin: "ignore", extendEnv: true, env: { ...input.environment, ...node.env } }), { combineOutput: true }).pipe(
          Effect.map(result => (result.output ?? Buffer.concat([result.stdout, result.stderr])).toString("utf8")),
          Effect.mapError(error => new Error("Shell interpolation failed: " + error.message)),
        )
      })
    }, { concurrency: 2 })
    const text = outputs.join("").trim()
    if (hasArguments || !input.rawArguments.trim()) return text
    return text + "\n\n" + (input.syntax === "opencode" ? input.rawArguments : "ARGUMENTS: " + input.rawArguments)
  })
}

function bindTemplateNode(node: TemplateNode, syntax: PreparedInstruction["syntax"], parameter: (token: string, kind: TemplateNode["kind"]) => string | string[] | undefined) {
  const env: Record<string, string> = {}
  const prefix = "CODEPUPPY_PACKAGE_" + randomUUID().replaceAll("-", "") + "_"
  const pieces: ({ source: string } | { values: readonly string[] })[] = []
  for (const part of node.parts) {
    if ("boundValue" in part) { pieces.push({ values: [part.boundValue] }); continue }
    const pattern = syntax === "claude" ? CLAUDE_PARAMETERS : PARAMETERS // codepuppy(#1944)
    let end = 0
    for (const match of part.source.matchAll(pattern)) {
      pieces.push({ source: part.source.slice(end, match.index) })
      const argument = parameter(match[0], node.kind)
      pieces.push(argument === undefined ? { source: match[0] } : { values: Array.isArray(argument) ? argument : [argument] })
      end = match.index + match[0].length
    }
    pieces.push({ source: part.source.slice(end) })
  }
  const payload = pieces.flatMap(piece => "source" in piece ? [piece.source] : piece.values).join("")
  let wireDelimiter = prefix + "HEREDOC"
  while (payload.includes(wireDelimiter)) wireDelimiter += "_"
  const quotes = [""]
  const pending: { delimiter: string; tabs: boolean; quoted: boolean }[] = []
  let heredoc: typeof pending[number] | undefined
  let line = ""
  let lineHasValue = false
  let escaped = false
  let comment = false
  let wordStart = true
  let text = ""
  const endHeredocLine = () => {
    if (heredoc && !lineHasValue && (heredoc.tabs ? line.replace(/^\t+/, "") : line) === heredoc.delimiter) {
      if (heredoc.quoted) text = text.slice(0, text.length - line.length) + (heredoc.tabs ? line.match(/^\t*/)?.[0] ?? "" : "") + wireDelimiter
      heredoc = pending.shift()
    }
    line = ""
    lineHasValue = false
  }
  const source = (input: string) => {
    if (node.kind !== "shell") { text += input; return }
    for (let index = 0; index < input.length; index++) {
      const character = input[index]!
      if (heredoc) {
        if (character !== "\n") { line += character; text += character; continue }
        endHeredocLine()
        text += character
        wordStart = true
        continue
      }
      if (comment) {
        text += character
        if (character === "\n") { comment = false; wordStart = true; heredoc = pending.shift() }
        continue
      }
      const quote = quotes.at(-1)!
      if (escaped) { text += character; escaped = false; wordStart = false; continue }
      if (character === "\\" && quote !== "'") { text += character; escaped = true; wordStart = false; continue }
      if (quote !== "'" && input.slice(index, index + 2) === "$(") { text += "$("; quotes.push(""); index++; wordStart = true; continue }
      if (quote) { text += character; if (character === quote) quotes[quotes.length - 1] = ""; wordStart = false; continue }
      if (character === "#" && wordStart) { comment = true; text += character; continue }
      const redirect = input.slice(index).match(/^<<(-?)(?!<)[ \t]*(?:'([^']+)'|"([^"]+)"|([^\s;&|<>]+))/)
      if (redirect) {
        const delimiter = redirect[2] ?? redirect[3] ?? redirect[4]!
        const quoted = redirect[2] !== undefined || redirect[3] !== undefined
        pending.push({ delimiter, tabs: redirect[1] === "-", quoted })
        text += quoted ? redirect[0].slice(0, -delimiter.length - 2) + "'" + wireDelimiter + "'" : redirect[0]
        index += redirect[0].length - 1
        wordStart = false
        continue
      }
      text += character
      if (character === "'" || character === '"') quotes[quotes.length - 1] = character
      if (character === "(") quotes.push("")
      if (character === ")" && quotes.length > 1) quotes.pop()
      wordStart = /[\s;&|()<>]/.test(character)
      if (character === "\n" && pending.length) heredoc = pending.shift()
    }
  }
  const value = (input: string) => {
    if (node.kind !== "shell") return input
    if (heredoc) {
      lineHasValue = true
      if (heredoc.quoted) return input
    }
    const name = prefix + Object.keys(env).length
    env[name] = input
    const reference = "${" + name + "}"
    if (heredoc || quotes.at(-1) === '"') return reference
    return quotes.at(-1) === "'" ? "'\"" + reference + "\"'" : '"' + reference + '"'
  }
  for (const piece of pieces) {
    if ("source" in piece) { source(piece.source); continue }
    const quote = quotes.at(-1)!
    text += piece.values.map(value).join(heredoc || !quote ? " " : quote + " " + quote)
    if (piece.values.length && !heredoc && !comment) wordStart = false
  }
  endHeredocLine()
  return { text, env, hasValues: pieces.some(piece => "values" in piece) }
}

function parseArguments(input: string, syntax: PreparedInstruction["syntax"]) {
  if (syntax !== "claude") return (input.match(/(?:\[Image\s+\d+\]|"[^"]*"|'[^']*'|[^\s"']+)/gi) ?? []).map(arg => arg.replace(/^["']|["']$/g, ""))
  const args: string[] = []
  let word = ""
  let active = false
  let quote = ""
  let escaped = false
  for (const character of input) {
    if (escaped) { word += character; active = true; escaped = false; continue }
    if (character === "\\" && quote !== "'") { escaped = true; active = true; continue }
    if (quote) { if (character === quote) quote = ""; else word += character; continue }
    if (character === '"' || character === "'") { quote = character; active = true; continue }
    if (/\s/.test(character)) { if (active) args.push(word); word = ""; active = false; continue }
    active = true
    word += character
  }
  if (escaped) word += "\\"
  if (active) args.push(word)
  return args
}
