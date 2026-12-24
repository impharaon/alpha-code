import cp from "node:child_process"
import { readFileSync } from "node:fs"
import { createRequire } from "node:module"
import { promisify } from "node:util"
import { Effect } from "effect"
import { createExecutionFileClient } from "../../../ext/host/main/execution-file-client"
import { installExecutionSpawnFloor } from "../../../ext/host/main/execution-spawn-floor"

// Own fixture program using the actual Node/Electron spawn APIs. The profile arrives over an anonymous stdin pipe.
const input = JSON.parse(readFileSync(0, "utf8")) as {
  profile: string
  inside: string
  outside: string
  pty: string
  fork: string
  arm: "fenced" | "bare"
  /** The Node this driver runs its own children with (default: this process). */
  node?: string
  /** The floor's bundled Node launcher (#1891). */
  nodeExecutable?: string
  /** Replaces process.execPath before the floor installs: a binary that is not a Node. */
  fakeExecPath?: string
  /** A self-contained execution-file-worker the floor's spawnFileWorker runs. */
  worker?: string
}
const node = input.node ?? process.execPath
if (input.fakeExecPath) Object.defineProperty(process, "execPath", { value: input.fakeExecPath })
const require = createRequire(import.meta.url)
const native = require(input.pty)
const spawnPty = native.spawn
let ptyCommand: string[] = []
native.spawn = (file: string, args: string[], options: unknown) => {
  ptyCommand = [file, ...args]
  return spawnPty(file, args, options)
}
const floor =
  input.arm === "fenced"
    ? installExecutionSpawnFloor(input.profile, input.nodeExecutable ? { nodeExecutable: input.nodeExecutable } : {})
    : undefined
const pty = require(input.pty)
const write =
  'try{require("node:fs").writeFileSync(process.argv[1],"probe");console.log("landed")}catch(e){console.log(e.code)}'
const records: Record<string, unknown> = {}
for (const root of [input.inside, input.outside]) {
  for (const mode of [
    "spawn",
    "spawnSync",
    "shell",
    "execFile",
    "execFileSync",
    "exec",
    "execSync",
    "fork",
    "pty",
  ] as const) {
    const path = root + "/" + mode
    const command = 'printf probe > "$1"'
    try {
      const result =
        mode === "spawnSync"
          ? cp.spawnSync(node, ["-e", write, path], { encoding: "utf8" }).stdout
          : mode === "execFileSync"
            ? cp.execFileSync(node, ["-e", write, path], { encoding: "utf8" })
            : mode === "execFile"
              ? (await promisify(cp.execFile)(node, ["-e", write, path])).stdout
              : mode === "execSync"
                ? cp.execSync("printf probe > " + JSON.stringify(path), {
                    encoding: "utf8",
                    stdio: ["ignore", "pipe", "pipe"],
                  }) || "landed"
                : mode === "exec"
                  ? (await promisify(cp.exec)("printf probe > " + JSON.stringify(path))).stdout || "landed"
                  : mode === "fork"
                    ? await new Promise((resolve, reject) => {
                        const child = cp.fork(input.fork, [path])
                        child.on("message", resolve)
                        child.on("error", reject)
                      })
                    : mode === "pty"
                      ? await new Promise((resolve) => {
                          let text = ""
                          const child = pty.spawn("/bin/sh", ["-c", command, "probe", path], {
                            cols: 80,
                            rows: 24,
                            cwd: input.inside,
                            env: process.env,
                          })
                          child.onData((bytes: string) => {
                            text += bytes
                          })
                          child.onExit(() =>
                            resolve({
                              text,
                              wrappers: ptyCommand.filter((part) => part === "/usr/bin/sandbox-exec").length,
                            }),
                          )
                        })
                      : await new Promise((resolve, reject) => {
                          const child =
                            mode === "shell"
                              ? cp.spawn("printf", ["probe", ">", JSON.stringify(path)], { shell: "/bin/sh" })
                              : cp.spawn(node, ["-e", write, path])
                          let text = ""
                          child.stdout.on("data", (bytes) => {
                            text += bytes
                          })
                          child.stderr.on("data", (bytes) => {
                            text += bytes
                          })
                          child.on("close", () => resolve(text || "landed"))
                          child.on("error", reject)
                        })
      records[root + "/" + mode] = result
    } catch (error) {
      records[root + "/" + mode] = { error: error instanceof Error ? error.message : String(error) }
    }
  }
}
if (floor) {
  const args = [
    "-c",
    'printf probe > "$1"; printf "%s" "${CODEPUPPY_EXEC_GRANT-unset}"',
    "probe",
    input.outside + "/interactive",
  ]
  const grant = floor.grant("/bin/sh", args, "ses_root", "call_interactive")
  records.interactive = cp.spawnSync("/bin/sh", args, {
    env: { ...process.env, ...grant.environment },
    encoding: "utf8",
  }).stdout
  records.replay = cp.spawnSync("/bin/sh", ["-c", 'printf probe > "$1"', "probe", input.outside + "/replay"], {
    env: { ...process.env, ...grant.environment },
    encoding: "utf8",
  }).stderr
  grant.revoke()
  if (input.worker) {
    const client = await createExecutionFileClient(input.profile, floor.spawnFileWorker, input.worker)
    const write = (path: string) =>
      Effect.runPromise(
        client.files.write(path, new TextEncoder().encode("probe")).pipe(
          Effect.as("landed"),
          Effect.catch((error) =>
            Effect.succeed("cause" in error && error.cause instanceof Error && "code" in error.cause ? error.cause.code : String(error)),
          ),
        ),
      )
    records.worker = { inside: await write(input.inside + "/worker"), outside: await write(input.outside + "/worker") }
    client.close()
  }
}
console.log(JSON.stringify({ records, runtime: process.versions.node, ptySameModule: pty === require(input.pty) }))
