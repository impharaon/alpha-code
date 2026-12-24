import cp from "node:child_process"
import { readFileSync } from "node:fs"
import { installExecutionSpawnFloor } from "../../../ext/host/main/execution-spawn-floor"

// #2000: each run spawns under the production fence installed here. A run with `grant` first takes the floor's one-launch
// reach grant for exactly its command and those ports (what the sidecar's `reach` answered for an installed connector);
// a run without one is an ordinary command, like the assistant's shell. Prints what each run's probe saw.
type Run = { file: string; args: string[]; env?: Record<string, string>; grant?: number[] }
const input = JSON.parse(readFileSync(0, "utf8")) as { profile: string; runs: Record<string, Run> }
const floor = installExecutionSpawnFloor(input.profile)
const seen: Record<string, string> = {}
for (const [name, run] of Object.entries(input.runs)) {
  const granted = run.grant ? floor.reach(run.file, run.args, { loopbackPorts: run.grant, unixSockets: [] }).environment : {}
  seen[name] = cp.spawnSync(run.file, run.args, { env: { ...process.env, ...run.env, ...granted }, encoding: "utf8" }).stdout.trim()
}
console.log(JSON.stringify(seen))
