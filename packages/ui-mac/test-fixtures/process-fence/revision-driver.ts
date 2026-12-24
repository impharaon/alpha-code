// Real Electron host, subprocess floor and file worker used by process-fence-extension.cases.ts.
import { readFileSync, writeFileSync } from "node:fs"
import { spawn, spawnSync } from "node:child_process"
import { once } from "node:events"
import { Effect } from "effect"
import { executionHost } from "@opencode/util/codepuppy-execution"
import { installExecutionHost } from "../../../ext/host/main/execution-host"
const input = JSON.parse(readFileSync(0, "utf8"))
const control = await installExecutionHost({
  profile: input.initial,
  workerFile: input.worker,
  originalProxyEnvironment: {},
  post: () => {},
})
const host = executionHost()!
const code = (file: string) =>
  'try { require("node:fs").writeFileSync(' +
  JSON.stringify(file) +
  ', "landed"); console.log("wrote") } catch(e) { console.log(e.code) }'
const command = (file: string) => {
  const r = spawnSync(process.execPath, ["-e", code(file)], {
    encoding: "utf8",
    env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" },
  })
  if (r.status !== 0) throw Error(r.stderr)
  return r.stdout.trim()
}
try {
  writeFileSync(input.B + "/engine-only", "unfenced engine")
  const old = spawn(
    process.execPath,
    ["-e", 'process.stdin.once("data",()=>{' + code(input.B + "/old-child") + '});console.log("ready")'],
    { env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" }, stdio: "pipe" },
  )
  await once(old.stdout!, "data")
  const before = [command(input.B + "/before"), command(input.C + "/before")]
  const file = async (path: string) => {
    const result = await Effect.runPromise(host.files(undefined).write(path, Buffer.from("landed")).pipe(Effect.result))
    if (result._tag === "Success") return "wrote"
    return result.failure._tag === "Environment.Failed"
      ? (result.failure.cause as NodeJS.ErrnoException).code
      : result.failure._tag
  }
  const denied = await file(input.B + "/worker-before")
  await control.revise({ revision: 1, profile: input.revised })
  const alive = old.exitCode === null
  const output = once(old.stdout!, "data"),
    exited = once(old, "exit")
  old.stdin!.end("continue")
  const oldText = String((await output)[0]).trim()
  if ((await exited)[0] !== 0) throw Error("old child failed")
  const after = ["extension", "terminal", "connector", "subtask"].flatMap((role) => [
    command(input.B + "/" + role),
    command(input.C + "/" + role),
  ])
  const paths = input.paths.map(command)
  const allowed = await file(input.B + "/worker-after"),
    escaped = await file(input.C + "/worker-after")
  // R-06 (#1883): a revision that is not newer than the applied one fails and changes nothing.
  const settled = await Promise.allSettled([
    control.revise({ revision: 3, profile: input.revised }),
    control.revise({ revision: 2, profile: input.initial }),
    control.revise({ revision: 3, profile: input.initial }),
  ])
  const rejectedStale =
    settled[0]!.status === "fulfilled" &&
    settled.slice(1).every((outcome) => outcome.status === "rejected" && /is not newer than the applied one/.test(String(outcome.reason?.message)))
  const stale = rejectedStale && command(input.B + "/stale") === "wrote" && (await file(input.B + "/worker-stale")) === "wrote"
  console.log(
    JSON.stringify({
      engine: true,
      before,
      after,
      old: oldText,
      alive,
      paths,
      files: [denied, allowed, escaped],
      stale,
    }),
  )
} finally {
  await control.close()
}
