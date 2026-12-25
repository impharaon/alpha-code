// The assistant's shell for app-connector-flow.test.ts: waits until main bound it, takes the real kernel fence, then runs the
// package-manager lease's source in bash with the lease's private input on fd 3. Prints the shell's exit and output.
import fs from "node:fs"
import { spawn } from "node:child_process"
import { once } from "node:events"

const [addon, profile, sourceFile, dataHex, cwd, pathEnv, home] = process.argv.slice(2)
await once(process.stdin, "data")
const native = { exports: {} }
process.dlopen(native, addon)
const applied = native.exports.apply(fs.readFileSync(profile, "utf8"))
if (applied.rc !== 0) {
  console.log(JSON.stringify({ fatal: applied.error }))
  process.exit(2)
}
const shell = spawn("/bin/bash", ["-c", fs.readFileSync(sourceFile, "utf8")], { cwd, env: { HOME: home, PATH: pathEnv }, stdio: ["ignore", "pipe", "pipe", "pipe"] })
const out = []
const err = []
shell.stdout.on("data", (chunk) => out.push(chunk))
shell.stderr.on("data", (chunk) => err.push(chunk))
// A source that never reads its input may be over before it is written (EPIPE). What it printed and its exit are judged, not that.
shell.stdio[3].on("error", () => {})
shell.stdio[3].end(Buffer.from(dataHex, "hex"))
const [exit] = await once(shell, "close")
console.log(JSON.stringify({ exit, stdout: Buffer.concat(out).toString(), stderr: Buffer.concat(err).toString() }))
