import { expect, test } from "bun:test"
import { join } from "node:path"

// Scenario/nightly: actual engine/schema/session producer plus pinned Electron backup and reload.
test("real engine session WAL migration and independent continuation", async () => {
  const child = Bun.spawn([process.execPath, "test", "--timeout", "60000", join(import.meta.dir, "engine-data-migration.engine.cases.ts")], { cwd: join(import.meta.dir, "../.."), env: process.env, stdout: "pipe", stderr: "pipe" })
  const [out, err, exit] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
  if (exit !== 0) console.error(out, err)
  expect(exit).toBe(0)
  expect(out).toContain("PASS actual engine WAL tail")
}, 90_000)
