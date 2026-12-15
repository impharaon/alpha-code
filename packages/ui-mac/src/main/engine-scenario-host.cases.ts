// Scenario hosts keep each mock/global-mutating cases file in its own child process.
import { expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { join } from "node:path"
import { isInside, testRoot } from "../../../../scripts/test-isolation/env"
import { restoreWritable } from "./packages-store"

type Host = { title: string; cases: string; pass: number; args?: string[]; cwd?: string; timeout: number }

/**
 * A cases child's own temp directory (its TMPDIR), inside the test-isolation root. The package store seals what an engine installed
 * read-only (packages-store trees.ts), so a tree it left cannot be removed as it is (ENOTEMPTY). `release`, called once the child that
 * sealed it has exited, makes only this directory writable again and removes it. Nothing else is touched: under OPENCODE_TEST_HOME the
 * process TMPDIR is the system one, shared with other runs.
 */
export function childTemp(): { dir: string; release(): void } {
  const dir = mkdtempSync(join(testRoot(), "t"))
  return {
    dir,
    release() {
      if (!isInside(testRoot(), dir)) throw new Error(`refusing to restore permissions outside the test-isolation root ${testRoot()}: ${dir}`)
      restoreWritable(dir)
      rmSync(dir, { recursive: true, force: true })
    },
  }
}

export function engineScenario(host: Host, spawn: (env: Record<string, string | undefined>) => Bun.Subprocess<"ignore", "pipe", "pipe">) {
  test.each([host])(
    "$title",
    async ({ pass, timeout }) => {
      const temp = childTemp()
      const [stdout, stderr, exitCode] = await (async () => {
        try {
          const child = spawn({ ...process.env, TMPDIR: temp.dir })
          const guard = setTimeout(() => child.kill(), timeout)
          const result = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
          clearTimeout(guard)
          return result
        } finally {
          temp.release()
        }
      })()
      const output = `${stdout}${stderr}`
      expect(exitCode, output).toBe(0)
      expect(output.match(/^\s*(\d+) fail$/m)?.[1], output).toBe("0")
      expect(output.match(/^\s*(\d+) pass$/m)?.[1], output).toBe(String(pass))
      expect(output.match(/Ran \d+ tests? across (\d+) files?/)?.[1], output).toBe("1")
    },
    660_000,
  )
}
