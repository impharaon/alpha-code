// A kept engine is used again only while it is the engine of this checkout, and as it was built.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { buildInputs, isKept, keep } from "../../../scripts/native-sdk-probe/managed-engine"

test("a change of the sources, of the plugin or of the engine itself asks for a new build", () => {
  const checkout = mkdtempSync(join(tmpdir(), "kept-engine-"))
  try {
    const git = (...args: string[]) => expect(spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@t.invalid", ...args], { cwd: checkout }).status).toBe(0)
    const source = join(checkout, "packages/a.ts")
    for (const folder of ["packages", "scripts", "out/engine/assets"]) mkdirSync(join(checkout, folder), { recursive: true })
    for (const file of ["scripts/b.ts", "bun.lock", "package.json"]) writeFileSync(join(checkout, file), "{}")
    writeFileSync(source, "one")
    git("init", "-q")
    git("add", "packages", "scripts", "bun.lock", "package.json")
    git("commit", "-qm", "one")
    const out = join(checkout, "out/engine")
    writeFileSync(join(out, "engine.mjs"), "built")
    writeFileSync(join(out, "assets/module.node"), "module")
    const plugin = join(checkout, "scripts/plugin.ts")
    const inputs = buildInputs(plugin, checkout)
    expect(isKept(out, inputs)).toBe(false)
    keep(out, inputs)
    const kept = (from = plugin) => isKept(out, buildInputs(from, checkout))
    expect(kept()).toBe(true)
    expect(kept(join(checkout, "scripts/other.ts"))).toBe(false)
    writeFileSync(source, "two")
    expect(kept()).toBe(false)
    git("commit", "-qam", "two")
    expect(kept()).toBe(false)
    writeFileSync(source, "one")
    git("commit", "-qam", "one again")
    expect(kept()).toBe(true)
    writeFileSync(join(checkout, "packages/new.ts"), "")
    expect(kept()).toBe(false)
    rmSync(join(checkout, "packages/new.ts"))
    expect(kept()).toBe(true)
    writeFileSync(join(out, "assets/module.node"), "another")
    expect(kept()).toBe(false)
  } finally {
    rmSync(checkout, { recursive: true, force: true })
  }
})
