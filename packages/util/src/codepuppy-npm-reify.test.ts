import { afterEach, expect, test } from "bun:test"
import { mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { reifyRuntimeDependencies, RuntimeDependencyEscape, runtimePluginPolicyNames } from "./codepuppy-npm-reify.js"

const roots: string[] = []
afterEach(() => roots.splice(0).forEach((root) => rmSync(root, { recursive: true, force: true })))

// Integration: the actual opencode-skills-hub@0.0.5 distribution and registry metadata, not an invented npm archive.
test("reify uses the staging realpath and preserves the recorded npm integrity", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "runtime-npm-")))
  roots.push(root)
  const stage = join(root, "stage")
  mkdirSync(stage)
  symlinkSync(stage, join(root, "alias"))
  writeFileSync(join(stage, "package.json"), '{"private":true}')
  writeFileSync(join(stage, ".npmrc"), "ignore-scripts=false\n")
  const fixture = join(import.meta.dir, "../../ui-mac/test-fixtures/plugin-helper/opencode/npm")
  await reifyRuntimeDependencies({ dir: join(root, "alias"), add: ["file:" + join(fixture, "package.tgz")] })
  const lock = JSON.parse(readFileSync(join(stage, "package-lock.json"), "utf8"))
  const metadata = JSON.parse(readFileSync(join(fixture, "metadata.json"), "utf8"))
  expect(lock.packages["node_modules/opencode-skills-hub"].integrity).toBe(metadata.dist.integrity)
  expect(Object.keys(lock.packages).some((key) => key.startsWith("../"))).toBe(false)
})

test("policy names preserve raw scoped aliases paths and hosted Git resources", async () => {
  expect(await runtimePluginPolicyNames("@scope/name@^1")).toEqual(["@scope/name@^1", "@scope/name"])
  expect(await runtimePluginPolicyNames("alias@npm:@scope/name@1.0.0")).toEqual([
    "alias@npm:@scope/name@1.0.0",
    "alias",
    "@scope/name",
  ])
  expect(await runtimePluginPolicyNames("git+https://github.com/owner/plugin.git#" + "a".repeat(40))).toContain(
    "plugin",
  )
  expect(await runtimePluginPolicyNames("/project/@scope/plugin@v1")).toEqual(["/project/@scope/plugin@v1"])
})

// Integration: original opencode-skills-hub@0.0.5 archive; only its lifecycle script is a controlled mutation.
test("reify ignores dependency postinstall even when npmrc explicitly enables scripts", async () => {
  const { existsSync } = await import("node:fs")
  const { Arborist } = await import("@npmcli/arborist")
  const root = realpathSync(mkdtempSync(join(tmpdir(), "runtime-lifecycle-")))
  roots.push(root)
  const source = join(root, "source"),
    stage = join(root, "stage"),
    control = join(root, "control")
  for (const dir of [source, stage, control]) mkdirSync(dir)
  const unpacked = Bun.spawnSync([
    "tar",
    "-xzf",
    join(import.meta.dir, "../../ui-mac/test-fixtures/plugin-helper/opencode/npm/package.tgz"),
    "--strip-components=1",
    "-C",
    source,
  ])
  expect(unpacked.exitCode).toBe(0)
  const manifest = JSON.parse(readFileSync(join(source, "package.json"), "utf8"))
  const marker = join(root, "postinstall-ran")
  const quote = (value: string) => "'" + value.replaceAll("'", "'\\''") + "'"
  manifest.scripts = {
    ...manifest.scripts,
    postinstall:
      quote(process.execPath) + " -e " + quote(`require('node:fs').writeFileSync(${JSON.stringify(marker)}, 'ran')`),
  }
  writeFileSync(join(source, "package.json"), JSON.stringify(manifest))
  for (const dir of [stage, control]) writeFileSync(join(dir, "package.json"), '{"private":true}')
  writeFileSync(join(stage, ".npmrc"), "ignore-scripts=false\n")
  await reifyRuntimeDependencies({ dir: stage, add: ["file:" + source] })
  expect(existsSync(marker)).toBe(false)
  // Positive control: the exact same dependency really has an executable lifecycle.
  await new Arborist({ path: control, ignoreScripts: false, audit: false, progress: false }).reify({
    add: ["file:" + source],
    save: true,
  })
  expect(readFileSync(marker, "utf8")).toBe("ran")
})

test("pre-reify rejects link: and out-of-staging file: dependencies but keeps a contained tarball", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "runtime-escape-")))
  roots.push(root)
  const outside = join(root, "outside")
  mkdirSync(outside)
  writeFileSync(join(outside, "package.json"), '{"name":"outside","version":"1.0.0"}')
  let count = 0
  const stage = (name: string, deps: Record<string, string>) => {
    const dir = join(root, name + "-" + count++)
    mkdirSync(dir)
    writeFileSync(join(dir, "package.json"), JSON.stringify({ private: true, dependencies: deps }))
    return dir
  }
  for (const spec of ["link:../outside", "file:../outside", "file:" + outside, "file:../outside/package.json"])
    await expect(reifyRuntimeDependencies({ dir: stage("bad", { outside: spec }) })).rejects.toBeInstanceOf(
      RuntimeDependencyEscape,
    )
  // A symlink inside staging that points outside is an escape too.
  const linked = stage("linked", { outside: "file:./inside" })
  symlinkSync(outside, join(linked, "inside"))
  await expect(reifyRuntimeDependencies({ dir: linked })).rejects.toBeInstanceOf(RuntimeDependencyEscape)
  // Positive control: the same fixture tarball, copied inside staging, still installs.
  const fixture = join(import.meta.dir, "../../ui-mac/test-fixtures/plugin-helper/opencode/npm/package.tgz")
  const ok = stage("ok", { "opencode-skills-hub": "file:./package.tgz" })
  writeFileSync(join(ok, "package.tgz"), readFileSync(fixture))
  await reifyRuntimeDependencies({ dir: ok })
  expect(readFileSync(join(ok, "package-lock.json"), "utf8")).toContain("opencode-skills-hub")
})

test("pre-reify follows the contained local file: graph and rejects a nested escape", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "runtime-nested-")))
  roots.push(root)
  writeFileSync(join(root, "outside.tgz"), "")
  const stage = join(root, "stage")
  mkdirSync(join(stage, "sub"), { recursive: true })
  writeFileSync(join(stage, "package.json"), JSON.stringify({ private: true, dependencies: { sub: "file:./sub" } }))
  for (const nested of ["file:../../outside.tgz", "link:../../outside"]) {
    writeFileSync(join(stage, "sub", "package.json"), JSON.stringify({ name: "sub", version: "1.0.0", dependencies: { deep: nested } }))
    await expect(reifyRuntimeDependencies({ dir: stage })).rejects.toBeInstanceOf(RuntimeDependencyEscape)
  }
  // A cycle between contained packages terminates and is accepted by the pre-check (reify itself then installs it).
  mkdirSync(join(stage, "sub2"))
  writeFileSync(join(stage, "sub", "package.json"), JSON.stringify({ name: "sub", version: "1.0.0", dependencies: { sub2: "file:../sub2" } }))
  writeFileSync(join(stage, "sub2", "package.json"), JSON.stringify({ name: "sub2", version: "1.0.0", dependencies: { sub: "file:../sub" } }))
  await reifyRuntimeDependencies({ dir: stage })
})

test("pre-reify reads a contained tarball manifest and rejects its escaping dependency", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "runtime-nested-tgz-")))
  roots.push(root)
  const stage = join(root, "stage")
  const pack = join(root, "pack", "package")
  mkdirSync(stage)
  mkdirSync(pack, { recursive: true })
  writeFileSync(join(pack, "package.json"), JSON.stringify({ name: "packed", version: "1.0.0", dependencies: { deep: "file:../outside" } }))
  expect(Bun.spawnSync(["tar", "-czf", join(stage, "packed.tgz"), "-C", join(root, "pack"), "package"]).exitCode).toBe(0)
  writeFileSync(join(stage, "package.json"), JSON.stringify({ private: true, dependencies: { packed: "file:./packed.tgz" } }))
  await expect(reifyRuntimeDependencies({ dir: stage })).rejects.toBeInstanceOf(RuntimeDependencyEscape)
})
