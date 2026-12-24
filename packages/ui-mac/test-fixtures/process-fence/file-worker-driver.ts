import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { readFile, symlink, writeFile, rename } from "node:fs/promises"
import { once } from "node:events"
import { spawn, spawnSync } from "node:child_process"
import { join } from "node:path"
import { Effect, Layer, ManagedRuntime, Option, Stream } from "effect"
import { layer } from "@effect/platform-node/NodeFileSystem"
import { FSUtil } from "@opencode/util/fs-util"
import { createExecutionFileClient } from "../../../ext/host/main/execution-file-client"
const input = JSON.parse(readFileSync(0, "utf8"))
const { scratch, outside, credential, protectedFile } = input
const runtime = ManagedRuntime.make(FSUtil.layer.pipe(Layer.provide(layer)))
const original = await runtime.runPromise(FSUtil.Service)
const children: ReturnType<typeof spawn>[] = []
const client = await createExecutionFileClient(
  input.profile,
  (file, profile) => {
    const child = spawn("/usr/bin/sandbox-exec", ["-p", profile, "--", process.execPath, file], {
      env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" },
      stdio: "pipe",
    })
    children.push(child)
    return child
  },
  join(scratch, "execution-file-worker.js"),
)
const fs = client.fsUtil(original)
try {
  const file = join(scratch, "text")
  await Effect.runPromise(client.files.write(file, Buffer.from("abcdef")))
  assert.equal(
    Buffer.from((await Effect.runPromise(client.files.read(file, { offset: 2, length: 3 }))).bytes).toString(),
    "cde",
  )
  const info = await Effect.runPromise(fs.stat(file))
  assert.equal(Option.isSome(info.mtime), true)
  assert.equal(typeof info.size, "bigint")
  assert.equal(
    Buffer.concat(
      await Effect.runPromise(Stream.runCollect(fs.stream(file, { offset: "1 B", bytesToRead: "3 B", chunkSize: 2 }))),
    ).toString(),
    "bcd",
  )
  assert.equal((await Effect.runPromise(fs.readFile(credential).pipe(Effect.flip))).reason.cause.code, "EPERM")
  assert.equal(
    (await Effect.runPromise(client.files.write(protectedFile, Buffer.from("no")).pipe(Effect.flip))).cause.code,
    "EPERM",
  )
  await symlink(credential, join(scratch, "AGENTS.md"))
  assert.equal(await Effect.runPromise(fs.readFileStringSafe(join(scratch, "AGENTS.md"))), undefined)
  assert.equal(
    await runtime.runPromise(original.readFileString(join(scratch, "AGENTS.md"))),
    "synthetic credential fixture",
  )
  await Effect.runPromise(client.files.mkdir(join(scratch, "dir")))
  await Effect.runPromise(client.files.move(file, join(scratch, "dir", "text")))
  assert.deepEqual(await Effect.runPromise(client.files.list(join(scratch, "dir"))), [{ name: "text", type: "file" }])
  assert.equal((await Effect.runPromise(client.files.read(file).pipe(Effect.flip)))._tag, "Environment.NotFound")
  assert.equal(
    (await Effect.runPromise(client.files.write(join(outside, "before"), Buffer.from("no")).pipe(Effect.flip))).cause
      .code,
    "EPERM",
  )
  const fifo = join(scratch, "pending-read")
  assert.equal(spawnSync("/usr/bin/mkfifo", [fifo]).status, 0)
  const reading = Effect.runPromise(fs.readFileString(fifo))
  await client.revise({ revision: 1, profile: input.revision })
  await writeFile(fifo, "old worker completed")
  assert.equal(await reading, "old worker completed")
  await Effect.runPromise(client.files.write(join(outside, "after"), Buffer.from("new scope")))
  assert.equal(await readFile(join(outside, "after"), "utf8"), "new scope")
  const dead = children.at(-1)!
  const exited = once(dead, "exit")
  dead.kill("SIGKILL")
  await exited
  await Effect.runPromise(client.files.write(join(outside, "recovered"), Buffer.from("one retry")))
  assert.equal(children.length, 3)
  const again = children.at(-1)!
  const againExited = once(again, "exit")
  again.kill("SIGKILL")
  await againExited
  await rename(join(scratch, "execution-file-worker.js"), join(scratch, "worker-unavailable.js"))
  const unavailable = await Effect.runPromise(client.files.read(credential).pipe(Effect.flip))
  assert.equal(unavailable._tag, "Environment.Failed")
  assert.equal(unavailable.cause.message, "file worker unavailable")
  assert.equal(children.length, 4)
  await rename(join(scratch, "worker-unavailable.js"), join(scratch, "execution-file-worker.js"))
} finally {
  client.close()
  await runtime.dispose()
}
console.log("file worker verified")
