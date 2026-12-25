import { expect, test } from "bun:test"
import { resolve } from "node:path"

// Integration: real Solid DOM components in a separate browser-global process.
test("runtime plugin consent status and quarantine controls use the production renderer", () => {
  const result = Bun.spawnSync({
    cmd: [process.execPath, "test", resolve(import.meta.dir, "../../../test-component/runtime-plugins.cases.ts")],
    cwd: resolve(import.meta.dir, "../../.."),
    env: process.env,
  })
  const output = `${result.stdout.toString()}${result.stderr.toString()}`
  if (result.exitCode !== 0) throw Error(output)
  expect({
    failed: output.match(/(\d+) fail\b/)?.[1],
    ran: Number(output.match(/(\d+) pass\b/)?.[1] ?? 0) > 0,
  }).toEqual({ failed: "0", ran: true })
}, 120_000)
