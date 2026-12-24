// Real embedded engine peer for V3/V4/V5 (S9 Plan B). The parent exercises the production main listener; like
// sidecar.start() this peer stays unfenced, installs the production execution host (spawn floor + fenced file
// worker) and answers fence-revision / write-probe through it. Signed utilityProcess transport is G0/V7.
import { mkdirSync } from "node:fs"
import { join } from "node:path"
import { engineSandbox, assertEngineSandboxed } from "../../../../ext/test-fixtures/engine-sandbox"
import { codepuppyEngine, type Running } from "../../../test-component/codepuppy-engine"
import { installEngineExecutionFence } from "../../../test-component/engine-execution-fence"
import { buildWriteProbeReply, parseWriteProbeCommand } from "../../../../ext/host/main/workspace-write-probe"
import { initializePackagesStore } from "../../../src/main/packages-store/service"
import { parseFenceRevision } from "../../../../ext/host/shared/execution-wire"

const root = process.env.CODEPUPPY_WRITABLE_ENGINE_ROOT!
const A = process.env.CODEPUPPY_WRITABLE_A!
const sandbox = engineSandbox()
// The ext reaches the production main of the parent test through this IPC channel when asked (directory-write-approval
// engine cases: R6 queries); otherwise codepuppyEngine() gives it the shared fake main, as before.
if (process.env.CODEPUPPY_WRITABLE_PARENT_PORT === "1") await import("../../../test-fixtures/process-fence/engine-parent-port-preload")
let engine: Running | undefined
let execution: Awaited<ReturnType<typeof installEngineExecutionFence>> | undefined
let delayRevision = 0
let starting: Promise<void> | undefined
const host = codepuppyEngine({ sandbox, name: "workspace-write", modelBaseURL: process.env.CODEPUPPY_WRITABLE_MODEL_URL!, databasePath: join(root, "engine.db") })
mkdirSync(A, { recursive: true })
const send = (value: unknown) => process.send?.(value)
process.on("message", async (value: unknown) => {
  if (execution?.receive(value)) return
  const command = value as { type?: string; fence?: { profile: string }; ms?: number; directory?: string }
  const revision = parseFenceRevision(value)
  if (revision) {
    if (delayRevision) await new Promise((resolve) => setTimeout(resolve, delayRevision))
    try {
      if (!execution) throw new Error("execution host unavailable")
      await execution.revise(revision)
      send({ type: "fixture.revised", revision: revision.revision, pid: process.pid })
      send({ type: "fence-revision-ack", revision: revision.revision })
    } catch {
      send({ type: "fence-revision-failed", revision: revision.revision, detail: "file worker revision failed" })
    }
    return
  }
  const probe = parseWriteProbeCommand(value)
  if (probe) {
    send(buildWriteProbeReply(probe.id, execution ? await execution.probe(probe.directory) : { outcome: "unknown" }))
    return
  }
  if (command.type === "fixture.delay") { delayRevision = command.ms ?? 0; return }
  if (command.type === "fixture.reverse") {
    // Negative samples of the current protocol: a peer cannot register or widen anything by speaking main's messages back at it.
    for (const type of ["workspace-open-record", "fence-revision", "fence-revision-ack", "codepuppy.execution.unfence", "open-directory-picker"]) send({ type, server: "sidecar", directory: command.directory })
    send({ type: "fixture.reverse-sent" })
    return
  }
  if (command.type === "stop") {
    await engine?.close()
    await execution?.close()
    process.exit(0)
  }
  if (command.type !== "start" || starting) return
  const fence = command.fence
  starting = (async () => {
    await assertEngineSandboxed(sandbox)
    if (!fence) throw new Error("fixture refuses an unfenced start")
    // Production main opens the package ledger before the first engine fork (index.ts), publishing the runtime snapshot ext
    // reads the MCP allow set from (#1994, 25e887e9fb); without it ext's I-11 rule stops every non-project MCP server.
    initializePackagesStore(host.userData, join(host.userData, "data"), (line) => console.warn(line))
    execution = await installEngineExecutionFence(fence.profile, A, join(root, "worker"))
    engine = await host.start()
    send({ type: "fixture.ready", pid: process.pid, url: engine.url, authorization: engine.authorization, database: join(root, "engine.db") })
    send({ type: "ready" })
  })().catch((error) => {
    send({ type: "error", error: { message: String(error) } })
    process.exit(1)
  })
})
