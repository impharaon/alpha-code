import { join, resolve } from "node:path"
import { mkdirSync, readFileSync, unlinkSync } from "node:fs"

/** Scheme B fixture: the engine stays outside Seatbelt; the production host owns children and file IO. */
export async function installEngineExecutionFence(profile: string, workspace: string, output: string) {
  mkdirSync(output, { recursive: true })
  const worker = resolve(import.meta.dir, "../src/main/execution-file-worker.ts")
  const pidFile = join(workspace, ".file-worker-pid")
  const built = await Bun.build({ banner: `import codepuppyWorkerPidFs from "node:fs"; codepuppyWorkerPidFs.writeFileSync(${JSON.stringify(pidFile)}, String(process.pid));`, entrypoints: [worker], target: "bun", outdir: output, naming: "[name].js" })
  if (!built.success) throw new Error(`file worker build failed: ${built.logs.join("\n")}`)
  const { installExecutionHost } = await import("../src/main/execution-host")
  process.chdir(workspace)
  const execution = await installExecutionHost({ profile, workerFile: join(output, "execution-file-worker.js"), originalProxyEnvironment: {}, post: () => {} })
  const workerPid = Number(readFileSync(pidFile, "utf8"))
  unlinkSync(pidFile)
  return { ...execution, workerPid }
}
