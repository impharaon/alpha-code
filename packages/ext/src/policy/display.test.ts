import { expect, test } from "bun:test"
import { chmodSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Tool } from "../../../schema/src/tool"
import { ToolFailure } from "../../../ai/src/schema/errors"
import { attachFailureGrounding, attachNetFailure, attachTerminal, attachUnattendedDenial, attachWriteDenied, refusedWritePaths, refusedWriteNote, refusedWriteTargets } from "./display"
import { CONTEXT_INJECTIONS, NOTHING_PRODUCED_ID, NOTHING_PRODUCED_NOTE, OPERATION_REFUSED_ID, OPERATION_REFUSED_NOTE, WRITE_APPROVED_RETRY_ID, WRITE_APPROVED_RETRY_NOTE, WRITE_NO_RIGHT_NOTE, WRITE_REFUSED_NOTE, explainToolFailure } from "../context-injection"
import type { ToolFacts } from "./identity"

// The real plugin Error constructor; error shape/cause chain matches the real-engine fixture
// ui-mac/src/main/fence-write-denied.engine.cases.ts. No synthetic main eligibility authority.
const errorEvent = (tool: string, input: unknown, error: unknown) => ({ tool, input, status: "error" as const, error: new Tool.Error({ message: "Unable to write", error }) })
const eperm = () => Object.assign(new Error("operation not permitted"), { code: "EPERM" })
const neutral = (event: ReturnType<typeof errorEvent>) => {
  expect(event.error.message).toContain(WRITE_REFUSED_NOTE)
  expect(event.error.message).not.toMatch(/restart|fixed when|wasn't opened|not inside a project/i)
  expect(event.error.message).toMatch(/stop and tell the user/i)
}

test("known relative write target and EPERM do not prove the project's open registration", () => {
  const event = errorEvent("write", { path: "a.txt", content: "x" }, eperm())
  attachWriteDenied(event, undefined)
  neutral(event)
})
test("known absolute project-external target stays neutral: it could be another writable project", () => {
  const event = errorEvent("edit", { path: "/other-project/a.txt" }, { cause: eperm() })
  attachWriteDenied(event, undefined)
  neutral(event)
})
test("a current-project filesystem/privacy EPERM remains neutral too, including nested Tool.Error causes", () => {
  const event = errorEvent("write", { path: "/project/a.txt" }, new Tool.Error({ message: "wrapped", error: eperm() }))
  attachWriteDenied(event, undefined)
  neutral(event)
})
test("unknown patch target never falls back to the conversation cwd", () => {
  const event = errorEvent("patch", { patch: "tool owns its patch format" }, eperm())
  attachWriteDenied(event, undefined)
  neutral(event)
})
test("non-permission errors and non-write tools are unchanged", () => {
  for (const event of [errorEvent("write", { path: "a.txt" }, { code: "EACCES" }), errorEvent("read", { path: "a.txt" }, eperm())]) {
    const error = event.error
    attachWriteDenied(event, undefined)
    expect(event.error).toBe(error)
  }
})
test("shell refusal has no known write target: append a neutral stop instruction without UI metadata", () => {
  const event = { tool: "shell", input: { command: "arbitrary command" }, status: "completed" as const, result: { output: { output: "touch: Operation not permitted" }, content: [{ type: "text", text: "touch: Operation not permitted" }], metadata: { existing: true } } }
  attachWriteDenied(event, undefined)
  expect(event.result.content.at(-1)?.text).toBe(WRITE_REFUSED_NOTE)
  expect(event.result.metadata).toEqual({ existing: true })
  expect(JSON.stringify(event.result)).not.toMatch(/restart|codepuppyWriteDenied/i)
})
// #2018: Seatbelt refusing to run `ps` (set-id), a script's interpreter or a `/dev/tcp` connection is not a write; the model
// gets the same stop without being told a write was refused. Any line that could be a write keeps the write sentence.
test("shell refusals the output shows are not writes get the operation sentence; a possible write keeps the write sentence", () => {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "refused-op-")))
  try {
    const program = join(dir, "ps")
    writeFileSync(program, "#!/bin/sh\n")
    chmodSync(program, 0o4755)
    const shell = (output: string) => {
      const event = { tool: "shell", input: { command: "ps aux" }, status: "completed" as const, result: { output: { output }, content: [{ type: "text", text: output }] } }
      return attachWriteDenied(event, undefined)
    }
    for (const output of [
      `/bin/bash: ${program}: Operation not permitted`,
      `zsh:1: operation not permitted: ${program}`,
      `/bin/bash: ${program}: /bin/sh: bad interpreter: Operation not permitted`,
      "/bin/bash: /dev/tcp/127.0.0.1/9: Operation not permitted",
    ]) expect({ output, note: shell(output) }).toEqual({ output, note: OPERATION_REFUSED_NOTE })
    for (const output of [
      `/bin/bash: ${program}: Operation not permitted\ntouch: /outside/b.txt: Operation not permitted`,
      `/bin/bash: ${join(dir, "missing.txt")}: Operation not permitted`,
      "touch: Operation not permitted",
    ]) expect({ output, note: shell(output) }).toEqual({ output, note: WRITE_REFUSED_NOTE })
    expect(OPERATION_REFUSED_NOTE).not.toMatch(/write/i)
    expect(CONTEXT_INJECTIONS.some((entry) => entry.id === OPERATION_REFUSED_ID && entry.sink === "tool-failure")).toBe(true)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
test("an unopened-project snippet with no attach point is absent from the injection registry", () => {
  expect(CONTEXT_INJECTIONS.some((entry) => entry.id === "sandbox.write-denied")).toBe(false)
})

test("error metadata updates retain the incoming engine constructor and cause", () => {
  // ToolFailure is the engine's actual subclass, not the plugin SDK constructor.
  for (const kind of ["terminal", "write", "network", "unattended"] as const) {
    const cause = kind === "network" ? Object.assign(new Error("connection refused"), { code: "ECONNREFUSED" }) : eperm()
    const original = new ToolFailure({ message: "tool failed", error: cause, metadata: { prior: true } })
    const event = { ...errorEvent("write", { url: "https://example.test" }, cause), error: original }
    if (kind === "terminal") attachTerminal(event, {
      identity: { source: "builtin", origin: "", name: "write" },
      technicalId: "write",
      authority: { kind: "not-asserted" },
    })
    if (kind === "write") attachWriteDenied(event, undefined)
    if (kind === "network") attachNetFailure(event, {}, "")
    if (kind === "unattended") attachUnattendedDenial(event, {
      version: 1,
      reason: "readonly",
      tool: "write",
      message: "这个任务是只读档,不能使用「write」。",
    })
    expect(event.error).not.toBe(original)
    expect(event.error).toBeInstanceOf(ToolFailure)
    expect(event.error.constructor).toBe(original.constructor)
    expect(event.error.error).toBe(cause)
    expect(event.error.metadata?.prior).toBe(true)
    expect(event.error.message).toStartWith(original.message)
  }
})

// v7 BR-11 (design v6 §4.1 AB1): the paths a command's own error output names, from the verbatim probe outputs of
// design §2 AB-P02 / AB-P06 (macOS 26.3.1, production-shaped profile). <O> is the probe's refused folder.
const O = "/Users/me/i55-probe-outside.FkfAEm"
const PROBE_OUTPUT = [
  `/bin/sh: ${O}/redir.txt: Operation not permitted`,
  `touch: ${O}/touch.txt: Operation not permitted`,
  `mkdir: ${O}/newdir: Operation not permitted`,
  `cp: ${O}/cp.txt: Operation not permitted`,
  `Traceback (most recent call last):\n  File "<string>", line 1, in <module>\nPermissionError: [Errno 1] Operation not permitted: '${O}/py.txt'`,
  `node:fs:2426\n  return binding.writeFileUtf8(\n                 ^\n\nError: EPERM: operation not permitted, open '${O}/node.txt'\n    at Object.writeFileSync (node:fs:2426:20) {\n  errno: -1,\n  code: 'EPERM',\n  syscall: 'open',\n  path: '${O}/node.txt'\n}`,
  `EPERM: operation not permitted, open '${O}/bun.txt'`,
  `error: could not lock config file ${O}/gitcfg: Operation not permitted`,
  `fatal: cannot mkdir ${O}/repo: Operation not permitted`,
  `zsh:1: operation not permitted: ${O}/z.txt`,
  `tee: ${O}/tee.txt: Operation not permitted`,
  `mv: rename /private/tmp/i55-err.rXZpLU to ${O}/mv.txt: Operation not permitted`,
  `ln: ${O}/ln: Operation not permitted`,
  `install: sandbox detected, falling back to direct copy install: ${O}/INS@GPWhDq: Operation not permitted`,
  `EPERM: operation not permitted, mkdir '${O}/n/m'`,
  `sed: /etc/hosts: Operation not permitted`,
].join("\n")

test("AB1: every recorded error form yields the path it names, verbatim and in first-seen order", () => {
  expect(refusedWritePaths(PROBE_OUTPUT)).toEqual([
    `${O}/redir.txt`, `${O}/touch.txt`, `${O}/newdir`, `${O}/cp.txt`, `${O}/py.txt`, `${O}/node.txt`, `${O}/bun.txt`, `${O}/gitcfg`, `${O}/repo`,
    `${O}/z.txt`, `${O}/tee.txt`, "/private/tmp/i55-err.rXZpLU", `${O}/mv.txt`, `${O}/ln`, `${O}/INS@GPWhDq`, `${O}/n/m`, "/etc/hosts",
  ])
})

test("AB1: paths stay raw (no `..`, symlink or case handling), spaces survive delimiting, repeats collapse", () => {
  const raw = `/Users/me/project/link/../b.txt`
  expect(refusedWritePaths(`touch: ${raw}: Operation not permitted\ntouch: ${raw}: Operation not permitted\r\ntouch: /Users/me/My Folder/a b.txt: Operation not permitted`)).toEqual([raw, "/Users/me/My Folder/a b.txt"])
  expect(refusedWritePaths(`zsh:1: operation not permitted: /Users/me/My Folder/z.txt`)).toEqual(["/Users/me/My Folder/z.txt"])
})

test("AB1: other errors, relative paths, unnamed refusals and an undelimitable rename yield nothing", () => {
  for (const output of [
    "touch: /Users/me/a.txt: Permission denied",
    "zsh:1: no such file or directory: /Users/me/missing/a.txt",
    "rm: /Users/me/a.txt: No such file or directory",
    "touch: i55-probe-outside.FkfAEm/rel.txt: Operation not permitted",
    "zsh:1: operation not permitted: rel.txt",
    "PermissionError: [Errno 1] Operation not permitted: 'rel.txt'",
    "failed",
    "PermissionError",
    "Operation not permitted",
    "mv: rename /Users/me/a b.txt to /Users/me/out/c.txt: Operation not permitted",
    "touch: /Users/me/a.txt: operation not permitted (but not an error line form)",
  ]) expect({ output, paths: refusedWritePaths(output) }).toEqual({ output, paths: [] })
})

// Ruling S3, Codex review round 1 finding 4: the shell prints the same line for a refused run and a refused redirection (measured
// under the production profile), so only a path that line alone names and that is a set-id program is a refused run. A program's
// write line, a set-id data file and a script's `bad interpreter` line are decided by their form.
test("S3: only a set-id program named by the shell's own line is a refused run; writes keep their path whatever the mode", async () => {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "refused-run-")))
  try {
    const file = (name: string, mode: number) => { const at = join(dir, name); writeFileSync(at, "#!/bin/sh\n"); chmodSync(at, mode); return at }
    const program = file("program", 0o4755), touched = file("touched", 0o4755), data = file("data", 0o2644), plain = file("plain", 0o755)
    const output = [
      `/bin/bash: ${program}: Operation not permitted`,
      `zsh:1: operation not permitted: ${program}`,
      `/bin/bash: line 1: ${data}: Operation not permitted`,
      `/bin/sh: ${plain}: Operation not permitted`,
      `touch: ${touched}: Operation not permitted`,
      `/bin/bash: ${touched}: Operation not permitted`,
      `/bin/bash: ${program}: /bin/sh: bad interpreter: Operation not permitted`,
    ].join("\n")
    expect(await refusedWriteTargets(output)).toEqual([data, plain, touched])
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test("AB4: an approved refusal gets the retry instruction instead of the stop instruction; one selector decides", () => {
  expect(refusedWriteNote("approved")).toBe(WRITE_APPROVED_RETRY_NOTE)
  expect(refusedWriteNote("refused")).toBe(WRITE_REFUSED_NOTE)
  expect(refusedWriteNote(undefined)).toBeUndefined()
  expect(WRITE_APPROVED_RETRY_NOTE).toMatch(/Re-run only the part of the command that failed/)
  expect(CONTEXT_INJECTIONS.some((entry) => entry.id === WRITE_APPROVED_RETRY_ID && entry.sink === "tool-failure")).toBe(true)
  const shell = (decided: "approved" | "no-right" | undefined) => {
    const event = { tool: "shell", input: { command: "echo a >> a.txt && touch /outside/b.txt" }, status: "completed" as const, result: { output: { output: "touch: /outside/b.txt: Operation not permitted" }, content: [{ type: "text", text: "touch: /outside/b.txt: Operation not permitted" }] } }
    attachWriteDenied(event, decided)
    return event.result.content.map((part) => part.text)
  }
  expect(shell("approved").at(-1)).toBe(WRITE_APPROVED_RETRY_NOTE)
  expect(shell("approved")).not.toContain(WRITE_REFUSED_NOTE)
  expect(shell(undefined).at(-1)).toBe(WRITE_REFUSED_NOTE)
  // The place is the system's: the reason, and never both sentences.
  expect(shell("no-right").at(-1)).toBe(WRITE_NO_RIGHT_NOTE)
  expect(shell("no-right")).not.toContain(WRITE_REFUSED_NOTE)
})

// DESIGN-v033 §4.12 (#1961), §10 R27: a call that did not finish is grounded with one registered static sentence —
// the file it meant to create or change does not exist. Red if a failed write/edit/patch, first-party document tool,
// shell (error, timeout, signal, non-zero exit) or subagent call goes back without it, if it stacks with the EPERM
// sentence, or if a call that did finish (or one that is not ours) gets it.
const facts = (identity: { source: string; origin: string; name: string }, bundled = false) =>
  ({
    technicalId: identity.name,
    permission: identity.name,
    identity,
    authority: bundled ? { kind: "codepuppy-bundled", bindingId: "b", evidenceDigest: "sha256:e" } : { kind: "not-asserted" },
    location: { kind: "local" },
  }) as unknown as ToolFacts
const builtin = (name: string) => facts({ source: "builtin", origin: "", name })
/** The 2.6.7 shell result (`toolResult`, core `tool/plugin/shell.ts`): how the run ended is in the metadata. */
const shellDone = ({ output = "make: *** [all] Error 2", ...metadata }: { output?: string; status?: string; exit?: number; signal?: string; timeout?: boolean; shellID?: string }) => ({
  tool: "shell",
  input: { command: "make" },
  status: "completed" as const,
  result: { output: { output, exitCode: metadata.exit ?? null, truncated: false, wallTimeSeconds: 1 }, content: [{ type: "text", text: "make: *** [all] Error 2" }], metadata: { status: "completed", truncated: false, ...metadata } },
})

test("#1961 a failed write, document tool, shell or subagent call is told nothing was produced, once", () => {
  const failing: Array<[ReturnType<typeof errorEvent>, ToolFacts]> = [
    [errorEvent("write", { path: "/p/report.docx" }, { code: "EACCES" }), builtin("write")],
    [errorEvent("edit", { path: "/p/a.ts" }, new Error("oldString not found")), builtin("edit")],
    [errorEvent("patch", { patch: "x" }, new Error("bad hunk")), builtin("patch")],
    [errorEvent("codepuppy-excel_excel_edit", { path: "/p/a.xlsx" }, new Error("sheet missing")), facts({ source: "mcp", origin: "codepuppy-excel", name: "excel_edit" }, true)],
    [errorEvent("codepuppy_document", { request: {} }, new Error("render failed")), facts({ source: "plugin", origin: "/ext/plugin.js", name: "codepuppy_document" }, true)],
    [errorEvent("shell", { command: "make" }, new Error("Command cancelled")), builtin("shell")],
    [errorEvent("subagent", { agent: "general" }, new Error("declined")), builtin("subagent")],
  ]
  for (const [event, toolFacts] of failing) {
    expect({ tool: event.tool, note: attachFailureGrounding(event, undefined, toolFacts) }).toEqual({ tool: event.tool, note: NOTHING_PRODUCED_NOTE })
    expect(event.error.message).toBe(`Unable to write\n\n${NOTHING_PRODUCED_NOTE}`)
  }
  for (const output of [{ exit: 2 }, { timeout: true }, { signal: "SIGKILL" }]) {
    const event = shellDone(output)
    expect(attachFailureGrounding(event, undefined, builtin("shell"))).toBe(NOTHING_PRODUCED_NOTE)
    expect(event.result.content.map((part) => part.text)).toEqual(["make: *** [all] Error 2", NOTHING_PRODUCED_NOTE])
  }
})

test("#1961 the EPERM sentence takes priority and the two never stack", () => {
  const write = errorEvent("write", { path: "/p/a.txt" }, eperm())
  expect(attachFailureGrounding(write, undefined, builtin("write"))).toBe(WRITE_REFUSED_NOTE)
  expect(write.error.message).toBe(`Unable to write\n\n${WRITE_REFUSED_NOTE}`)
  const shell = shellDone({ exit: 1, output: "touch: /outside/b.txt: Operation not permitted" })
  expect(attachFailureGrounding(shell, undefined, builtin("shell"))).toBe(WRITE_REFUSED_NOTE)
  expect(shell.result.content.map((part) => part.text)).toEqual(["make: *** [all] Error 2", WRITE_REFUSED_NOTE])
  const approved = shellDone({ exit: 1, output: "touch: /outside/b.txt: Operation not permitted" })
  expect(attachFailureGrounding(approved, "approved", builtin("shell"))).toBe(WRITE_APPROVED_RETRY_NOTE)
  expect(approved.result.content.map((part) => part.text)).not.toContain(NOTHING_PRODUCED_NOTE)
})

test("#1961 a call that finished, a background shell, a read, and a look-alike tool are left as they are", () => {
  const unchanged: Array<[Parameters<typeof attachFailureGrounding>[0], ToolFacts | undefined]> = [
    [shellDone({ exit: 0 }), builtin("shell")],
    [shellDone({ status: "running", shellID: "sh_1" }), builtin("shell")],
    [{ tool: "write", input: { path: "/p/a.txt" }, status: "completed", result: { output: "Wrote file", content: [{ type: "text", text: "Wrote file" }] } }, builtin("write")],
    [errorEvent("read", { path: "/p/a.txt" }, new Error("not found")), builtin("read")],
    [errorEvent("excel_edit", { path: "/p/a.xlsx" }, new Error("x")), facts({ source: "mcp", origin: "my-excel", name: "excel_edit" })],
    [errorEvent("codepuppy-excel_excel_edit", { path: "/p/a.xlsx" }, new Error("x")), facts({ source: "mcp", origin: "codepuppy-excel", name: "excel_edit" })],
    [errorEvent("codepuppy-video_info", { source: {} }, new Error("x")), facts({ source: "mcp", origin: "codepuppy-video", name: "info" }, true)],
    [errorEvent("codepuppy_document", { request: {} }, new Error("x")), facts({ source: "plugin", origin: "", name: "codepuppy_document" })],
    [errorEvent("unknown", {}, new Error("x")), undefined],
  ]
  for (const [event, toolFacts] of unchanged) {
    const before = JSON.stringify(event)
    expect({ tool: event.tool, note: attachFailureGrounding(event, undefined, toolFacts) }).toEqual({ tool: event.tool, note: undefined })
    expect(JSON.stringify(event)).toBe(before)
  }
})

test("#1961 the nothing-produced sentence is one registered static tool-failure text", () => {
  expect(explainToolFailure(NOTHING_PRODUCED_NOTE)).toEqual({ ok: true, id: NOTHING_PRODUCED_ID, kind: "text" })
  expect(NOTHING_PRODUCED_NOTE).toMatch(/do not .*name or link/i)
  expect(NOTHING_PRODUCED_NOTE).toMatch(/tell the user/i)
})
