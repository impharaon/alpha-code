import assert from "node:assert/strict"
import { createRequire } from "node:module"
import { readFileSync } from "node:fs"
import { readFile, symlink } from "node:fs/promises"
import { join } from "node:path"
import { spawn } from "node:child_process"
import { once } from "node:events"
import { createServer } from "node:net"
import http from "node:http"
import https from "node:https"
import { startEgressPolicyProxy } from "../../src/main/network-egress-proxy"
import { Effect, Stream, ManagedRuntime } from "effect"
import { ChildProcess } from "effect/process"
import {
  ExecutionScope,
  mintExecutionOrigin,
  executionHost,
  registerFenceDecider,
  type ExecutionOrigin,
} from "@opencode/util/codepuppy-execution"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { ConfigVariable } from "@opencode/core/config/variable"
import { installExecutionHost } from "../../../ext/host/main/execution-host"
import { createNetworkEgressActivity } from "../../../ext/host/main/network-egress-activity"
import { unattendedRuns } from "../../../ext/host/main/codepuppy-unattended"

const input = JSON.parse(readFileSync(0, "utf8"))
const activity = createNetworkEgressActivity()
const control = await installExecutionHost({
  profile: input.profile,
  workerFile: join(input.scratch, "execution-file-worker.js"),
  originalProxyEnvironment: { HTTP_PROXY: "http://original.invalid:8080", HTTPS_PROXY: undefined },
  post: (message) => {
    activity.receive(message, post)
  },
})
const host = executionHost()!
const post = (message: unknown) => {
  control.receive(message)
}
const root = { generation: 1, sessionID: "ses_root", directory: input.scratch }
activity.attach(1, post, {
  session: async (ref) => (ref.sessionID === "ses_command" ? { parentID: "ses_root" } : {}),
  shell: async () => true,
})
await activity.setTier(root, "unsandboxed")
// The decider is the extension's boundary dependency. Main still independently authenticates the root.
const dispose = registerFenceDecider(input.scratch, async (origin) =>
  origin.sessionID !== "ses_command" && origin.agent === "codepuppy-unsandboxed"
    ? { candidate: true, rootSessionID: "ses_root" }
    : { candidate: false, reason: "tier" },
)
const origin = (sessionID = "ses_root", agent = "codepuppy-unsandboxed"): ExecutionOrigin => ({
  kind: "session-tool",
  directory: input.scratch,
  sessionID,
  agent,
  messageID: "step",
  callID: crypto.randomUUID(),
  tool: "shell",
})
const run = (source: ExecutionOrigin | undefined, code: string) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const child = yield* host
          .spawner(source)
          .spawn(
            ChildProcess.make(process.execPath, ["-e", code], { env: { ELECTRON_RUN_AS_NODE: "1" }, extendEnv: true }),
          )
        const output = Buffer.concat(yield* Stream.runCollect(child.stdout)).toString()
        assert.equal(Number(yield* child.exitCode), 0)
        return output.trim()
      }),
    ),
  )
const write = (file: string) =>
  `try { require("node:fs").writeFileSync(${JSON.stringify(file)}, "landed"); console.log("landed") } catch(e) { console.log(e.code) }`
try {
  const { FSUtil } = await import("../../../ext/engine/fenced-fs-util")
  const fsRuntime = ManagedRuntime.make(LayerNode.compile(FSUtil.node))
  try {
    const fs = await fsRuntime.runPromise(FSUtil.Service)
    const link = join(input.scratch, "AGENTS.md")
    await symlink(input.credential, link)
    assert.equal(await fsRuntime.runPromise(fs.readFileStringSafe(link)), undefined)
    assert.equal(
      await fsRuntime.runPromise(
        ConfigVariable.substitute({
          type: "virtual",
          source: "fixture.json",
          dir: input.scratch,
          text: '{"ref":"{file:AGENTS.md}"}',
        }),
      ),
      '{"ref":""}',
    )
    const handle = mintExecutionOrigin(origin() as Extract<ExecutionOrigin, { kind: "session-tool" }>)
    assert.equal(
      await fsRuntime.runPromise(fs.readFileString(link).pipe(Effect.provideService(ExecutionScope, handle))),
      "synthetic-c1-fixture",
    )
  } finally {
    await fsRuntime.dispose()
  }
  const interactive = origin()
  assert.equal((await Effect.runPromise(host.decide(interactive))).fenced, false, "interactive authorization")
  assert.equal(await run(interactive, write(join(input.outside, "interactive"))), "landed")
  await Effect.runPromise(host.files(interactive).write(join(input.outside, "file-tool"), Buffer.from("landed")))
  assert.equal(await readFile(join(input.outside, "file-tool"), "utf8"), "landed")
  assert.equal(
    await run(interactive, "console.log(process.env.HTTP_PROXY + '|' + String(process.env.HTTPS_PROXY))"),
    "http://original.invalid:8080|undefined",
  )
  assert.equal(process.env.HTTP_PROXY, "http://strategy.invalid:8081")
  for (const source of [
    undefined,
    { kind: "location", role: "terminal" },
    { kind: "location", role: "mcp" },
    { kind: "extension", packageId: "fixture", role: "hook" },
    origin("ses_command"),
    origin("ses_root", "build"),
  ] as const) {
    assert.equal(await run(source, write(join(input.outside, "fenced"))), "EPERM")
  }
  assert.equal(
    await run({ kind: "location", role: "engine" }, "console.log(process.env.HTTP_PROXY)"),
    "http://strategy.invalid:8081",
  )
  await unattendedRuns.register("ses_root", { agent: "codepuppy-automation-standard", promptID: "automation" })
  assert.equal(await run(origin(), write(join(input.outside, "automation"))), "EPERM")
  unattendedRuns.unregister("ses_root")
  assert.equal(await run(origin("ses_root", "build"), write(join(input.scratch, "automation-auto"))), "landed")
  // Actual direct service succeeds only for the unsandboxed interactive command.
  const server = createServer((socket) => socket.end("connected"))
  server.listen(0, "127.0.0.1")
  await once(server, "listening")
  const address = server.address()
  assert(address && typeof address !== "string")
  const connect = `const s=require("node:net").connect(${address.port},"127.0.0.1");s.on("data",b=>console.log(b.toString()));s.on("error",e=>console.log(e.code))`
  assert.equal(await run(origin(), connect), "connected")
  assert.equal(await run({ kind: "location", role: "mcp" }, connect), "EPERM")
  server.close()
  const proxy = await startEgressPolicyProxy({
    authorize: () => false,
    requestGrant: async () => "not-asked",
    log: () => {},
  })
  try {
    process.env.HTTP_PROXY = `http://127.0.0.1:${proxy.port}`
    process.env.http_proxy = process.env.HTTP_PROXY
    process.env.HTTPS_PROXY = process.env.HTTP_PROXY
    process.env.https_proxy = process.env.HTTP_PROXY
    process.env.NO_PROXY = ""
    process.env.no_proxy = ""
    // The exact Node API sidecar.useEnvProxy installs; a private destination is always refused by policy.
    ;(http as typeof http & { setGlobalProxyFromEnv(): void }).setGlobalProxyFromEnv()
    const response = await new Promise<string>((resolve) => {
      https
        .get("https://10.2.3.4/denied-fixture", (response) => {
          response.resume()
          response.on("end", () => resolve(String(response.statusCode)))
        })
        .on("error", (error) => resolve(error.message))
    })
    assert.match(response, /403/)
  } finally {
    await proxy.close()
  }
  // One command runs under a profile of its own, and that alone: neither the next one of its call nor another call does. What
  // runs without a fence keeps running without one.
  const own = origin("ses_root", "build")
  host.within(own, input.revision)
  assert.equal(await run(own, write(join(input.outside, "own-fence"))), "landed")
  assert.equal(await run(own, write(join(input.outside, "after-own-fence"))), "EPERM")
  const closed = origin("ses_root", "build")
  host.within(closed, input.revision.replaceAll(input.outside, "/nowhere"))
  assert.equal(await run(closed, write(join(input.outside, "own-closed-fence"))), "EPERM")
  const free = origin()
  host.within(free, input.profile)
  assert.equal(await run(free, write(join(input.outside, "own-free"))), "landed")
  // A long-running connector keeps its old kernel profile. New ones get the ready revision.
  const old = spawn(
    process.execPath,
    ["-e", `process.stdin.once("data",()=>{${write(join(input.outside, "old-connector"))}});console.log("ready")`],
    { env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" }, stdio: "pipe" },
  )
  await once(old.stdout!, "data")
  process.env.OPENCODE_NODE_PTY_PATH = input.pty
  const pty = createRequire(import.meta.url)(input.pty)
  let terminalText = ""
  const terminalReady = Promise.withResolvers<void>()
  const terminalExited = Promise.withResolvers<{ exitCode: number }>()
  const terminal = pty.spawn(process.execPath, ["-e", `process.stdin.once("data",()=>{process.stdin.pause();${write(join(input.outside, "old-terminal"))}});console.log("ready")`], { name: "xterm-256color", cols: 80, rows: 24, cwd: input.scratch, env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" } })
  terminal.onData((data: string) => { terminalText += data; if (terminalText.includes("ready")) terminalReady.resolve() })
  terminal.onExit((event: { exitCode: number }) => terminalExited.resolve(event))
  await terminalReady.promise
  await control.revise({ revision: 1, profile: input.revision })
  // Concurrent sidecar requests must not let an older revision restore the old floor or worker. R-06 (#1883): a revision
  // that is not newer than the applied one fails, so the sidecar never acknowledges it.
  const settled = await Promise.allSettled([
    control.revise({ revision: 3, profile: input.revision }),
    control.revise({ revision: 2, profile: input.profile }),
    control.revise({ revision: 3, profile: input.profile }),
  ])
  assert.deepEqual(
    settled.map((outcome) => (outcome.status === "fulfilled" ? "applied" : String(outcome.reason?.message))),
    ["applied", "fence revision 2 is not newer than the applied one", "fence revision 3 is not newer than the applied one"],
  )
  process.kill(terminal.pid, 0)
  terminal.write("continue\n")
  assert.equal((await terminalExited.promise).exitCode, 0)
  assert.match(terminalText, /EPERM/)
  assert.equal(old.exitCode, null)
  const oldOutput = once(old.stdout!, "data")
  const oldExit = once(old, "exit")
  old.stdin!.end("continue")
  assert.equal(String((await oldOutput)[0]).trim(), "EPERM")
  assert.equal((await oldExit)[0], 0)
  for (const role of ["terminal", "mcp"] as const)
    assert.equal(await run({ kind: "location", role }, write(join(input.outside, "new-" + role))), "landed")
  await Effect.runPromise(host.files(undefined).write(join(input.outside, "new-file-worker"), Buffer.from("landed")))
  console.log("execution host verified")
} finally {
  dispose()
  await control.close()
}
