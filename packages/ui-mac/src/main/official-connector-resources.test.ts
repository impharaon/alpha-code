import { expect, test } from "bun:test"
import { resolve } from "node:path"

// Integration: the existing actual keychain-boundary fixture exercises production resource IO.
test.skipIf(process.platform !== "darwin")("official resources retain private ciphertext and the read-only DBHub template", () => {
  const result = Bun.spawnSync({
    cmd: [process.execPath, "test", "--test-name-pattern", "^encrypted HOME,", resolve(import.meta.dir, "../../test-component/official-connectors.cases.ts")],
    cwd: resolve(import.meta.dir, "../.."), env: process.env,
  })
  const output = `${result.stdout.toString()}${result.stderr.toString()}`
  expect(result.exitCode, output).toBe(0)
  expect(output).toMatch(/\b1 pass\b/)
  expect(output).toMatch(/\b0 fail\b/)
}, 120_000)
