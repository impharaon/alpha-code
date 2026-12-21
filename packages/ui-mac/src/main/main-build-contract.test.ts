// Integration layer: Node config loading and filesystem-backed build wiring; no engine build.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { mergeConfig } from "vite"
import { createMainBuildContext, createMainBuildContract, mainBuildForBun, mainBuildForVite, readMainBuildContext } from "../../scripts/main-build-contract"
import { CONNECTOR_LAUNCHER_BUILD_DIR } from "../shared/connector-launchers-manifest"

const packageDir = resolve(import.meta.dir, "../..")
// Actual package metadata and scanner sources are the fixtures; no invented dependency format.
const context = createMainBuildContext(packageDir, "production", { ALPHA_ENV: "prod", OPENCODE_CHANNEL: "beta", CODEPUPPY_TARGET_ARCH: "arm64" })
const request = { context, entrypoints: { index: "src/main/index.ts" }, outDirectory: join(packageDir, "out/main"), engine: { kind: "built-engine" as const } }

test("Vite and Bun share main definitions, externals, source aliases and virtual modules", () => {
  const contract = createMainBuildContract(request)
  const vite = mainBuildForVite(request)
  const bun = mainBuildForBun(request)
  expect(vite.define).toEqual(contract.define)
  expect(bun.define).toEqual(contract.define)
  expect(bun.external).toEqual(contract.external)
  expect(vite.resolve?.alias).toEqual(contract.aliases)
  expect(vite.build?.externalizeDeps).toBe(false)
  expect(contract.external).not.toContain("@codepuppy/kernel")
  expect(contract.external).not.toContain("@codepuppy/contracts-consumer")
  // #1882 R2 Blocker: test the externals as Rollup sees them after electron-vite's preset merges its own array with ours
  // (Vite mergeConfig concatenates arrays; Rollup's matcher only compares strings and tests regexps, never calls a function).
  const merged = mergeConfig({ build: { rollupOptions: { external: ["electron", /^electron\/.+/] } } }, { build: vite.build! }) as { build: { rollupOptions: { external: unknown[] } } }
  const ids = merged.build.rollupOptions.external
  expect(ids.every((item) => typeof item === "string" || item instanceof RegExp)).toBe(true)
  const external = (id: string) => ids.some((item) => (typeof item === "string" ? item === id : (item as RegExp).test(id)))
  for (const id of ["electron", "electron-log/main", "electron-updater", "@lydell/node-pty-darwin-arm64", "@lydell/node-pty-darwin-arm64/build/Release/pty.node"])
    expect([id, external(id)]).toEqual([id, true])
  expect(external("@codepuppy/kernel/agent")).toBe(false)
  expect(external("electron-updater-extra")).toBe(false)
  expect(contract.virtualModules["virtual:opencode-server"]).toEqual({ kind: "file", path: join(packageDir, "dist-engine/engine.mjs"), external: false })
  expect(contract.virtualModules["virtual:codepuppy-shell-scan"].kind).toBe("source")
  expect(bun.banner).toBe(contract.banner)
})

// #1891: the bundled Node launcher runs node entries from app.asar.unpacked, where neither chunks nor node_modules exist.
test("a node entry builds into one file that the bundled Node launcher runs with nothing beside it", async () => {
  const node = join(packageDir, CONNECTOR_LAUNCHER_BUILD_DIR, "mac-arm64", "node/bin/node")
  expect(existsSync(node), "run bin/setup (scripts/native-prepare.sh prebuilds the connector launchers)").toBe(true)
  const root = mkdtempSync(join(tmpdir(), "main-build-node-entry-"))
  try {
    // A private packaged-engine fixture, not built-engine: built-engine copies the shared dist-engine/assets, which the engine
    // build tests delete and rewrite while the gate runs files in parallel (ENOENT lstat dist-engine/assets). The node entry
    // does not depend on which engine the main bundle carries.
    const main = join(root, "main")
    mkdirSync(join(main, "chunks"), { recursive: true })
    writeFileSync(join(main, "chunks/engine-fixture.js"), "")
    const out = join(root, "out")
    mkdirSync(out)
    const vite = mainBuildForVite({ ...request, outDirectory: main, engine: { kind: "packaged-engine", mainDirectory: main }, nodeEntrypoints: { "execution-file-worker": "src/main/execution-file-worker.ts" } })
    const plugin = (vite.plugins as unknown as { writeBundle(options: { dir: string }): Promise<void> }[])[0]!
    await plugin.writeBundle({ dir: out })
    expect(readdirSync(out).sort()).toEqual(["build-context.json", "execution-file-worker.js"])
    const isolated = join(root, "isolated")
    mkdirSync(isolated)
    cpSync(join(out, "execution-file-worker.js"), join(isolated, "execution-file-worker.js"))
    const run = spawnSync(node, ["--no-warnings", join(isolated, "execution-file-worker.js")], { input: "", cwd: isolated })
    expect(run.status, String(run.stderr)).toBe(0)
    // Its only output is the length-prefixed { ready: true } frame (execution-file-protocol), in that Node's own v8 encoding.
    const ready = spawnSync(node, ["-e", 'process.stdout.write(require("node:v8").serialize({ ready: true }))']).stdout
    expect(run.stdout.readUInt32BE(0)).toBe(ready.length)
    expect(Buffer.compare(run.stdout.subarray(4), ready)).toBe(0)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
}, 60_000)

test("packaged entries preserve context and require exactly one production engine chunk", () => {
  const root = mkdtempSync(join(tmpdir(), "main-build-contract-"))
  try {
    const main = join(root, "main")
    mkdirSync(join(main, "chunks"), { recursive: true })
    const { packageDir: ignored, ...persisted } = context
    writeFileSync(join(main, "build-context.json"), JSON.stringify(persisted))
    expect(readMainBuildContext(packageDir, main)).toEqual(context)
    const packaged = { ...request, outDirectory: main, engine: { kind: "packaged-engine" as const, mainDirectory: main } }
    expect(() => createMainBuildContract(packaged)).toThrow("Expected one packaged engine chunk")
    writeFileSync(join(main, "chunks/engine-fixture.js"), "")
    expect(createMainBuildContract(packaged).virtualModules["virtual:opencode-server"]).toEqual({ kind: "file", path: "./chunks/engine-fixture.js", external: true })
    expect(createMainBuildContract(packaged).define).toEqual(createMainBuildContract(request).define)
    writeFileSync(join(main, "chunks/engine-second.js"), "")
    expect(() => createMainBuildContract(packaged)).toThrow("Expected one packaged engine chunk")
    writeFileSync(join(main, "build-context.json"), "{}")
    expect(() => readMainBuildContext(packageDir, main)).toThrow()
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test("all four build entries consume the main contract without copied definitions", () => {
  const entries = [
    readFileSync(join(packageDir, "electron.vite.config.ts"), "utf8"),
    readFileSync(join(packageDir, "scripts/document-quality/electron.vite.config.ts"), "utf8"),
    readFileSync(join(packageDir, "src/main/process-fence-extension-packaged.cases.ts"), "utf8"),
    readFileSync(join(packageDir, "native/codepuppy-fence/test/packaged-window-build.ts"), "utf8"),
  ]
  for (const source of entries) {
    expect(source).toContain("main-build-contract")
    expect(source).not.toMatch(/\b(?:define|external)\s*:/)
    expect(source).not.toMatch(/@codepuppy\/kernel|@lydell\/node-pty/)
  }
})

// `#2042`: the shared test selector reads a quoted path in a module as a read of that file (resolved against the
// module's directory). electron.vite.config.ts is a declared input of the packaging gate (.gate-tests `reads`), so a
// quoted app source path in it made every module an entrypoint imports select the packaging gate. The entry table
// lives in scripts/app-entrypoints.ts, where package-root paths name no file.
test("electron.vite.config.ts quotes no path that names an app source file (entries come from scripts/app-entrypoints.ts)", () => {
  const source = readFileSync(join(packageDir, "electron.vite.config.ts"), "utf8").replace(/\/\/[^\n]*|\/\*[\s\S]*?\*\//g, "")
  const quoted = [...source.matchAll(/["'`]([^"'`\r\n]*)["'`]/g)].map((m) => m[1])
  expect(quoted.length, "no quoted strings parsed: the check would pass vacuously").toBeGreaterThan(0)
  const src = join(packageDir, "src")
  const named = quoted.filter((q) => {
    const path = resolve(packageDir, q)
    return (path === src || path.startsWith(`${src}/`)) && existsSync(path)
  })
  expect(named, "these quoted paths name app source files; move them to scripts/app-entrypoints.ts").toEqual([])
  expect(source).toContain("./scripts/app-entrypoints")
})

test("pure Node ESM loads production and document-quality configs in an isolated copy", () => {
  const root = mkdtempSync(join(tmpdir(), "main-build-node-"))
  try {
    // Copy the real configs and helpers; sibling sources stay read-only via symlinks.
    cpSync(join(packageDir, "scripts"), join(root, "scripts"), { recursive: true })
    cpSync(join(packageDir, "electron.vite.config.ts"), join(root, "electron.vite.config.ts"))
    cpSync(join(packageDir, "package.json"), join(root, "package.json"))
    symlinkSync(join(packageDir, "node_modules"), join(root, "node_modules"))
    symlinkSync(join(packageDir, "src"), join(root, "src"))
    // Use the original scanner module so its own source coordinates remain intact.
    rmSync(join(root, "scripts/package-manager-build.ts"))
    symlinkSync(join(packageDir, "scripts/package-manager-build.ts"), join(root, "scripts/package-manager-build.ts"))
    const result = spawnSync("node", ["--input-type=module", "-e", `
      import { loadConfigFromFile } from ${JSON.stringify(join(packageDir, "node_modules/electron-vite/dist/index.js"))};
      for (const path of ["electron.vite.config.ts", "scripts/document-quality/electron.vite.config.ts"]) {
        const result = await loadConfigFromFile({ command: "build", mode: "production" }, ${JSON.stringify(root)} + "/" + path, ${JSON.stringify(root)});
        if (!result?.config.main || result.config.main.define["import.meta.env.PROD"] !== "true") throw new Error(path);
      }
    `], { encoding: "utf8", env: { ...process.env, ALPHA_ENV: "prod", OPENCODE_CHANNEL: "beta", CODEPUPPY_TARGET_ARCH: "arm64", NODE_ENV_ELECTRON_VITE: "production" } })
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
