import { expect, test } from "bun:test"
import { resolve } from "node:path"

// Integration layer: Electron is substituted only in the existing isolated IPC harness.
// The literal path keeps all child cases reachable by the affected-test selector.
test("real extension IPC preserves installation behavior and exposes degraded read-only failures", async () => {
  const child = Bun.spawn([process.execPath, "test", resolve(import.meta.dir, "../../test-component/ext-install-catalog-result.cases.ts"), "--timeout", "120000"], { cwd: resolve(import.meta.dir, "../.."), stdout: "pipe", stderr: "pipe", env: process.env })
  const timer = setTimeout(() => child.kill(), 110000)
  try {
    const [stdout, stderr, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    expect(code, stdout + stderr).toBe(0)
    expect(stdout + stderr).toMatch(/\b35 pass\b/)
    expect(stdout + stderr).toMatch(/\b0 fail\b/)
  } finally { clearTimeout(timer) }
}, 120000)
