// The tests of this package run in a folder of their own, and what they and a person start by hand refuses to run without one.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { join, resolve } from "node:path"
import { isolatedEnv, testRoot } from "../../../scripts/test-isolation/env"
import { expectChildIsolatedAndRealEnvOutside, expectIsolatedProcess } from "../../../scripts/test-isolation/guard"

const repo = resolve(import.meta.dir, "../../..")
const ENTRIES = ["parity.ts", "verify-t12.ts", "live/run.ts", "live/check.ts"].map((name) => join("scripts/native-sdk-probe", name)).concat("docs/verification/2026-12-24-t07-engine-model-seam/probe/seam.ts")
const start = (entry: string, env: Record<string, string>) => spawnSync(process.execPath, [join(repo, entry)], { cwd: testRoot(), env, encoding: "utf8", timeout: 20_000 })

test("the tests run in a folder of their own", () => {
  expectIsolatedProcess()
  expectChildIsolatedAndRealEnvOutside()
})

test("no entry of the harness starts without a home of its own", () => {
  const isolated = { ...isolatedEnv(), OPENCODE_TEST_HOME: testRoot() }
  const wrong: Array<[Record<string, string>, string]> = [
    [isolatedEnv(), "OPENCODE_TEST_HOME names no folder"],
    [{ ...isolated, OPENCODE_TEST_HOME: "relative" }, "OPENCODE_TEST_HOME names no folder"],
    ...["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"].flatMap((name): Array<[Record<string, string>, string]> => {
      const { [name]: _, ...without } = isolated
      return [[without, `${name} is not inside`], [{ ...isolated, [name]: "/elsewhere" }, `${name} is not inside`]]
    }),
  ]
  for (const entry of ENTRIES) {
    const { status, stderr } = start(entry, wrong[0]![0])
    expect([entry, status, stderr.includes("Not started: " + wrong[0]![1])]).toEqual([entry, 1, true])
  }
  for (const [env, why] of wrong) expect(start(ENTRIES[2]!, env).stderr).toContain(why)
  // With one it starts, and asks for its arguments.
  expect(start(ENTRIES[2]!, isolated).stderr).toContain("--profile is needed")
})
