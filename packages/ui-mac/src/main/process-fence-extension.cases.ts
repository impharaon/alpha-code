// Scheme B replaces X1 token issuance: the unfenced engine publishes a profile revision only after
// the new sandboxed file worker is ready. Existing children retain their original kernel profile.
import { beforeAll, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdirSync, readdirSync, readFileSync, realpathSync, symlinkSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { dirname, join } from "node:path"
import { renderProcessFenceProfile, resolveEngineRoots } from "../../../ext/host/main/process-fence-profile"

const run = process.env.CODEPUPPY_EXTENSION_TEST_ROOT!
const A = join(run, "A"),
  B = join(run, "Project"),
  C = join(run, "C")
const require = createRequire(import.meta.url)
let report: {
  engine: boolean
  before: string[]
  after: string[]
  old: string
  alive: boolean
  paths: string[]
  files: string[]
  stale: boolean
}

beforeAll(async () => {
  for (const directory of [A, B, C, join(run, "home"), join(run, "state")]) mkdirSync(directory, { recursive: true })
  symlinkSync(B, join(run, "alias"))
  symlinkSync(C, join(B, "escape"))
  symlinkSync(B, join(C, "entrance"))
  const profile = (workspaces: string[]) =>
    renderProcessFenceProfile({
      workspaces,
      codepuppyGlobalRoot: join(run, "state"),
      userDataPath: join(run, "userData"),
      stateHome: join(run, "state"),
      roots: resolveEngineRoots({}, join(run, "home")),
      egressProxyPort: 59999,
      homebrewFence: [],
      configFence: [],
      credentialStores: [],
    })
  const driver = join(import.meta.dir, "../../test-fixtures/process-fence/revision-driver.ts")
  const { packageManagerScannerCode } = await import("../../../ext/scripts/package-manager-build")
  const built = await Bun.build({
    entrypoints: [driver, join(import.meta.dir, "../../../ext/host/main/execution-file-worker.ts")],
    outdir: run,
    naming: "[name].js",
    target: "node",
    format: "esm",
    plugins: [
      {
        name: "runtime-dependencies",
        setup(build) {
          build.onResolve({ filter: /^effect(?:\/.*)?$/ }, (args) => ({
            path: require.resolve(args.path),
            external: true,
          }))
          build.onResolve({ filter: /^jsonc-parser$/ }, () => ({
            path: require.resolve("jsonc-parser"),
            external: true,
          }))
          build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({
            path: "scanner",
            namespace: "scanner",
          }))
          build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({
            contents: packageManagerScannerCode(),
            loader: "ts",
          }))
        },
      },
    ],
  })
  expect(built.success, String(built.logs)).toBe(true)
  const pkg = dirname(require.resolve("electron/package.json"))
  const electron = join(pkg, "dist", readFileSync(join(pkg, "path.txt"), "utf8").trim())
  const result = spawnSync(electron, [join(run, "revision-driver.js")], {
    cwd: A,
    encoding: "utf8",
    env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" },
    timeout: 120_000,
    input: JSON.stringify({
      initial: profile([A]),
      revised: profile([A, B]),
      worker: join(run, "execution-file-worker.js"),
      B,
      C,
      paths: [
        join(B, "real.txt"),
        join(run, "alias/alias.txt"),
        join(run, "project/case.txt"),
        join(C, "entrance/inward.txt"),
        join(C, "outside.txt"),
        join(B, "escape/outward.txt"),
      ],
    }),
  })
  expect(result.status, result.stdout + result.stderr).toBe(0)
  report = JSON.parse(result.stdout.trim())
  writeFileSync(join(run, "result.json"), JSON.stringify(report, null, 2))
}, 120_000)

test("Scheme B engine stays unfenced while unapproved child writes get kernel EPERM", () => {
  expect(report.engine).toBe(true)
  expect(report.before).toEqual(["EPERM", "EPERM"])
})
test("new extension, terminal, connector and subtask children inherit approved project scope but cannot escape it", () => {
  expect(report.after).toEqual(Array(4).fill(["wrote", "EPERM"]).flat())
})
test("profile readiness never kills an existing child or expands its already-applied kernel profile", () => {
  expect(report.alive).toBe(true)
  expect(report.old).toBe("EPERM")
})
test("real, alias, inward link and volume case semantics enter the approved project; outward symlinks stay denied", () => {
  let caseResult = "ENOENT"
  try {
    if (realpathSync(join(run, "project")) === realpathSync(B)) caseResult = "wrote"
  } catch {}
  expect(report.paths).toEqual(["wrote", "wrote", caseResult, "wrote", "EPERM", "EPERM"])
})
test("file worker changes scope only after readiness and still receives kernel denial outside the revised scope", () => {
  expect(report.files).toEqual(["EPERM", "wrote", "EPERM"])
})
test("concurrent stale and duplicate revisions cannot roll back either the spawn floor or current file worker", () => {
  expect(report.stale).toBe(true)
  expect(readdirSync(C)).toEqual(["entrance"])
})
