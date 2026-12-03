import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { cpSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"

// #1895: both producer pins are commit-bound; exercise the platform one (the web one shares the code path).
const packageRoot = resolve(import.meta.dir, "..")
const VENDOR = "vendor/alpha-platform"
const LOCK = "alpha-platform.lock.json"
const baseline = JSON.parse(readFileSync(join(packageRoot, LOCK), "utf8")) as { repo: string; commit: string }
const sources = ["CODEPUPPY_PLATFORM_CONTRACT_SOURCE", "CODEPUPPY_WEB_CONTRACT_SOURCE"]
let temporary: string
let pkg: string
beforeEach(() => {
  temporary = realpathSync(mkdtempSync(join(tmpdir(), "vendor-degradation-")))
  pkg = join(temporary, "contracts-consumer")
  cpSync(join(packageRoot, "scripts"), join(pkg, "scripts"), { recursive: true })
  cpSync(join(packageRoot, "vendor"), join(pkg, "vendor"), { recursive: true })
  cpSync(join(packageRoot, "src/types.generated.ts"), join(pkg, "src/types.generated.ts"))
  for (const lock of [LOCK, "alpha-web.lock.json"]) cpSync(join(packageRoot, lock), join(pkg, lock))
})
afterEach(() => rmSync(temporary, { recursive: true, force: true }))
function run(args = ["--check"], extra: Record<string, string> = {}) {
  const environment = { ...process.env, ...Object.fromEntries(sources.map(key => [key, "/nonexistent-vendor-test"])), ...extra }
  if (!("GITHUB_ACTIONS" in extra)) delete environment.GITHUB_ACTIONS
  const result = Bun.spawnSync([process.execPath, join(pkg, "scripts/vendor-codepuppy-contracts.ts"), ...args], { cwd: pkg, env: environment })
  return { code: result.exitCode, out: result.stdout.toString(), error: result.stderr.toString() }
}

describe("vendor verification without a producer checkout", () => {
  test("untampered vendored bytes still pass", () => { expect(run()).toMatchObject({ code: 0, error: "" }) })
  test("degradation identifies the unverified producer pin", () => {
    const result = run()
    expect(result.code).toBe(0)
    expect(result.out.split("\n").some(line => line.includes(`against ${LOCK}`) && line.includes(`no staged checkout of ${baseline.repo}@${baseline.commit}`))).toBe(true)
    expect(result.out).toContain("PROVENANCE NOT VERIFIED this run")
  })
  test("GitHub Actions receives a visible degradation annotation", () => {
    expect(run(undefined, { GITHUB_ACTIONS: "true" }).out).toContain(`::warning title=PROVENANCE NOT VERIFIED (${baseline.repo})::`)
    expect(run().out).not.toContain("::warning")
  })
  test("changed vendored bytes fail their locked digest", () => {
    const relative = "contracts/v1/video-understanding.schema.json"
    const file = join(pkg, VENDOR, relative)
    writeFileSync(file, readFileSync(file, "utf8") + "\n")
    const result = run()
    expect(result.code).not.toBe(0)
    expect(result.error).toContain("vendored contract hash mismatch: " + relative)
  })
  test.each(["repo", "commit"])("the lock cannot replace the approved producer %s", field => {
    const file = join(pkg, LOCK)
    const value = JSON.parse(readFileSync(file, "utf8"))
    value[field] = field === "repo" ? "other/producer" : "0".repeat(40)
    writeFileSync(file, JSON.stringify(value))
    const result = run()
    expect(result.code).not.toBe(0)
    expect(result.error).toContain("approved immutable commit")
  })
  // C2: the generated types are a pure function of the vendored schemas; a hand edit turns --check red.
  test("a hand-edited generated type file fails the check", () => {
    const file = join(pkg, "src/types.generated.ts")
    writeFileSync(file, readFileSync(file, "utf8").replace("export type ApiErrorV1 = {", "export type ApiErrorV1 = {\n  hand_edited?: true"))
    const result = run()
    expect(result.code).not.toBe(0)
    expect(result.error).toContain("src/types.generated.ts is stale or hand-edited")
  })
  test("writing a lock still requires its actual producer checkout", () => {
    const result = run([])
    expect(result.code).not.toBe(0)
    expect(result.error).toContain("required producer checkout is unavailable")
  })
})
