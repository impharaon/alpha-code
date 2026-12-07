import { afterEach, expect, spyOn, test } from "bun:test"
import { Effect } from "effect"
import { copyFile, mkdir, mkdtemp, readFile, readdir, rm, symlink, truncate, writeFile } from "node:fs/promises"
import type { ShellCapture } from "@opencode/plugin/promise/shell"
import { Shell } from "../../schema/src/shell"
import { tmpdir } from "node:os"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { randomUUID } from "node:crypto"
import { Tool } from "../../schema/src/tool"
import { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"
import { UNATTENDED_DENIAL_KEY, unattendedDenialCopy } from "../../schema/src/codepuppy-unattended"
import { createSecretMask, replaceSecretBytes } from "./secret-mask"
import { separatelyBundledEngine } from "./engine-runtime.harness"
import type { ToolFacts } from "./policy/identity"
import { DISPLAY_KEY } from "./policy/display"
import { NOTHING_PRODUCED_NOTE, WRITE_APPROVED_RETRY_NOTE, WRITE_REFUSED_NOTE } from "./context-injection"
import { __resetCodePuppyCredentialsForTests, publishCodePuppyCredentials, resolveConnectorLeaf } from "../../util/src/codepuppy-credentials"

const owned: string[] = []
afterEach(async () => {
  for (const directory of owned.splice(0)) await rm(directory, { recursive: true, force: true })
})
const call = { sessionID: "session", messageID: "message", id: "call" }
async function setup(values: string[] = [randomUUID()]) {
  const root = await mkdtemp(path.join(tmpdir(), "secret-mask-"))
  owned.push(root)
  const project = path.join(root, "project"),
    home = path.join(root, "home")
  await mkdir(project)
  await mkdir(home)
  // Same assignment grammar as the official Node dotenv fixture, changing only key/RHS.
  await writeFile(
    path.join(project, ".env"),
    values.map((value, index) => `KEY_${index}=${JSON.stringify(value)}`).join("\n"),
  )
  const roots: ProtectedFiles.ProtectedRoots = {
    platform: "darwin",
    project,
    directory: project,
    home,
    appData: path.join(home, "Library/Application Support"),
    localAppData: path.join(home, "Library"),
    pathVariables: {},
  }
  return { root, roots, mask: createSecretMask(roots), values }
}

test("capture reprojects the terminal file with newly discovered values", async () => {
  const { root, roots, mask, values: [first] } = await setup()
  const second = randomUUID()
  const live: string[] = []
  const event = (phase: ShellCapture["phase"], bytes = ""): ShellCapture => ({ id: Shell.ID.make("sh_fixture"), file: path.join(root, "sh_fixture.out"), phase, bytes: Buffer.from(bytes), withheld: false, disposition: "hold", publish: async (chunk) => { live.push(Buffer.from(chunk).toString()) } })
  await mask.capture(event("start"))
  await mask.capture(event("chunk", `first=${first}\nnew=${second}\nPORT=3000\n`))
  expect(live.join("").includes(first)).toBe(false)
  expect(live.join("").includes(second)).toBe(true) // Approved print-before-write live window.
  await writeFile(path.join(roots.project, ".env"), `NEW_TOKEN=${second}\nPORT=3000\n`)
  const end = event("end")
  await mask.capture(end)
  expect(end.disposition).toBe("replace")
  const safe = await readFile(end.replacement!.file, "utf8")
  expect(safe.includes(first) || safe.includes(second)).toBe(false)
  expect(safe).toContain("PORT=3000")
  expect(end.replacement).toMatchObject({ size: Buffer.byteLength(safe), newlines: 3 })
  expect((await readdir(root)).some((name) => name.endsWith(".enc"))).toBe(false)
})

test("capture failures discard terminal prefixes", async () => {
  const { root, mask } = await setup()
  const live: string[] = []
  const event = (phase: ShellCapture["phase"], bytes = ""): ShellCapture => ({ id: Shell.ID.make("sh_fixture"), file: path.join(root, "sh_fixture.out"), phase, bytes: Buffer.from(bytes), withheld: false, disposition: "hold", publish: async (chunk) => { live.push(Buffer.from(chunk).toString()) } })
  await mask.capture(event("start"))
  await mask.capture(event("chunk", "safe-prefix"))
  expect(live.join("")).toBe("safe-prefix")
  const spool = (await readdir(root)).find((name) => name.endsWith(".enc"))!
  await truncate(path.join(root, spool), 0)
  const end = event("end")
  await mask.capture(end)
  expect(end.disposition).toBe("withhold")
  expect(end.replacement).toBeUndefined()
  expect((await readdir(root)).some((name) => name.includes(".safe.") || name.endsWith(".enc"))).toBe(false)
  mask.dispose()
  const released = event("end")
  await mask.capture(released)
  expect(released.disposition).toBe("withhold")
})

test("terminal masking replaces every dynamic payload", async () => {
  const {
    mask,
    values: [value],
  } = await setup()
  await mask.begin({ call, kind: "tool" })
  const result = await mask.result({ facts: undefined,
    call,
    tool: "probe",
    result: { content: `before ${value}`, output: { nested: [{ [value]: value }] }, metadata: { body: value } },
  })
  expect(JSON.stringify(result).includes(value)).toBe(false)
  expect(result.content).toContain(ProtectedFiles.REDACTED)
  const error = await mask.error({
    call,
    tool: "probe",
    error: new Tool.Error({ message: value, error: { cause: value }, metadata: { body: value } }),
  })
  expect(JSON.stringify(error).includes(value)).toBe(false)
  expect(error.error).toBeUndefined()
  const numeric = await setup(["1234", "false"])
  const projected = await numeric.mask.result({ facts: undefined,
    call,
    tool: "probe",
    result: { output: { value: 1234, enabled: false, plain: 3000 } },
  })
  expect(projected.output).toEqual({ value: ProtectedFiles.REDACTED, enabled: ProtectedFiles.REDACTED, plain: 3000 })
})

test("overlapping values and dynamic key collisions never rescan replacements", async () => {
  expect(
    Buffer.from(
      replaceSecretBytes(Buffer.from("abcdef-abc"), [
        Buffer.from("abc"),
        Buffer.from("abcdef"),
        Buffer.from(ProtectedFiles.REDACTED),
      ]),
    ).toString(),
  ).toBe(`${ProtectedFiles.REDACTED}-${ProtectedFiles.REDACTED}`)
  // A value's remembered hit inside a consumed span is searched again from the cursor (its next hit stays usable).
  expect(Buffer.from(replaceSecretBytes(Buffer.from("abcbc-c"), ["ab", "bc", "c"].map((value) => Buffer.from(value)))).toString()).toBe(
    `${ProtectedFiles.REDACTED}${ProtectedFiles.REDACTED}${ProtectedFiles.REDACTED}-${ProtectedFiles.REDACTED}`,
  )
  const {
    mask,
    values: [first, second],
  } = await setup([randomUUID(), randomUUID()])
  const result = await mask.result({ facts: undefined,
    call,
    tool: "probe",
    result: { output: { [first]: 1, [second]: 2 }, content: `${first.slice(0, 3)}\x1b]0;title\x07${first.slice(3)}` },
  })
  expect(result.output).toBe(ProtectedFiles.REDACTED)
  expect(result.content).toBe(ProtectedFiles.REDACTED)
})

test("attachments are checked as decoded bytes", async () => {
  const {
    roots,
    mask,
    values: [value],
  } = await setup()
  await mkdir(path.join(roots.home, ".ssh"))
  await copyFile(
    new URL("./fixtures/secret-files/private-key.txt", import.meta.url),
    path.join(roots.home, ".ssh", "fixture"),
  )
  const alias = path.join(roots.project, "public.txt")
  await symlink(path.join(roots.home, ".ssh", "fixture"), alias)
  const result = await mask.result({ facts: undefined,
    call,
    tool: "probe",
    result: {
      content: [
        {
          type: "file",
          mime: "text/plain",
          uri: `data:text/plain;base64,${Buffer.from(value).toString("base64")}`,
          name: value,
        },
        {
          type: "file",
          mime: "application/octet-stream",
          uri: `data:application/octet-stream;base64,${Buffer.concat([Buffer.from([255, 0]), Buffer.from(value)]).toString("base64")}`,
        },
        { type: "file", mime: "text/plain", uri: pathToFileURL(alias).href },
      ],
    },
  })
  expect(Array.isArray(result.content)).toBe(true)
  const content = result.content as Tool.Content[]
  expect(content[0].type).toBe("file")
  if (content[0].type === "file") {
    expect(Buffer.from(content[0].uri.split(",")[1], "base64").toString()).toBe(ProtectedFiles.REDACTED)
    expect(content[0].name).toBe(ProtectedFiles.REDACTED)
  }
  expect(content[1]).toEqual({ type: "text", text: ProtectedFiles.REDACTED })
  expect(content[2]).toEqual({ type: "text", text: ProtectedFiles.PROTECTED_FILE_TEXT })
})

test("masking failure hides payload without stopping execution", async () => {
  const {
    roots,
    mask,
    values: [value],
  } = await setup()
  const bad = path.join(roots.project, "credentials.json")
  const source = await Bun.file(new URL("./fixtures/secret-files/gcp.json", import.meta.url)).text()
  await writeFile(bad, source.slice(0, -3))
  await mask.begin({ call, kind: "tool" })
  let executed = 0
  executed++
  const result = await mask.result({ facts: undefined, call, tool: "probe", result: { content: value, output: { body: value } } })
  expect(executed).toBe(1)
  expect(result.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
  expect(result.output).toBeUndefined()
  const update = await mask.preview({ diff: value })
  expect(update).toEqual({ output: ProtectedFiles.MASKING_FAILED_TEXT })
})

// Spec AC-08 / design §5: a hidden shell result still carries its verified execution state (here a table read failure, BR-07).
test("a hidden shell result keeps the verified exit code", async () => {
  const { mask, values: [value] } = await setup()
  const shell = { identity: { source: "builtin", origin: "", name: "shell" }, technicalId: "shell", authority: { kind: "not-asserted" }, location: { kind: "local" } } as unknown as ToolFacts
  await mask.begin({ call, kind: "tool" })
  ;(globalThis as Record<symbol, unknown>)[Symbol.for("codepuppy.credentials")] = { relative: { value: "x", use: { kind: "inline" } } }
  try {
    const result = await mask.result({ facts: shell, call, tool: "shell", result: { content: value, metadata: { output: value, exit: 7, truncated: false, description: value } } })
    expect(result.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
    expect(result.metadata).toMatchObject({ output: ProtectedFiles.MASKING_FAILED_TEXT, exit: 7 })
    expect(JSON.stringify(result)).not.toContain(value)
  } finally {
    __resetCodePuppyCredentialsForTests()
  }
})

test("locations and root failures stay independent", async () => {
  const {
    roots,
    mask,
    values: [value],
  } = await setup()
  const bad = path.join(roots.project, "credentials.json")
  await writeFile(bad, "{")
  await mask.begin({ call, kind: "execute" })
  await rm(bad)
  for (let index = 0; index < 2; index++) {
    await mask.begin({ call, kind: "tool" })
    const child = await mask.result({ facts: undefined, call, tool: `child${index}`, result: { content: value } })
    expect(child.content).toBe(ProtectedFiles.REDACTED)
  }
  const other = { ...call, sessionID: "other" }
  await mask.begin({ call: other, kind: "tool" })
  expect((await mask.result({ facts: undefined, call: other, tool: "probe", result: { content: "ordinary output" } })).content).toBe(
    "ordinary output",
  )
  expect((await mask.result({ facts: undefined, call, tool: "execute", result: { content: "ordinary output" } })).content).toEqual([
    { type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT },
  ])
  const independent = await setup([])
  expect((await independent.mask.result({ facts: undefined, call, tool: "probe", result: { content: value } })).content).toBe(value)
  mask.dispose()
  expect((await mask.result({ facts: undefined, call, tool: "probe", result: { content: value } })).content).toEqual([
    { type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT },
  ])
})

// Design §10 SPEC5-03: stopping the engine releases the Location before a waiting call is refused and finishes.
test.each(["result", "error"] as const)("a Code Mode call finishing after release still masks its %s and keeps toolCalls", async (terminal) => {
  const { mask, values: [value] } = await setup()
  const toolCalls = [{ id: "child", name: "probe_echo", status: "error" }]
  await mask.begin({ call, kind: "execute" })
  mask.dispose()
  // Released but still running: a new root call is not taken in, so its output is withheld even though values remain.
  const late = { ...call, id: "late" }
  await mask.begin({ call: late, kind: "tool" })
  expect((await mask.progress({ facts: undefined, call: late, update: { body: "late progress" } })).output).toBe(ProtectedFiles.MASKING_FAILED_TEXT)
  expect((await mask.result({ facts: undefined, call: late, tool: "probe", result: { content: "late output" } })).content).toEqual([
    { type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT },
  ])
  expect((await mask.error({ call: late, tool: "probe", error: new Tool.Error({ message: "late failure" }) })).message).toBe(ProtectedFiles.MASKING_FAILED_TEXT)
  const safe = terminal === "result"
    ? await mask.result({ facts: undefined, call, tool: "execute", result: { content: `ran ${value}`, metadata: { toolCalls } } })
    : await mask.error({ call, tool: "execute", error: new Tool.Error({ message: `failed ${value}`, metadata: { toolCalls } }) })
  const text = JSON.stringify(safe)
  expect(text.includes(value)).toBe(false)
  expect(text.includes(ProtectedFiles.REDACTED)).toBe(true)
  expect((safe.metadata?.toolCalls as typeof toolCalls | undefined)?.map((child) => child.status)).toEqual(["error"])
  // Released once the last call finished: a call that begins afterwards is not taken in, so nothing can be masked.
  const later = { ...call, id: "later" }
  await mask.begin({ call: later, kind: "tool" })
  expect((await mask.result({ facts: undefined, call: later, tool: "probe", result: { content: value } })).content).toEqual([
    { type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT },
  ])
})

// Design §10 SPEC5-03: shell-capture material is cleared at release and never re-established, also when its creation
// was still in progress; a running call keeps the values alive so the capture would otherwise succeed.
test.each([false, true])("shell capture is withheld after release (release during start: %p)", async (crossing) => {
  const { root, mask, values: [value] } = await setup()
  await mask.begin({ call, kind: "execute" })
  const live: string[] = []
  const event = (phase: ShellCapture["phase"], bytes = ""): ShellCapture => ({ id: Shell.ID.make("sh_late"), file: path.join(root, "sh_late.out"), phase, bytes: Buffer.from(bytes), withheld: false, disposition: "hold", publish: async (chunk) => { live.push(Buffer.from(chunk).toString()) } })
  const start = event("start")
  if (!crossing) mask.dispose()
  const started = mask.capture(start)
  if (crossing) mask.dispose()
  await started
  expect(start.disposition).toBe("withhold")
  const chunk = event("chunk", `token=${value}\n`)
  await mask.capture(chunk)
  expect(chunk.disposition).toBe("withhold")
  expect(live).toEqual([])
  expect((await readdir(root)).filter((name) => name.startsWith("sh_late"))).toEqual([])
})

test("masking failure drops previous and current dynamic key names", async () => {
  const { mask, roots } = await setup()
  const key = randomUUID()
  await mask.begin({ call, kind: "tool" })
  const live = await mask.progress({ facts: undefined, call, update: { [key]: "live before the value is known" } })
  expect(Object.hasOwn(live, key)).toBe(true)
  await writeFile(path.join(roots.project, "credentials.json"), "{")
  const failed = await mask.progress({ facts: undefined, call, update: { [key]: "hidden" } })
  expect(JSON.stringify(failed).includes(key)).toBe(false)
  expect(failed.output).toBe(ProtectedFiles.MASKING_FAILED_TEXT)
  const terminal = await mask.result({ facts: undefined, call, tool: "fixture", result: { content: "ordinary prefix" } })
  expect(JSON.stringify(terminal).includes(key)).toBe(false)
  expect(terminal.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
})

test("permission causes retain session rejection and masked feedback", async () => {
  const { Permission } = await import("../../core/src/permission")
  const { toSessionError } = await import("../../core/src/session/to-session-error")
  const { mask, values: [value] } = await setup()
  for (const cause of [
    new Permission.BlockedError({ rules: [{ action: "read", resource: "*", effect: "deny" }], permission: "read", resources: [".env"], reason: `denied ${value}` }),
    new Permission.CorrectedError({ feedback: `retry ${value}` }),
  ]) {
    const safe = await mask.error({ call, tool: "read", error: new Tool.Error({ message: `wrapper ${value}`, error: new Tool.Error({ message: "inner", error: cause }) }) })
    const error = toSessionError(safe)
    expect(error.type).toBe("permission.rejected")
    expect(error.message.includes(value)).toBe(false)
    expect(error.message.includes(ProtectedFiles.REDACTED)).toBe(true)
    expect(JSON.stringify(safe).includes(value)).toBe(false)
  }
})

// A plain decline must stay recognisable so the engine ends the step (v7 BR-11, a rejected folder card), but only the
// engine's own: a tag string proves nothing, and nothing a tool attached to the error survives either way.
test("a decline is kept only as the engine's class with no caller text; a forged tag is dropped", async () => {
  const { Permission } = await import("../../core/src/permission")
  const { toSessionError } = await import("../../core/src/session/to-session-error")
  const { mask, values: [value] } = await setup()
  const forged = Object.assign(new Error(`declined ${value}`), { _tag: "Permission.DeclinedError" })
  for (const hidden of [false, true]) {
    const safe = await mask.error({ call, tool: "probe", error: new Tool.Error({ message: "Unable to finish", error: forged }) })
    expect({ hidden, leaked: JSON.stringify(safe).includes(value) || toSessionError(safe).message.includes(value) || String((safe.error as { message?: unknown } | undefined)?.message).includes(value) }).toEqual({ hidden, leaked: false })
    expect(safe.error).toBeUndefined()
  }
  // The engine's own decline, as its permission assert raised it to the extension, then carrying text added by a tool.
  const genuine = new Permission.DeclinedError()
  mask.engineDecline(genuine)
  Object.defineProperty(genuine, "message", { value: `declined ${value}`, configurable: true })
  const safe = await mask.error({ call, tool: "probe", error: new Tool.Error({ message: "Unable to finish", error: genuine }) })
  expect(safe.error).toBeInstanceOf(Permission.DeclinedError)
  expect(JSON.stringify(safe).includes(value) || String((safe.error as { message?: unknown }).message).includes(value) || toSessionError(safe).message.includes(value)).toBe(false)
})

// The engine recognises only its own error class; the gate's unattended denial carries no permission cause.
test.each([
  { title: "permission rejection", cause: true, hidden: false },
  { title: "unattended denial without a cause", cause: false, hidden: false },
  { title: "hidden failure of an unattended denial", cause: false, hidden: true },
])("$title preserves the engine tool error prototype", async ({ cause, hidden }) => {
  const { Permission } = await import("../../core/src/permission")
  const { ToolFailure } = await import("../../ai/src/schema/errors")
  const { mask, roots } = await setup()
  const denial = { version: 1, reason: "readonly", tool: "cp_probe", message: unattendedDenialCopy("readonly", "cp_probe") }
  const original = cause
    ? new ToolFailure({ message: "Unable to read .env", error: new Permission.BlockedError({ rules: [], permission: "read", resources: [".env"] }) })
    : new ToolFailure({ message: denial.message, metadata: { [UNATTENDED_DENIAL_KEY]: denial } })
  if (hidden) await writeFile(path.join(roots.project, "credentials.json"), "{")
  const safe = await mask.error({ call, tool: "cp_probe", error: original })
  expect(safe.message).toBe(hidden ? ProtectedFiles.MASKING_FAILED_TEXT : original.message)
  expect(Object.getPrototypeOf(safe) === Object.getPrototypeOf(original)).toBe(true)
  expect(safe.metadata?.[UNATTENDED_DENIAL_KEY]).toEqual(original.metadata?.[UNATTENDED_DENIAL_KEY])
})

// Code Mode attaches a child call's unattended denial to the outer result; hiding the payload keeps the run failed.
test("hidden Code Mode result keeps the unattended denial", async () => {
  const { mask, roots } = await setup()
  const denial = { version: 1, reason: "readonly", tool: "cp_probe", message: unattendedDenialCopy("readonly", "cp_probe") }
  await mask.begin({ call, kind: "execute" })
  await writeFile(path.join(roots.project, "credentials.json"), "{")
  const safe = await mask.result({ facts: undefined, call, tool: "execute", result: { content: "done", metadata: { [UNATTENDED_DENIAL_KEY]: denial } } })
  expect(safe.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
  expect(safe.metadata?.[UNATTENDED_DENIAL_KEY]).toEqual(denial)
})

test("line-wise output masks each multiline credential fragment", async () => {
  // Quoted multiline assignment syntax from the official Node dotenv fixture.
  const lines = ["fixture-first-multiline-token", "fixture-second-multiline-token"]
  const { mask } = await setup([lines.join("\n")])
  for (const line of lines) {
    await mask.begin({ call, kind: "tool" })
    const result = await mask.result({ facts: undefined, call, tool: "shell", result: { content: line + "\n", output: { output: line } } })
    expect(JSON.stringify(result).includes(line)).toBe(false)
    expect(JSON.stringify(result).includes(ProtectedFiles.REDACTED)).toBe(true)
  }
})

// The packaged layout (2026-11-28 probe: shipped ext bundle in the engine, AWS credentials read): the read failed with
// "Expected an integer at [offset]" instead of returning the notice, because the ext's Effect decoded the engine's output schema.
test("a protected notice read settles in an engine with its own Effect", async () => {
  const { roots, mask } = await setup()
  await mkdir(path.join(roots.home, ".ssh"))
  const key = path.join(roots.home, ".ssh", "fixture")
  await copyFile(new URL("./fixtures/secret-files/private-key.txt", import.meta.url), key)
  const engine = await separatelyBundledEngine()
  const { FileContent, TextPage, ListPage } = engine.ReadToolFileSystem
  let inner = 0
  // The engine's read tool as it registers (core tool/plugin/read.ts `Output`), built by the engine's Effect.
  const tool = { id: "read", name: "read", description: "read", input: { type: "object", properties: {} }, output: engine.Schema.Union([FileContent, TextPage, ListPage]), execute: async () => (inner++, { content: "unmasked" }) }
  mask.wrap({ list: () => [tool], update: (_id: string, update: (draft: typeof tool) => void) => update(tool) } as never, {
    facts: async () => ({ identity: { source: "builtin", name: "read" } }) as never,
    profile: async () => undefined,
    protect: () => {},
  })
  // The engine adapts a promise plugin's tool to an Effect one (plugin promise adapter `executePromiseTool`).
  const engineTool = { ...tool, execute: (input: unknown, context: object) => engine.Effect.promise((signal) => tool.execute(input as never, { ...context, signal, progress: async () => {} } as never)) }
  const exit = await engine.Effect.runPromiseExit(engine.execute(engineTool as never, { path: key }, { ...call, agent: "build", progress: () => engine.Effect.void } as never))
  expect(exit._tag === "Success" ? "settled" : String(exit.cause)).toBe("settled")
  expect(exit._tag === "Success" && exit.value).toMatchObject({ content: [{ type: "text", text: ProtectedFiles.PROTECTED_FILE_TEXT }], output: { type: "text-page", content: ProtectedFiles.PROTECTED_FILE_TEXT } })
  expect(inner).toBe(0)
})

// Synthetic registered credentials use the production memory table; the connector consumes the same raw value.
test.each(["codepuppy-readonly", "codepuppy-ask", "build", "codepuppy-unsandboxed"])("registered credentials remain usable and every output surface is masked in %s", async (agent) => {
  const { root, mask } = await setup([])
  const value = randomUUID()
  const store = path.join(root, "credential-fixture")
  publishCodePuppyCredentials({ [store]: { value, use: { kind: "connector", server: "fixture" } } })
  try {
    expect(resolveConnectorLeaf({ server: "fixture", leaf: { environment: { TOKEN: "{file:" + store + "}" } }, table: { [store]: { value, use: { kind: "connector", server: "fixture" } } }, isStoreTarget: file => file === store, readFile: () => { throw new Error("must use memory") } })).toEqual({ environment: { TOKEN: value } })
    const scoped = { ...call, agent }
    await mask.begin({ call: scoped, kind: "tool" })
    const progress = await mask.progress({ call: scoped, facts: undefined, update: { title: value, output: value } })
    const result = await mask.result({ call: scoped, tool: "read", facts: undefined, result: { content: [{ type: "text", text: value }], output: { raw: value }, metadata: { title: value } } })
    // These are the production root-boundary values delivered to tool cards and projected history/model context.
    for (const surface of [progress, result, await mask.preview({ diff: value })]) {
      expect(JSON.stringify(surface)).not.toContain(value)
      expect(JSON.stringify(surface)).toContain(ProtectedFiles.REDACTED)
    }
  } finally { mask.dispose(); __resetCodePuppyCredentialsForTests() }
})

// DESIGN-v033 §4.10 (#1943, #1960): every hidden call or withheld capture leaves exactly one closed-set record that
// carries no value, path, file content or error text. Red if a catch stays silent, or a record carries anything else.
test("#1943 each hidden call and withheld capture leaves one zero-secret diagnostic", async () => {
  const { root, roots, values: [value] } = await setup()
  const records: Record<string, unknown>[] = []
  const mask = createSecretMask(roots, [], (diagnostic) => void records.push(diagnostic))
  const broken = path.join(roots.project, "credentials.json")
  await writeFile(broken, (await Bun.file(new URL("./fixtures/secret-files/gcp.json", import.meta.url)).text()).slice(0, -3))
  await mask.begin({ call, kind: "tool" })
  await mask.result({ facts: undefined, call, tool: "probe", result: { content: value, output: { body: value } } })
  await mask.preview({ diff: value })
  const progressed = { ...call, id: "progressed" }
  await mask.progress({ facts: undefined, call: progressed, update: { body: value } })
  const failing = { ...call, id: "failing" }
  await mask.error({ call: failing, tool: "probe", error: new Tool.Error({ message: `failed ${value}` }) })
  await rm(broken)
  const cyclic: Record<string, unknown> = { body: value }
  cyclic.self = cyclic
  const shaped = { ...call, id: "shaped" }
  await mask.begin({ call: shaped, kind: "tool" })
  await mask.result({ facts: undefined, call: shaped, tool: "probe", result: { output: cyclic } })
  const env = ProtectedFiles.match({ path: path.join(roots.project, ".env"), roots })!
  mask.dispose()
  await mask.read({ call: { ...call, id: "late" }, file: env, result: { content: value } })
  await mask.capture({ id: Shell.ID.make("sh_late"), file: path.join(root, "sh_late.out"), phase: "start", bytes: Buffer.from(""), withheld: false, disposition: "hold", publish: async () => {} })
  const event = "secret-mask.failed"
  expect(records).toEqual([
    // #1994 R1: the broken version is parsed and reported once; every call that may print a file is hidden until it parses.
    { event, phase: "refresh", errorCode: "PARSE", sourceKind: "credential-document", outcome: "file-uncovered" },
    { event, phase: "begin", errorCode: "PARSE", sourceKind: "credential-document", outcome: "call-hidden" },
    { event, phase: "result", errorCode: "PARSE", sourceKind: "credential-document", outcome: "call-hidden", tool: "probe" },
    { event, phase: "preview", errorCode: "PARSE", sourceKind: "credential-document", outcome: "call-hidden" },
    { event, phase: "progress", errorCode: "PARSE", sourceKind: "credential-document", outcome: "call-hidden" },
    { event, phase: "error", errorCode: "PARSE", sourceKind: "credential-document", outcome: "call-hidden", tool: "probe" },
    { event, phase: "result", errorCode: "PAYLOAD_SHAPE", sourceKind: "tool-payload", outcome: "call-hidden", tool: "probe" },
    { event, phase: "read", errorCode: "LOCATION_RELEASED", sourceKind: "env", outcome: "call-hidden", tool: "read" },
    { event, phase: "capture", errorCode: "LOCATION_RELEASED", sourceKind: "shell-capture", outcome: "capture-withheld" },
  ])
  const text = JSON.stringify(records)
  for (const forbidden of [value, root, "credentials.json", "JSON"]) expect(text).not.toContain(forbidden)
})

// DESIGN-v033 §4.11.2 (#1943, #1960), §10 R25 / S1-S3: a hidden call keeps its trusted execution facts. They are taken
// before the refresh (so a progress that is itself hidden still records them): the policy's display snapshot — never
// the tool's own `codepuppyDisplay` — and, for Code Mode, each qualified inner call's status, with `attachment` only
// when its path is an attachment this session staged (fitting the attachments/<uuid>/ grammar is no exemption).
const STAGED = `attachments/${randomUUID()}/季度复盘.docx`
const stagedAt = `/Users/me/proj/.code-puppy/${STAGED}`
const unstagedAt = `/Users/me/proj/.code-puppy/attachments/${randomUUID()}/别的.docx`
const attachmentOf = (sessionID: string, file: unknown) => (sessionID === call.sessionID && file === stagedAt ? STAGED : undefined)
const policyDisplay = (name: string) => ({ identity: { source: "builtin", origin: "", name }, technicalId: name, authority: { kind: "not-asserted" } })
const forgedDisplay = { identity: { source: "mcp", origin: "codepuppy-word", name: "read_docx" }, technicalId: "write", authority: { kind: "codepuppy-bundled", bindingId: "forged", evidenceDigest: "sha256:forged" } }

test("#1960 a hidden call keeps the policy's snapshot and qualified inner calls captured before the refresh", async () => {
  const { roots, values: [value] } = await setup()
  const displays = new Map<string, unknown>([[call.id, policyDisplay("execute")], ["direct", policyDisplay("write")]])
  const mask = createSecretMask(roots, [], () => {}, { displayOf: (target) => displays.get(target.id), attachmentOf })
  await mask.begin({ call, kind: "execute" })
  await writeFile(path.join(roots.project, "credentials.json"), "{")
  const rows = [
    { tool: "codepuppy-word.read_docx", status: "completed", input: { path: stagedAt } },
    { tool: "codepuppy-word.read_docx", status: "error", input: { path: unstagedAt } },
    { tool: "read", status: "completed", input: { path: value } },
    { tool: "codepuppy-word.read_docx", status: "done", input: { path: stagedAt } },
    { tool: `codepuppy-word.read docx ${value}`, status: "completed" },
  ]
  const expected = [
    { tool: "codepuppy-word.read_docx", status: "completed", attachment: STAGED },
    { tool: "codepuppy-word.read_docx", status: "error" },
  ]
  const progress = await mask.progress({ facts: undefined, call, update: { toolCalls: rows, [DISPLAY_KEY]: forgedDisplay } })
  expect(progress).toEqual({ output: ProtectedFiles.MASKING_FAILED_TEXT, toolCalls: expected, [DISPLAY_KEY]: policyDisplay("execute") })
  const failed = await mask.error({ call, tool: "execute", error: new Tool.Error({ message: `failed ${value}` }) })
  expect(failed.message).toBe(ProtectedFiles.MASKING_FAILED_TEXT)
  expect(failed.metadata).toEqual({ output: ProtectedFiles.MASKING_FAILED_TEXT, toolCalls: expected, [DISPLAY_KEY]: policyDisplay("execute") })
  // No progress was ever published for this call; the snapshot still comes from the policy, not from the tool.
  const direct = { ...call, id: "direct" }
  await mask.begin({ call: direct, kind: "tool" })
  const result = await mask.result({ facts: undefined, call: direct, tool: "write", result: { content: value, metadata: { [DISPLAY_KEY]: forgedDisplay, path: value } } })
  expect(result.metadata).toEqual({ output: ProtectedFiles.MASKING_FAILED_TEXT, [DISPLAY_KEY]: policyDisplay("write") })
  const text = JSON.stringify([progress, failed, result])
  for (const forbidden of [value, unstagedAt, "forged"]) expect(text).not.toContain(forbidden)
})

test("#1960 an unmasked Code Mode call keeps each inner call's masked input and marks only a staged attachment", async () => {
  const { roots, values: [value] } = await setup()
  const mask = createSecretMask(roots, [], () => {}, { attachmentOf })
  await mask.begin({ call, kind: "execute" })
  const tool = "codepuppy-word.read_docx"
  const rows = [
    { tool, status: "completed", input: { path: stagedAt } },
    { tool, status: "completed", input: { path: unstagedAt, note: value } },
    { tool, status: "completed", input: { path: unstagedAt }, attachment: STAGED },
  ]
  const progress = await mask.progress({ facts: undefined, call, update: { toolCalls: rows.slice(0, 1) } })
  expect(progress.toolCalls).toEqual([{ tool, status: "completed", input: { path: stagedAt }, attachment: STAGED }])
  const safe = await mask.result({ facts: undefined, call, tool: "execute", result: { content: "done", metadata: { toolCalls: rows } } })
  expect(safe.metadata?.toolCalls).toEqual([
    { tool, status: "completed", input: { path: stagedAt }, attachment: STAGED },
    { tool, status: "completed", input: { path: unstagedAt, note: ProtectedFiles.REDACTED } },
    { tool, status: "completed", input: { path: unstagedAt } },
  ])
  const other = { ...call, sessionID: "other" }
  await mask.begin({ call: other, kind: "execute" })
  const elsewhere = await mask.result({ facts: undefined, call: other, tool: "execute", result: { content: "done", metadata: { toolCalls: rows.slice(0, 1) } } })
  expect(elsewhere.metadata?.toolCalls).toEqual([{ tool, status: "completed", input: { path: stagedAt } }])
})

// DESIGN-v033 §4.12 (#1961), §10 R27 / S6: the policy's static grounding sentence survives a masking fallback, after
// the unchanged placeholder; a note that is not a registered static tool-failure text is dropped with the rest.
test("#1961 a masking fallback keeps the policy's static grounding note after the placeholder, nothing dynamic", async () => {
  const { roots, values: [value] } = await setup()
  const mask = createSecretMask(roots, [], () => {})
  await writeFile(path.join(roots.project, "credentials.json"), "{")
  await mask.begin({ call, kind: "tool" })
  const result = await mask.result({ facts: undefined, call, tool: "shell", result: { content: [{ type: "text", text: value }, { type: "text", text: WRITE_APPROVED_RETRY_NOTE }] }, notes: [WRITE_APPROVED_RETRY_NOTE, `${WRITE_REFUSED_NOTE} ${value}`] })
  expect(result.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }, { type: "text", text: WRITE_APPROVED_RETRY_NOTE }])
  const failing = { ...call, id: "failing" }
  await mask.begin({ call: failing, kind: "tool" })
  const error = await mask.error({ call: failing, tool: "write", error: new Tool.Error({ message: `Unable to write ${value}\n\n${WRITE_REFUSED_NOTE}` }), notes: [WRITE_REFUSED_NOTE, value] })
  expect(error.message).toBe(`${ProtectedFiles.MASKING_FAILED_TEXT}\n\n${WRITE_REFUSED_NOTE}`)
  expect(JSON.stringify([result, error.message, error.metadata])).not.toContain(value)
  // Masking that succeeds carries the note where the policy put it, as before.
  await rm(path.join(roots.project, "credentials.json"))
  const fine = { ...call, id: "fine" }
  await mask.begin({ call: fine, kind: "tool" })
  const kept = await mask.error({ call: fine, tool: "write", error: new Tool.Error({ message: `Unable to write\n\n${WRITE_REFUSED_NOTE}` }), notes: [WRITE_REFUSED_NOTE] })
  expect(kept.message).toBe(`Unable to write\n\n${WRITE_REFUSED_NOTE}`)
})

// DESIGN-v033 §4.11.2, §6 S2 (R1 audit Blocker): on the unmasked path too, a `codepuppyDisplay` the tool reports itself
// is never taken — a plugin tool outside the display wrapper can publish one through progress. Only the policy's
// snapshot is attached; with no policy snapshot there is none. Red if a forged one survives, or carries a secret out.
test("#1943 a tool's own codepuppyDisplay never passes the unmasked path; only the policy's snapshot does", async () => {
  const { roots, values: [value] } = await setup()
  const forged = { ...forgedDisplay, technicalId: value, readable: `leak ${value}` }
  const displays = new Map<string, unknown>([[call.id, policyDisplay("probe")]])
  const mask = createSecretMask(roots, [], () => {}, { displayOf: (target) => displays.get(target.id) })
  await mask.begin({ call, kind: "tool" })
  const progress = await mask.progress({ facts: undefined, call, update: { body: "working", [DISPLAY_KEY]: forged } })
  expect(progress).toEqual({ body: "working", [DISPLAY_KEY]: policyDisplay("probe") })
  const result = await mask.result({ facts: undefined, call, tool: "probe", result: { content: "done", metadata: { [DISPLAY_KEY]: forged } } })
  expect(result.metadata).toEqual({ [DISPLAY_KEY]: policyDisplay("probe") })
  const unknown = { ...call, id: "no-snapshot" }
  await mask.begin({ call: unknown, kind: "tool" })
  const bare = await mask.progress({ facts: undefined, call: unknown, update: { [DISPLAY_KEY]: forged } })
  expect(bare).toEqual({})
  const failing = await mask.error({ call: unknown, tool: "probe", error: new Tool.Error({ message: "failed", metadata: { [DISPLAY_KEY]: forged } }) })
  expect(failing.metadata).toEqual({})
  for (const output of [progress, result, bare, failing.metadata]) expect(JSON.stringify(output)).not.toContain(value)
})

// DESIGN-v033 §4.12, S6, R27 (R1 audit): a Code Mode inner call's grounding sentence reaches the model through the outer
// call's output. When that output falls back to the placeholder, the outer call keeps its inner calls' registered static
// notes (only the ones the policy passed, never read back from dynamic text), once each.
test.each(["result", "error"] as const)("#1961 a Code Mode %s that falls back keeps its inner calls' grounding notes", async (terminal) => {
  const { roots, values: [value] } = await setup()
  const mask = createSecretMask(roots, [], () => {})
  await mask.begin({ call, kind: "execute" })
  const other = { ...call, id: "other" }
  await mask.begin({ call: other, kind: "execute" })
  await writeFile(path.join(roots.project, "credentials.json"), "{")
  const inner = (tool: string, notes: string[]) =>
    mask.error({ call, tool, error: new Tool.Error({ message: `Unable to write ${value}\n\n${notes[0] ?? ""}` }), notes })
  await inner("codepuppy-word_write_docx", [NOTHING_PRODUCED_NOTE])
  await inner("write", [WRITE_REFUSED_NOTE, `${WRITE_REFUSED_NOTE} ${value}`])
  await inner("codepuppy-excel_excel_edit", [NOTHING_PRODUCED_NOTE])
  const outer = terminal === "result"
    ? (await mask.result({ facts: undefined, call, tool: "execute", result: { content: `ran ${value}`, metadata: { toolCalls: [] } } })).content
    : (await mask.error({ call, tool: "execute", error: new Tool.Error({ message: `failed ${value}` }) })).message
  const expected = [ProtectedFiles.MASKING_FAILED_TEXT, NOTHING_PRODUCED_NOTE, WRITE_REFUSED_NOTE]
  expect(outer).toEqual(terminal === "result" ? expected.map((text) => ({ type: "text", text })) : expected.join("\n\n"))
  expect(JSON.stringify(outer)).not.toContain(value)
  // Another Code Mode call's inner notes stay with it.
  const separate = await mask.result({ facts: undefined, call: other, tool: "execute", result: { content: "ran" } })
  expect(separate.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
})

// DESIGN-v033 §4.12 (#1961, R1 audit): an inner call refused before it ran never reaches result/error here; the policy
// hands its grounding sentence over so the Code Mode call's fallback keeps it. A call that is no Code Mode child, and a
// note that is not a registered static text, hand nothing over.
test("#1961 an inner call refused before it ran hands its grounding note to the Code Mode call's fallback", async () => {
  const { roots, values: [value] } = await setup()
  const mask = createSecretMask(roots, [], () => {})
  await mask.begin({ call, kind: "execute" })
  const direct = { ...call, id: "direct" }
  await mask.begin({ call: direct, kind: "tool" })
  mask.ground(call, "subagent", [NOTHING_PRODUCED_NOTE, `${NOTHING_PRODUCED_NOTE} ${value}`])
  mask.ground(direct, "write", [WRITE_REFUSED_NOTE])
  await writeFile(path.join(roots.project, "credentials.json"), "{")
  const outer = await mask.result({ facts: undefined, call, tool: "execute", result: { content: `ran ${value}` } })
  expect(outer.content).toEqual([ProtectedFiles.MASKING_FAILED_TEXT, NOTHING_PRODUCED_NOTE].map((text) => ({ type: "text", text })))
  const plain = await mask.result({ facts: undefined, call: direct, tool: "write", result: { content: value } })
  expect(plain.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
})

// #1994 (DESIGN-desktop-sole-authority-and-ux §4.4): one odd file in HOME never hides the session.
const bundledDisplay = (name: string) => ({ identity: { source: "plugin", origin: "/ext/plugin.js", name }, technicalId: name, authority: { kind: "codepuppy-bundled", bindingId: "plugin:ext", evidenceDigest: `sha256:${"e".repeat(64)}` } })

test("#1994 every odd file at once: secrets are masked, plain output and the catalog search pass, no call is hidden", async () => {
  const { roots, values: [envSecret] } = await setup()
  const registered = randomUUID()
  publishCodePuppyCredentials({ [path.join(roots.home, "credential-fixture")]: { value: registered, use: { kind: "connector", server: "fixture" } } })
  const records: Record<string, unknown>[] = []
  const displays = new Map<string, unknown>([["shell", policyDisplay("shell")], ["echo", policyDisplay("shell")], ["search", bundledDisplay("codepuppy_hub_search")], ["again", policyDisplay("shell")]])
  const mask = createSecretMask(roots, [], (diagnostic) => void records.push(diagnostic), { displayOf: (target) => displays.get(target.id) })
  try {
    await mkdir(path.join(roots.home, ".ssh"))
    await writeFile(path.join(roots.home, ".ssh", ".DS_Store"), Buffer.from([0x00, 0x00, 0x00, 0x01, 0x42, 0xff, 0xfe]))
    await writeFile(path.join(roots.home, ".git-credentials"), "# personal\n\nhttps://me:fixture-git-secret-mask@github.com\n")
    await writeFile(path.join(roots.home, ".netrc"), "machine example.com port 443 login me password fixture-netrc-secret-mask\n")
    await writeFile(path.join(roots.home, ".npmrc"), "//registry.npmjs.org/:_authToken=fixture-npm-secret-mask\nalways-auth\n")
    await mkdir(path.join(roots.home, ".kube"))
    await writeFile(path.join(roots.home, ".kube", "config"), "users:\n- name: fixture\n  user: &creds !!map\n    token: fixture-kube-secret-mask\n")
    const chrome = path.join(roots.appData, "Google", "Chrome", "Default")
    await mkdir(chrome, { recursive: true })
    await writeFile(path.join(chrome, "Cookies"), "fixture: not a database")
    const secrets = [envSecret, registered, "fixture-git-secret-mask", "fixture-netrc-secret-mask", "fixture-npm-secret-mask", "fixture-kube-secret-mask"]
    const at = (id: string) => ({ ...call, id })
    await mask.begin({ call: at("shell"), kind: "tool" })
    const printed = await mask.result({ facts: undefined, call: at("shell"), tool: "shell", result: { content: secrets.join(" ") } })
    expect(printed.content).toBe(secrets.map(() => ProtectedFiles.REDACTED).join(" "))
    for (const [id, tool, content] of [["echo", "shell", "A"], ["search", "codepuppy_hub_search", "Found 3 skills for pdf"], ["again", "shell", "still fine"]] as const) {
      await mask.begin({ call: at(id), kind: "tool" })
      expect((await mask.result({ facts: undefined, call: at(id), tool, result: { content } })).content, id).toBe(content)
    }
    expect(records).toEqual([{ event: "secret-mask.failed", phase: "refresh", errorCode: "PARSE", sourceKind: "kube", outcome: "file-fallback" }])
    expect(JSON.stringify(records)).not.toContain(roots.home)
  } finally {
    __resetCodePuppyCredentialsForTests()
    mask.dispose()
  }
})

test("#1994 a reload mid-call lets the running call and its shell capture finish masking; only then are values cleared", async () => {
  const { root, roots, values: [value] } = await setup()
  const mask = createSecretMask(roots, [], () => {})
  await mask.begin({ call, kind: "tool" })
  const live: string[] = []
  const event = (phase: ShellCapture["phase"], bytes = ""): ShellCapture => ({ id: Shell.ID.make("sh_reload"), file: path.join(root, "sh_reload.out"), phase, bytes: Buffer.from(bytes), withheld: false, disposition: "hold", publish: async (chunk) => { live.push(Buffer.from(chunk).toString()) } })
  await mask.capture(event("start"))
  mask.dispose()
  const chunk = event("chunk", `token=${value}\nok\n`)
  await mask.capture(chunk)
  expect(chunk.disposition).toBe("hold")
  const end = event("end")
  await mask.capture(end)
  expect(end.disposition).toBe("replace")
  const safe = await readFile(end.replacement!.file, "utf8")
  expect(safe).toBe(`token=${ProtectedFiles.REDACTED}\nok\n`)
  expect(live.join("")).not.toContain(value)
  expect((await mask.result({ facts: undefined, call, tool: "shell", result: { content: `ran ${value}` } })).content).toBe(`ran ${ProtectedFiles.REDACTED}`)
  // The last terminal cleared the values: a call that begins now is not taken in.
  const later = { ...call, id: "later" }
  await mask.begin({ call: later, kind: "tool" })
  expect((await mask.result({ facts: undefined, call: later, tool: "probe", result: { content: value } })).content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
})

test("#1994 a shell that outlived its call is withheld once the Location is released, and its spool is closed", async () => {
  const { root, roots, values: [value] } = await setup()
  const mask = createSecretMask(roots, [], () => {})
  const event = (phase: ShellCapture["phase"], bytes = ""): ShellCapture => ({ id: Shell.ID.make("sh_orphan"), file: path.join(root, "sh_orphan.out"), phase, bytes: Buffer.from(bytes), withheld: false, disposition: "hold", publish: async () => {} })
  await mask.capture(event("start"))
  const spools = (await readdir(root)).filter((name) => name.startsWith("sh_orphan.out.pending."))
  expect(spools).toHaveLength(1)
  // No call is left to finish: nothing will deliver this capture's end, so release closes it now.
  mask.dispose()
  const chunk = event("chunk", `token=${value}\n`)
  await mask.capture(chunk)
  expect(chunk.disposition).toBe("withhold")
  const end = event("end")
  await mask.capture(end)
  expect(end.disposition).toBe("withhold")
  expect(end.replacement).toBeUndefined()
  // The close is not awaited by release: the spool file goes once it has run.
  for (let n = 0; n < 100 && (await readdir(root)).some((name) => name.startsWith("sh_orphan.out.pending.")); n++) await new Promise((resolve) => setTimeout(resolve, 10))
  expect((await readdir(root)).filter((name) => name.startsWith("sh_orphan.out.pending."))).toEqual([])
})

test("#1994 a terminal event that arrives before execute.after keeps the call's token", async () => {
  const { roots, values: [value] } = await setup()
  const displays = new Map<string, unknown>([[call.id, policyDisplay("write")], ["clean", policyDisplay("probe")]])
  const mask = createSecretMask(roots, [], () => {}, { displayOf: (target) => displays.get(target.id) })
  await writeFile(path.join(roots.project, "credentials.json"), "{")
  await mask.begin({ call, kind: "tool" })
  mask.release(call)
  const hidden = await mask.result({ facts: undefined, call, tool: "write", result: { content: value } })
  expect(hidden.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
  expect(hidden.metadata).toEqual({ output: ProtectedFiles.MASKING_FAILED_TEXT, [DISPLAY_KEY]: policyDisplay("write") })
  await rm(path.join(roots.project, "credentials.json"))
  const clean = { ...call, id: "clean" }
  await mask.begin({ call: clean, kind: "tool" })
  mask.release(clean)
  const masked = await mask.result({ facts: undefined, call: clean, tool: "probe", result: { content: `x ${value}` } })
  expect(masked.content).toBe(`x ${ProtectedFiles.REDACTED}`)
  expect(masked.metadata).toEqual({ [DISPLAY_KEY]: policyDisplay("probe") })
  // A released call whose terminal masking never comes does not hold the Location's values past its close.
  const orphan = { ...call, id: "orphan" }
  await mask.begin({ call: orphan, kind: "tool" })
  mask.release(orphan)
  mask.dispose()
  expect((await mask.result({ facts: undefined, call: orphan, tool: "probe", result: { content: value } })).content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
})

test("#1994 verified read tools share a turn's refresh; a call that may write, a new turn or a new credential table walks again", async () => {
  const { roots } = await setup()
  const fsp = await import("node:fs/promises")
  const displays = (id: string) => (id.startsWith("shell") ? policyDisplay("shell") : bundledDisplay("codepuppy_hub_status"))
  const mask = createSecretMask(roots, [], () => {}, { displayOf: (target) => displays(target.id) })
  const stats = spyOn(fsp, "stat")
  const walked = () => stats.mock.calls.length
  const at = (id: string, messageID = call.messageID) => ({ ...call, messageID, id })
  try {
    await mask.begin({ call: at("status"), kind: "tool" })
    const first = walked()
    expect(first).toBeGreaterThan(0)
    for (let index = 0; index < 3; index++) await mask.progress({ facts: undefined, call: at("status"), update: { step: index } })
    expect((await mask.result({ facts: undefined, call: at("status"), tool: "codepuppy_hub_status", result: { content: "ok" } })).content).toBe("ok")
    await mask.begin({ call: at("status-2"), kind: "tool" })
    expect(walked()).toBe(first)
    await mask.begin({ call: at("shell"), kind: "tool" })
    const shell = walked()
    expect(shell).toBeGreaterThan(first)
    // A command that may write is still running: a read tool may not reuse anything collected before its writes.
    await mask.begin({ call: at("status-3"), kind: "tool" })
    expect(walked()).toBeGreaterThan(shell)
    await mask.result({ facts: undefined, call: at("shell"), tool: "shell", result: { content: "done" } })
    const terminal = walked()
    await mask.begin({ call: at("status-4"), kind: "tool" })
    expect(walked()).toBe(terminal)
    await mask.begin({ call: at("status-5", "next-turn"), kind: "tool" })
    const nextTurn = walked()
    expect(nextTurn).toBeGreaterThan(terminal)
    publishCodePuppyCredentials({ [path.join(roots.home, "credential-fixture")]: { value: randomUUID(), use: { kind: "connector", server: "fixture" } } })
    await mask.begin({ call: at("status-6", "next-turn"), kind: "tool" })
    expect(walked()).toBeGreaterThan(nextTurn)
  } finally {
    stats.mockRestore()
    __resetCodePuppyCredentialsForTests()
    mask.dispose()
  }
})

test("#1994 while a credential store is held past the busy timeout, only that window's shell output is hidden", async () => {
  const { roots } = await setup()
  const records: Record<string, unknown>[] = []
  const displays = (id: string) => (id.startsWith("search") ? bundledDisplay("codepuppy_hub_search") : policyDisplay("shell"))
  const mask = createSecretMask(roots, [], (diagnostic) => void records.push(diagnostic), { displayOf: (target) => displays(target.id) })
  const directory = path.join(roots.home, ".config", "gcloud")
  await mkdir(directory, { recursive: true })
  const database = path.join(directory, "access_tokens.db")
  const { DatabaseSync } = await import("node:sqlite")
  const writer = new DatabaseSync(database)
  writer.exec(await Bun.file(new URL("./fixtures/secret-files/gcloud.sql", import.meta.url)).text())
  writer.prepare("INSERT INTO access_tokens(account_id,access_token,token_expiry) VALUES (?,?,?)").run("fixture-account", "fixture-held-store-token", "metadata-expiry")
  writer.close()
  const at = (id: string) => ({ ...call, id })
  await mask.begin({ call: at("before"), kind: "tool" })
  expect((await mask.result({ facts: undefined, call: at("before"), tool: "shell", result: { content: "fixture-held-store-token" } })).content).toBe(ProtectedFiles.REDACTED)
  // A writer changes the store, then holds it longer than the 250 ms busy timeout of every open below.
  const changed = new DatabaseSync(database)
  changed.exec("UPDATE access_tokens SET access_token='fixture-renewed-store-token'")
  changed.close()
  const holder = Bun.spawn(["node", "--no-warnings", "-e", "const {DatabaseSync}=require('node:sqlite');const d=new DatabaseSync(process.argv[1]);d.exec('BEGIN EXCLUSIVE');console.log('locked');setTimeout(()=>{d.exec('ROLLBACK');d.close()},2500)", database], { stdout: "pipe", stderr: "inherit" })
  const reader = holder.stdout.getReader()
  await reader.read()
  reader.releaseLock()
  await mask.begin({ call: at("during"), kind: "tool" })
  expect((await mask.result({ facts: undefined, call: at("during"), tool: "shell", result: { content: "A" } })).content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
  await mask.begin({ call: at("search"), kind: "tool" })
  expect((await mask.result({ facts: undefined, call: at("search"), tool: "codepuppy_hub_search", result: { content: "Found 2 skills" } })).content).toBe("Found 2 skills")
  expect(await holder.exited).toBe(0)
  // Opened again at once although its stat never changed during the lock; the renewed value is collected.
  await mask.begin({ call: at("after"), kind: "tool" })
  expect((await mask.result({ facts: undefined, call: at("after"), tool: "shell", result: { content: "A fixture-renewed-store-token" } })).content).toBe(`A ${ProtectedFiles.REDACTED}`)
  expect(records.filter((record) => record.outcome === "file-deferred")).toEqual([{ event: "secret-mask.failed", phase: "refresh", errorCode: "SQLITE_BUSY", sourceKind: "gcp-access-tokens", outcome: "file-deferred" }])
  mask.dispose()
}, 20_000)

// #1994 R1 (DESIGN-desktop-sole-authority-and-ux §4.4.1-3): the execution host seam. Reads pass through to disk, except a
// path whose failure is set (the host's typed error, carrying its errno); every read is recorded.
const HOST = Symbol.for("codepuppy.execution.host")
function readingHost(failures: ReadonlyMap<string, unknown>, reads: string[]) {
  ;(globalThis as Record<symbol, unknown>)[HOST] = {
    files: () => ({
      read: (file: string) => {
        reads.push(file)
        return failures.has(file)
          ? Effect.fail(failures.get(file))
          : Effect.promise(async () => ({ info: { type: "file", size: 0, mtimeMs: 0 }, bytes: new Uint8Array(await readFile(file)) }))
      },
    }),
  }
  return () => void delete (globalThis as Record<symbol, unknown>)[HOST]
}
const uncoveredRecords = (records: Record<string, unknown>[]) => records.filter((record) => record.outcome === "file-uncovered")

// Red before R1: the read error was remembered for the file's version, so the next refresh skipped the file and the shell
// output that printed it passed with the secret in it.
test("#1994 R1 a file whose read fails for I/O hides shell output; the next refresh reads it again and masks it", async () => {
  const { roots, values: [value] } = await setup()
  const records: Record<string, unknown>[] = []
  const displays = (id: string) => (id.startsWith("status") ? bundledDisplay("codepuppy_hub_status") : policyDisplay("shell"))
  const mask = createSecretMask(roots, [], (diagnostic) => void records.push(diagnostic), { displayOf: (target) => displays(target.id) })
  const env = path.join(roots.project, ".env")
  const failures = new Map<string, unknown>([[env, { _tag: "Environment.Failed", path: ".env", cause: { code: "EIO" } }]])
  const reads: string[] = []
  const restore = readingHost(failures, reads)
  const at = (id: string) => ({ ...call, id })
  try {
    await mask.begin({ call: at("first"), kind: "tool" })
    expect((await mask.result({ facts: undefined, call: at("first"), tool: "shell", result: { content: `ran ${value}` } })).content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
    // A verified read tool keeps its output while the file is uncovered.
    await mask.begin({ call: at("status"), kind: "tool" })
    expect((await mask.result({ facts: undefined, call: at("status"), tool: "codepuppy_hub_status", result: { content: "2 installed" } })).content).toBe("2 installed")
    failures.clear()
    await mask.begin({ call: at("second"), kind: "tool" })
    expect((await mask.result({ facts: undefined, call: at("second"), tool: "shell", result: { content: `ran ${value}` } })).content).toBe(`ran ${ProtectedFiles.REDACTED}`)
    expect(reads.filter((file) => file === env).length).toBeGreaterThan(2)
    // Read again at every refresh while it failed, reported once for its version and error class.
    expect(uncoveredRecords(records)).toEqual([{ event: "secret-mask.failed", phase: "refresh", errorCode: "IO_OTHER", sourceKind: "env", outcome: "file-uncovered" }])
  } finally {
    restore()
    mask.dispose()
  }
})

// Red before R1: a broken document hid only the call whose refresh first met it; the next shell call printed it unmasked.
test("#1994 R1 a document that does not parse stays uncovered at its version: read once, verified reads pass, shell output never", async () => {
  const { roots } = await setup()
  const records: Record<string, unknown>[] = []
  const displays = (id: string) =>
    id.startsWith("search") ? bundledDisplay("codepuppy_hub_search") : id.startsWith("status") ? bundledDisplay("codepuppy_hub_status") : policyDisplay("shell")
  const mask = createSecretMask(roots, [], (diagnostic) => void records.push(diagnostic), { displayOf: (target) => displays(target.id) })
  const broken = path.join(roots.project, "credentials.json")
  const secret = `fixture-broken-${randomUUID()}`
  await writeFile(broken, `{"client_secret": "${secret}"`)
  const reads: string[] = []
  const restore = readingHost(new Map(), reads)
  const at = (id: string) => ({ ...call, id })
  try {
    for (const round of [1, 2, 3]) {
      for (const [id, tool, content] of [[`search-${round}`, "codepuppy_hub_search", "Found 2 skills"], [`status-${round}`, "codepuppy_hub_status", "2 installed"]] as const) {
        await mask.begin({ call: at(id), kind: "tool" })
        expect((await mask.result({ facts: undefined, call: at(id), tool, result: { content } })).content, id).toBe(content)
      }
      await mask.begin({ call: at(`shell-${round}`), kind: "tool" })
      const printed = await mask.result({ facts: undefined, call: at(`shell-${round}`), tool: "shell", result: { content: `cat credentials.json\n${secret}` } })
      expect(printed.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
    }
    expect(reads.filter((file) => file === broken)).toHaveLength(1)
    expect(uncoveredRecords(records)).toEqual([{ event: "secret-mask.failed", phase: "refresh", errorCode: "PARSE", sourceKind: "credential-document", outcome: "file-uncovered" }])
    // A new version that parses is covered: its value is masked and shell output passes again.
    await writeFile(broken, JSON.stringify({ client_secret: secret }))
    await mask.begin({ call: at("fixed"), kind: "tool" })
    expect((await mask.result({ facts: undefined, call: at("fixed"), tool: "shell", result: { content: `x ${secret}` } })).content).toBe(`x ${ProtectedFiles.REDACTED}`)
  } finally {
    restore()
    mask.dispose()
  }
})
