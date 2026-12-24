// The module, the types of what calls it, and what both SDKs send and say for the same steps.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { join, resolve } from "node:path"
import { realEnv, testRoot } from "../../../scripts/test-isolation/env"

const own = resolve(import.meta.dir, "..")
const repo = resolve(own, "../..")
/** The toolchain is where the real home has it. Everything that is written goes into the folder of this test run. */
const at = (path: string) => join(realEnv().HOME, path)
const env = { CARGO_HOME: at(".cargo"), RUSTUP_HOME: at(".rustup"), NODE24: at(".cache/cp-native-u30/node24/bin/node"), ...process.env, OPENCODE_TEST_HOME: testRoot() }
const run = (program: string, args: string[]) => {
  const { status, stdout, stderr, error } = spawnSync(program, args, { cwd: own, env, encoding: "utf8", maxBuffer: 1 << 28 })
  expect(status, `${program} ${args.join(" ")}\n${error ?? ""}${stdout.slice(-6000)}${stderr.slice(-6000)}`).toBe(0)
}
const MINUTES = 60_000

test("the module keeps its order, sends once and says why it failed", () => run("cargo", ["test", "--locked"]), 10 * MINUTES)

test("what calls the module has the types of the engine", () => run(process.execPath, ["check", "--no-script", "-p", "tsconfig.json"]), 3 * MINUTES)

test("the Rust SDK sends and says what the official one does, but for the differences that are listed", () => {
  run(process.execPath, [join(repo, "scripts/native-sdk-probe/parity.ts")])
}, 10 * MINUTES)
