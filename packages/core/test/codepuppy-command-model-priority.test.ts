// #1560 on OpenCode 2 (#1662 L4 Unit C; #1666 ruling 6737930969): a model the user picked out-ranks a command's and its
// agent's recommended model. The re-taken file is packages/core/src/config/plugin/command.ts; the command plugin, the
// Command service and (for the subtask path) Session / Agent / SubagentJob are production, wired as upstream's
// test/config/command.test.ts wires them.
//
// "Picked" is the session's `model`: Code Puppy's adapter switches the session model to the composer's pick before
// every send (L6 contract). A session with no model still takes the command's model (upstream behaviour, kept).
// Red if the re-take is reverted: the direct path calls switchModel over the pick, and a subtask child gets the
// command's model instead of the parent's pick.
import { describe, expect } from "bun:test"
import { DateTime, Effect } from "effect"
import { Document, Info } from "@opencode/schema/config"
import { Session } from "@opencode/core/session"
import { SessionExecution } from "@opencode/core/session/execution"
import { Job } from "@opencode/core/job"
import { SubagentJob } from "@opencode/core/session/subagent-job"
import { Agent } from "@opencode/core/agent"
import { SessionInbox } from "@opencode/schema/session-inbox"
import { SessionMessage } from "@opencode/schema/session-message"
import { Command } from "@opencode/core/command"
import { Config } from "@opencode/core/config"
import { CodePuppyProjectGate } from "@opencode/core/config/codepuppy-project-gate"
import { ConfigCommandPlugin } from "@opencode/core/config/plugin/command"
import { renderPackageInstruction, bindPackageShellCommand } from "@opencode/plugin/codepuppy-package-runtime"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { FSUtil } from "@opencode/util/fs-util"
import { Bus } from "@opencode/core/bus"
import { AppProcess } from "@opencode/util/process"
import { ChildProcess } from "effect/process"
import { tmpdirScoped } from "./fixture/tmpdir"
import { Location } from "@opencode/core/location"
import { AbsolutePath } from "@opencode/core/schema"
import { Mcp } from "@opencode/core/mcp/index"
import { ShellSelect } from "@opencode/core/shell/select"
import { Global } from "@opencode/util/global"
import { Layer, Schema } from "effect"
import { emptyConfigLayer, emptyMcpLayer, testLocationLayer } from "./fixture/mcp"
import { tempGlobalLayer } from "./fixture/global"
import { offlineModels } from "./fixture/models"
import { testEffect } from "./lib/effect"
import { host } from "./plugin/host"

const it = testEffect(
  AppNodeBuilder.build(
    LayerNode.group([Command.node, Bus.node, FSUtil.node, AppProcess.node, Location.node, ShellSelect.node, Session.node, Job.node, SubagentJob.node, Agent.node]),
    [
      Mcp.node.replace(emptyMcpLayer),
      Config.node.replace(emptyConfigLayer),
      Location.node.replace(testLocationLayer),
      ShellSelect.node.replace(
        Layer.succeed(ShellSelect.Service, ShellSelect.Service.of({ resolve: () => Effect.succeed("sh"), transform: () => Effect.die("unused"), reload: () => Effect.die("unused") })),
      ),
      Global.node.replace(tempGlobalLayer),
      SessionExecution.node.replace(SessionExecution.noopLayer),
      offlineModels,
    ],
  ),
)
const decode = Schema.decodeUnknownSync(Info)

const PICKED = { providerID: "picked", id: "user-choice" }
const COMMAND_MODEL = { providerID: "cmd", model: "command-choice" }
const AGENT_MODEL = { providerID: "agent", id: "agent-choice" }

it.live("native argument suffix stays on the native syntax axis", () => Effect.gen(function* () {
  const result = yield* runCommand({ template: "$ARGUMENTS[0]" }, {})
  expect(result.prompts).toEqual(["go[0]"])
}))

it.live("package instruction renders source nodes before bound values and arguments", () => Effect.gen(function* () {
  yield* runCommand({ template: "Initialize native command services" }, {})
  const location = yield* Location.Service
  const render = (parts: Parameters<typeof renderPackageInstruction>[1]["parts"], rawArguments: string) => Effect.promise(() => renderPackageInstruction(location, { parts, rawArguments, arguments: ["target"], syntax: "claude", cwd: location.directory }))
  expect(yield* render(["$0 | $1 | $ARGUMENTS[2] | $target | ", { boundValue: "!`printf BOUND_EXECUTED` $0" }], '"first value" second')).toBe('first value | second | $ARGUMENTS[2] | first value | !`printf BOUND_EXECUTED` $0')
  expect(yield* render(["$ARGUMENTS"], '!`printf ARG_EXECUTED`')).toBe('!`printf ARG_EXECUTED`')
  expect(yield* render(["!`printf '<%s>' $0`"], "'a b' c")).toBe("<a b>")
  expect(yield* render(["!`printf '<%s>' \"$0\"`"], "'a$HOME`printf injected`\"b'")).toBe('<a$HOME`printf injected`"b>')
  expect(yield* render(["!`printf '<%s>' '$0'`"], '"it\'s safe"')).toBe("<it's safe>")
  expect(yield* render(["!`printf '<%s>' ", { boundValue: "root with ' quote" }, "`"], "")).toBe("<root with ' quote>")
  expect(yield* render(["$0,$1,$2,$3"], "'' escaped\\ space 'literal\\slash'")).toBe(",escaped space,literal\\slash,$3")
  expect(yield* render(["No placeholders"], "raw input")).toBe("No placeholders\n\nARGUMENTS: raw input")
}))

// #1944:随包表格技能(codepuppy-plugins office-docs/xlsx/SKILL.md)正文里的绝对引用 `$B$5`、混合引用与金额,
// 不是位置参数 —— 它们原样保留,用户带的文件名与任务照常接到末尾。
it.live("spreadsheet references and amounts in instruction prose stay literal and the user's request still arrives", () => Effect.gen(function* () {
  const prose = "Cross-sheet: `='Assumptions Inputs'!$B$5`. Growth `=B5*(1+$B$6)`, mixed A$7, amounts $5.00 and $1,000, unit ($mm)."
  const request = '季度经营明细.xlsx "在 Summary 表算出毛利率"'
  expect((yield* runCommand({ template: prose }, {})).prompts).toEqual([prose + "\n\ngo"])
  const location = yield* Location.Service
  const render = (source: string, syntax: "claude" | "codex" | "opencode", rawArguments = request) =>
    Effect.promise(() => renderPackageInstruction(location, { parts: [source], rawArguments, arguments: [], syntax, cwd: location.directory }))
  expect(yield* render(prose, "claude")).toBe(prose + "\n\nARGUMENTS: " + request)
  expect(yield* render(prose, "codex")).toBe(prose + "\n\nARGUMENTS: " + request)
  expect(yield* render(prose, "opencode")).toBe(prose + "\n\n" + request)
  // 真正的位置参数照常替换,同一段里的单元格引用不被第 5~9 个参数顶掉。
  expect(yield* render("Fill =SUM($B$5:$B$9) for $0", "claude", "a b c d e f g h i j")).toBe("Fill =SUM($B$5:$B$9) for a")
  expect(yield* render("Fill =SUM($B$5:$B$9) for $1", "opencode", "a b c d e f g h i j")).toBe("Fill =SUM($B$5:$B$9) for a b c d e f g h i j")
}))

// #1944:整数金额 `$100` 与位置参数同形,但没有哪个用户参数填得到它 —— 它不算「用掉了参数」,原样留在正文里,
// 用户的文件名与任务照常接到末尾。真正声明了的位置($1、$2…)照旧替换,缺了的照旧留空。
it.live("an integer amount that no argument fills stays literal and does not swallow the user's request", () => Effect.gen(function* () {
  const request = "季度.xlsx 算毛利率"
  expect((yield* runCommand({ template: "Budget $100." }, {})).prompts).toEqual(["Budget $100.\n\ngo"])
  const location = yield* Location.Service
  const render = (source: string, syntax: "claude" | "codex" | "opencode", rawArguments = request) =>
    Effect.promise(() => renderPackageInstruction(location, { parts: [source], rawArguments, arguments: [], syntax, cwd: location.directory }))
  expect(yield* render("Budget $100.", "claude")).toBe("Budget $100.\n\nARGUMENTS: " + request)
  expect(yield* render("Budget $100.", "codex")).toBe("Budget $100.\n\nARGUMENTS: " + request)
  expect(yield* render("Budget $100.", "opencode")).toBe("Budget $100.\n\n" + request)
  // 同段里有真位置参数:$1 拿到全部参数(它是最后一个声明的位置),$100 仍是金额。
  expect(yield* render("Analyze $1. Budget $100.", "opencode")).toBe("Analyze " + request + ". Budget $100.")
  // 声明了却没给的位置仍按原语义留空。
  expect(yield* render("Compare $1 with $2", "opencode", "a")).toBe("Compare a with")
}))

it.live("native and package inline shells inherit process PATH and HOME", () => Effect.gen(function* () {
  const source = "!`printf '%s\\n%s' \"$PATH\" \"$HOME\"`"
  const expected = process.env.PATH + "\n" + process.env.HOME
  const native = yield* runCommand({ template: source + "\n$ARGUMENTS" }, {})
  expect(native.prompts).toEqual([expected + "\ngo"])
  const location = yield* Location.Service
  expect(yield* Effect.promise(() => renderPackageInstruction(location, { parts: [source], rawArguments: "", arguments: [], syntax: "claude", cwd: location.directory }))).toBe(expected)
}))

it.live("package inline shells receive the invocation environment without reinterpreting its values", () => Effect.gen(function* () {
  yield* runCommand({ template: "Initialize native command services" }, {})
  const location = yield* Location.Service
  const value = "session value ; $(printf INJECTED)"
  const result = yield* Effect.promise(() => renderPackageInstruction(location, {
    parts: ["!`printf '%s|%s|%s' \"$PACKAGE_SESSION_VALUE\" \"$0\" \"${HOME-unset}\"`"],
    syntax: "claude", rawArguments: "'argument ; literal'", arguments: [], cwd: location.directory,
    environment: { PACKAGE_SESSION_VALUE: value, HOME: undefined },
  }))
  expect(result).toBe(value + "|argument ; literal|unset")
}))

it.live("declared argument names select their ordered values", () => Effect.gen(function* () {
  yield* runCommand({ template: "Initialize native command services" }, {})
  const location = yield* Location.Service
  const render = (names: readonly string[]) => Effect.promise(() => renderPackageInstruction(location, { parts: ["$target/$missing/$2"], rawArguments: "first second", arguments: names, syntax: "claude", cwd: location.directory }))
  expect(yield* render(["target", "missing"])).toBe("first/second/$2")
  expect(yield* render(["unused", "target", "missing"])).toBe("second//$2")
}))

// Fenced shell form from anthropics/claude-plugins-official@0fbfda5a91f4,
// commands/ralph-loop.md; replace only the setup command with an observable printf.
it.live("fenced shell source executes before arguments without executing bound fences", () => Effect.gen(function* () {
  expect((yield* runCommand({ template: "```!\nprintf FENCED_SETUP\n```\n$ARGUMENTS" }, {})).prompts).toEqual(["FENCED_SETUP\ngo"])
  const location = yield* Location.Service
  const bound = "```!\nprintf BOUND_SETUP\n```"
  expect(yield* Effect.promise(() => renderPackageInstruction(location, { parts: [{ boundValue: bound }], rawArguments: "", arguments: [], syntax: "claude", cwd: location.directory }))).toBe(bound)
}))

it.live("untrusted project fenced shell stays source and records deferred execution", () => Effect.gen(function* () {
  const location = yield* Location.Service
  const template = "```!\nprintf UNTRUSTED_SETUP\n```"
  const filepath = AbsolutePath.make(location.directory + "/opencode.json")
  CodePuppyProjectGate.install({ trusted: () => false })
  const gate = yield* CodePuppyProjectGate.begin({ directory: location.directory, home: location.directory + "/home" })
  const raw = { commands: { review: { template } } }
  gate.document(filepath)!.raw(JSON.stringify(raw), filepath)
  const document = new Document({ type: "document", path: filepath, info: decode(raw) })
  yield* gate.finish([document])
  expect((yield* runCommand({ template }, {}, document)).prompts).toEqual([template + "\n\ngo"])
  expect(CodePuppyProjectGate.view(location.directory)?.withheld).toContainEqual(expect.objectContaining({ kind: "command-run", name: "review", fields: ["shell"] }))
}).pipe(Effect.ensuring(Effect.sync(() => CodePuppyProjectGate.resetForTest()))))

it.live("shell argument lists preserve each parsed word while text retains the raw arguments", () => Effect.gen(function* () {
  yield* runCommand({ template: "Initialize native command services" }, {})
  const location = yield* Location.Service
  const render = (source: string, syntax: "claude" | "opencode") => Effect.promise(() => renderPackageInstruction(location, { parts: [source], rawArguments: '\"first value\" \"x;id\" \"\"', arguments: [], syntax, cwd: location.directory }))
  expect(yield* render("!`printf '<%s>' $ARGUMENTS`", "claude")).toBe("<first value><x;id><>")
  expect(yield* render("!`printf '<%s>' $1`", "opencode")).toBe("<first value><x;id><>")
  expect(yield* render("$ARGUMENTS", "claude")).toBe('\"first value\" \"x;id\" \"\"')
}))

it.live("shell runtime values stay data in command substitutions and unquoted heredocs", () => Effect.gen(function* () {
  yield* runCommand({ template: "Initialize native command services" }, {})
  const location = yield* Location.Service
  const cases = [
    { source: `!\`printf '<%s>' "$(printf '%s' "$0")"\``, value: 'x"; printf INJECTED; printf "', expected: '<x"; printf INJECTED; printf ">' },
    { source: "!`cat <<EOF\n$0\nEOF\n`", value: "x;$(printf INJECTED)", expected: "x;$(printf INJECTED)" },
    { source: `!\`printf '<%s>' "$(printf '%s' "$0")"\``, value: "two words *", expected: "<two words *>" },
  ]
  const actual: string[] = []
  for (const item of cases) actual.push(yield* Effect.promise(() => renderPackageInstruction(location, { parts: [item.source], rawArguments: "'" + item.value + "'", arguments: [], syntax: "claude", cwd: location.directory })))
  expect(actual).toEqual(cases.map(item => item.expected))
}))

for (const item of [
  { name: "quoted heredoc retains source variables and binds literal argument data", source: "!`cat <<'EOF'\n$HOME\n$0\nEOF\n`", value: "hello ; $(printf INJECTED)", prefix: "$HOME\n" },
  { name: "quoted heredoc cannot be closed by a delimiter line in argument data", source: "!`cat <<'EOF'\n$0\nEOF\n`", value: "first\nEOF\nprintf INJECTED\n#", prefix: "" },
  { name: "quoted heredoc closes at the end of source without a final newline", source: "!`cat <<\"EOF\"\n$0\nEOF`", value: "end of source ; $(printf INJECTED)", prefix: "" },
  { name: "an apostrophe in a shell comment does not change argument quoting", source: "!`# don't open a quote\nprintf '%s' $0\n`", value: "x;$(printf INJECTED)", prefix: "" },
]) it.live(item.name, () => Effect.gen(function* () {
  yield* runCommand({ template: "Initialize native command services" }, {})
  const location = yield* Location.Service
  const actual = yield* Effect.promise(() => renderPackageInstruction(location, { parts: [item.source], rawArguments: "'" + item.value + "'", arguments: [], syntax: "claude", cwd: location.directory }))
  expect(actual).toBe(item.prefix + item.value)
}))

it.live("bound package shells use the compatible shell while static native source keeps the configured shell", () => {
  const priorities: (string | undefined)[] = []
  return Effect.gen(function* () {
    yield* runCommand({ template: "Initialize native command services" }, {})
    const location = yield* Location.Service
    const bound = yield* Effect.promise(() => bindPackageShellCommand(location, { parts: ["printf '%s' ", { boundValue: "bound value" }] }))
    const render = (parts: Parameters<typeof renderPackageInstruction>[1]["parts"], rawArguments = "") => Effect.promise(() => renderPackageInstruction(location, { parts, rawArguments, arguments: [], syntax: "claude", cwd: location.directory }))
    expect(yield* render(["!`printf '%s' ", { boundValue: "bound value" }, "`"])).toBe("bound value")
    expect(yield* render(["!`cat <<'EOF'\n$0\nEOF\n`"], "argument")).toBe("argument")
    expect(yield* render(["!`printf STATIC`"])).toBe("STATIC")
    expect(priorities).toEqual(["compat", "compat", "compat", "config"])
    expect(bound.executable).toBe("/bin/sh")
  }).pipe(Effect.provideService(ShellSelect.Service, ShellSelect.Service.of({
    resolve: input => Effect.sync(() => { priorities.push(input.priority); return input.priority === "compat" ? "/bin/sh" : "/bin/bash" }),
    transform: () => Effect.die("unused"), reload: () => Effect.void,
  })))
})

it.live("bind-only shell target shares the binding authority without executing", () => Effect.gen(function* () {
  yield* runCommand({ template: "Initialize native command services" }, {})
  const location = yield* Location.Service
  const fs = yield* FSUtil.Service
  const processes = yield* AppProcess.Service
  const tmp = yield* tmpdirScoped()
  const marker = tmp.path + "/bound marker"
  const runtime = yield* Effect.promise(() => import("@opencode/plugin/codepuppy-package-runtime"))
  const value = 'two words; $(printf INJECTED) " quote'
  const bound = yield* Effect.promise(() => runtime.bindPackageShellCommand(location, { parts: ["printf '%s' ", { boundValue: value }, "; printf touched > ", { boundValue: marker }] }))
  expect(yield* fs.exists(marker)).toBe(false)
  expect(bound.argv.join(" ")).not.toContain(value)
  const result = yield* processes.run(ChildProcess.make(bound.executable, [...bound.argv], { cwd: tmp.path, env: bound.env }))
  expect(result.stdout.toString()).toBe(value)
  expect(yield* fs.readFileString(marker)).toBe("touched")
}))

/** Runs one configured command through the production plugin and Command service; records what it asked the session to do. */
const runCommand = (command: Record<string, unknown>, session: { model?: typeof PICKED }, document?: Document) =>
  Effect.gen(function* () {
    const location = yield* Location.Service
    const commands = yield* Command.Service
    const switched: unknown[] = []
    const prompts: string[] = []
    yield* ConfigCommandPlugin.Plugin.effect(
      host({
        location: new Location.Info(location),
        command: { list: () => Effect.die("unused"), transform: commands.transform, reload: commands.reload },
        agent: {
          get: () => Effect.succeed({ data: { model: AGENT_MODEL, mode: "primary" } } as never),
          list: () => Effect.die("unused"),
          transform: () => Effect.die("unused"),
          reload: () => Effect.die("unused"),
        } as never,
        session: {
          get: () => Effect.succeed({ agent: "reviewer", ...session } as never),
          switchAgent: () => Effect.void,
          switchModel: (input) => Effect.sync(() => void switched.push(input.model)),
          prompt: (input) =>
            Effect.sync(() => {
              prompts.push(input.text)
              return SessionInbox.User.make({
                id: SessionMessage.ID.make("msg_test"),
                sessionID: input.sessionID,
                time: { created: DateTime.makeUnsafe(0) },
                type: "user",
                payload: { text: input.text },
                delivery: input.delivery ?? "steer",
              })
            }),
        },
      }),
    ).pipe(Effect.provide(Config.testLayer([document ?? new Document({ type: "document", info: decode({ commands: { review: command } }) })])))
    yield* commands.execute({ name: "review", invocation: { sessionID: Session.ID.make("ses_cmd"), prompt: { text: "go" }, delivery: "queue" } })
    return { switched, prompts }
  })

describe("#1560: the model the user picked out-ranks a command's", () => {
  it.live("a picked session: the command's own model does not switch it; the command still runs", () =>
    Effect.gen(function* () {
      const { switched, prompts } = yield* runCommand({ template: "Review", model: `${COMMAND_MODEL.providerID}/${COMMAND_MODEL.model}` }, { model: PICKED })
      expect(switched).toEqual([])
      expect(prompts).toEqual(["Review\n\ngo"])
    }),
  )

  it.live("a picked session: the command agent's model does not switch it either", () =>
    Effect.gen(function* () {
      const { switched, prompts } = yield* runCommand({ template: "Review", agent: "reviewer" }, { model: PICKED })
      expect(switched).toEqual([])
      expect(prompts).toEqual(["Review\n\ngo"])
    }),
  )

  it.live("a session with no model takes the command's model (upstream behaviour kept)", () =>
    Effect.gen(function* () {
      const { switched } = yield* runCommand({ template: "Review", model: `${COMMAND_MODEL.providerID}/${COMMAND_MODEL.model}` }, {})
      expect(switched).toEqual([{ id: COMMAND_MODEL.model, providerID: COMMAND_MODEL.providerID }])
    }),
  )

  const subtask = (parentModel: typeof PICKED | undefined) =>
    Effect.gen(function* () {
      const sessions = yield* Session.Service
      const location = yield* Location.Service
      const parent = yield* sessions.create({
        location: { directory: location.directory },
        agent: Agent.ID.make("build"),
        ...(parentModel ? { model: parentModel } : {}),
      } as never)
      const commands = yield* Command.Service
      yield* ConfigCommandPlugin.Plugin.effect(
        host({
          command: { list: () => Effect.die("unused"), transform: commands.transform, reload: commands.reload },
          // The subtask passes the subagent permission path first (#1129 E6); allowed here.
          permission: { hook: () => Effect.die("unused"), list: () => Effect.die("unused"), get: () => Effect.die("unused"), reply: () => Effect.die("unused"), assert: () => Effect.void } as never,
        }),
      ).pipe(
        Effect.provide(
          Config.testLayer([
            new Document({
              type: "document",
              info: decode({ commands: { review: { template: "Review", subtask: true, model: `${COMMAND_MODEL.providerID}/${COMMAND_MODEL.model}` } } }),
            }),
          ]),
        ),
      )
      yield* commands.execute({ name: "review", invocation: { sessionID: parent.id, prompt: { text: "go" }, delivery: "queue" } })
      const children = (yield* sessions.list()).data.filter((session) => session.parentID === parent.id)
      expect(children).toHaveLength(1)
      return children[0]!.model
    })

  it.live("a subtask command: the child session runs on the parent's picked model", () =>
    Effect.gen(function* () {
      expect(yield* subtask(PICKED)).toMatchObject(PICKED)
    }),
  )

  it.live("a subtask command from a session with no model: the child takes the command's model", () =>
    Effect.gen(function* () {
      expect(yield* subtask(undefined)).toMatchObject({ id: COMMAND_MODEL.model, providerID: COMMAND_MODEL.providerID })
    }),
  )
})
