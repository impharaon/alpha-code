import { join, resolve } from "node:path"
import { mkdirSync, readFileSync, unlinkSync } from "node:fs"
import Module, { createRequire } from "node:module"
import { withEngineFiles } from "./engine-fenced-files"

let floorPty = false

/**
 * Production's engine bundle maps `#pty` to packages/ext/engine/package-manager-pty.ts (packages/ext/scripts/build-engine.ts), which loads its
 * native binding with require() — through Node's Module._load, where the spawn floor (execution-spawn-floor.ts) wraps
 * every PTY spawn in the current profile. A source-loaded engine under bun differs twice: `#pty` resolves to core's
 * pty.bun.ts, and bun's Module._load returns nothing and is not on require()'s path. So the PTY never met the floor.
 * Here the engine's `#pty` import goes to engine-floor-pty.ts (production's adapter, with bun's binding), and
 * Module._load answers with the module, as Node's does — before the floor captures it. The floor itself is unchanged.
 */
function installEngineFloorPty() {
  if (floorPty) return
  floorPty = true
  const load = createRequire(import.meta.url)
  ;(Module as unknown as { _load: (request: string) => unknown })._load = (request) => load(request)
  const adapter = resolve(import.meta.dir, "engine-floor-pty.ts")
  Bun.plugin({
    name: "engine-floor-pty",
    setup(build) {
      build.onLoad({ filter: /\/packages\/core\/src\/pty\.ts$/ }, async (args) => {
        const code = withEngineFiles(await Bun.file(args.path).text())
        const parts = code.split('import("#pty")')
        if (parts.length !== 2) throw new Error(`engine-floor-pty: expected one import("#pty") in ${args.path}, found ${parts.length - 1}`)
        return { contents: parts.join(`import(${JSON.stringify(adapter)})`), loader: "ts" }
      })
    },
  })
}

/** Scheme B fixture: the engine stays outside Seatbelt; the production host owns children and file IO. */
export async function installEngineExecutionFence(profile: string, workspace: string, output: string) {
  mkdirSync(output, { recursive: true })
  const worker = resolve(import.meta.dir, "../../ext/host/main/execution-file-worker.ts")
  const pidFile = join(workspace, ".file-worker-pid")
  const built = await Bun.build({ banner: `import codepuppyWorkerPidFs from "node:fs"; codepuppyWorkerPidFs.writeFileSync(${JSON.stringify(pidFile)}, String(process.pid));`, entrypoints: [worker], target: "bun", outdir: output, naming: "[name].js" })
  if (!built.success) throw new Error(`file worker build failed: ${built.logs.join("\n")}`)
  installEngineFloorPty()
  const { installExecutionHost } = await import("../../ext/host/main/execution-host")
  process.chdir(workspace)
  const execution = await installExecutionHost({ profile, workerFile: join(output, "execution-file-worker.js"), originalProxyEnvironment: {}, post: () => {} })
  const workerPid = Number(readFileSync(pidFile, "utf8"))
  unlinkSync(pidFile)
  return { ...execution, workerPid }
}
