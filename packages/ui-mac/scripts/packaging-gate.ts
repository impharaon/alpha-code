// R-07 (DESIGN-desktop-build-and-delivery-tiers §4.7, AC-07): the packaging gate's executor.
//
// Pure build leaf: Node standard library only. It must stay free of every core / util / src/main import (static,
// dynamic or type-only) so that the dedicated serial packaging runner in `.gate-tests` is reached by build-input
// changes only, never by ordinary business code. Every real step runs as an argv subprocess:
//   · node-config      — a plain Node (not Bun) process loads the real electron.vite.config.ts through electron-vite's
//                        public loadConfigFromFile; no build, no download.
//   · unsigned-package — PR: `bun run build` then `package:mac --dir --publish never` with Developer ID signing and
//                        notarization isolated away, inside a clean-tree invariant (porcelain empty before and after);
//                        then the packaged app's fenced Node runtime (#1891) under its baked-in runAsNode fuse.
//   · signed-fence     — nightly: the packaged S9 Plan B fence harness under CODEPUPPY_TEST_SIGNED_FENCE=1.
//   · notarization     — nightly: the signed, notarized production package, then stapler/codesign verification.
// A missing Mac / signing identity / notary credential is a named skip, never a pass; once present, a failure is red.
import { spawnSync } from "node:child_process"
import { existsSync, readdirSync, rmSync } from "node:fs"
import { join } from "node:path"

/** Channel and environment the main build is configured for (electron.vite.config.ts: OPENCODE_CHANNEL / ALPHA_ENV). */
export type BuildChannel = "dev" | "beta" | "prod"
export type BuildEnvironment = "dev" | "staging" | "prod"

export type PackagingGateMode = "pr" | "nightly"
export type PackagingGateStep = "node-config" | "unsigned-package" | "signed-fence" | "notarization"
export type PackagingGateResult = { step: PackagingGateStep; artifact?: string } & (
  | { status: "passed" }
  | { status: "failed"; detail: string; code?: string }
  | { status: "skipped"; reason: "non-macos" | "missing-signing-identity" | "missing-notary-credentials" }
)

export class PackagingGateError extends Error {
  constructor(
    readonly code: "node-config-load" | "dirty-tree" | "command-failed",
    message: string,
  ) {
    super(message)
    this.name = "PackagingGateError"
  }
}

/** electron-vite writes its transpiled config next to the source; .gitignore declares the same pattern up front. */
const CONFIG_TIMESTAMP = /\.vite\.config\.[^/]*\.timestamp-/

// Runs in a plain Node process (cwd = packageDir, so the bare specifier resolves from the package's node_modules).
const LOAD_CONFIG = `
const { loadConfigFromFile } = await import("electron-vite")
const loaded = await loadConfigFromFile({ command: "build", mode: "production" }, process.argv[1], process.cwd())
if (!loaded || !loaded.config || !loaded.config.main || !loaded.config.preload || !loaded.config.renderer)
  throw new Error("electron.vite.config.ts did not produce main, preload and renderer configurations")
`

/** Load the real main build configuration in an independent Node subprocess; throws PackagingGateError("node-config-load"). */
export async function checkMainBuildConfiguration(input: {
  packageDir: string
  channel: BuildChannel
  environment: BuildEnvironment
}): Promise<void> {
  const configPath = join(input.packageDir, "electron.vite.config.ts")
  const env: NodeJS.ProcessEnv = { ...process.env, OPENCODE_CHANNEL: input.channel, ALPHA_ENV: input.environment }
  // Loading must not upload anything or relax the build's strict transforms.
  for (const key of ["SENTRY_AUTH_TOKEN", "SENTRY_ORG", "SENTRY_PROJECT", "CODEPUPPY_PATCH_LENIENT"]) delete env[key]
  try {
    const result = spawnSync("node", ["--input-type=module", "--eval", LOAD_CONFIG, configPath], {
      cwd: input.packageDir,
      env,
      encoding: "utf8",
    })
    if (result.error) throw new PackagingGateError("node-config-load", `node could not be started: ${result.error.message}`)
    if (result.status !== 0)
      throw new PackagingGateError(
        "node-config-load",
        `node failed to load ${configPath} (exit ${result.status ?? result.signal}): ${tail(result.stderr)}`,
      )
  } finally {
    for (const name of readdirSync(input.packageDir))
      if (CONFIG_TIMESTAMP.test(name)) rmSync(join(input.packageDir, name), { force: true })
  }
}

/** Run the selected packaging steps; every result is reported, any failed one fails the gate. */
export async function runPackagingGate(input: {
  mode: PackagingGateMode
  packageDir: string
}): Promise<readonly PackagingGateResult[]> {
  const results: PackagingGateResult[] = []
  try {
    await checkMainBuildConfiguration({ packageDir: input.packageDir, channel: "prod", environment: "prod" })
    results.push({ step: "node-config", status: "passed" })
  } catch (error) {
    results.push(failure("node-config", error))
    return results
  }
  if (input.mode === "pr") {
    results.push(process.platform !== "darwin" ? skip("unsigned-package", "non-macos") : unsignedPackage(input.packageDir))
    return results
  }
  if (process.platform !== "darwin") {
    results.push(skip("signed-fence", "non-macos"), skip("notarization", "non-macos"))
    return results
  }
  if (!hasDeveloperIdIdentity()) {
    results.push(skip("signed-fence", "missing-signing-identity"), skip("notarization", "missing-signing-identity"))
    return results
  }
  results.push(signedFence(input.packageDir))
  results.push(hasNotaryCredentials() ? notarizedPackage(input.packageDir) : skip("notarization", "missing-notary-credentials"))
  return results
}

function unsignedPackage(packageDir: string): PackagingGateResult {
  const env = packagingEnv({ OPENCODE_CHANNEL: "prod", ALPHA_ENV: "prod", CSC_IDENTITY_AUTO_DISCOVERY: "false" })
  try {
    withCleanTree(packageDir, () => {
      run(packageDir, ["bun", "run", "build"], env)
      run(packageDir, ["bun", "run", "package:mac", "--dir", "--publish", "never"], env)
      const app = packagedApp(packageDir)
      if (!app) throw new PackagingGateError("command-failed", "package:mac produced no .app under dist/")
      // #1891: with runAsNode off, the sidecar's fence must run the bundled Node on the unpacked file worker.
      run(packageDir, ["bun", "test", "./src/main/execution-spawn-floor.test.ts", "-t", "packaged app"], {
        ...process.env,
        CODEPUPPY_TEST_PACKAGED_APP: app,
      })
    })
    return { step: "unsigned-package", status: "passed", artifact: packagedApp(packageDir) }
  } catch (error) {
    return failure("unsigned-package", error)
  }
}

function signedFence(packageDir: string): PackagingGateResult {
  try {
    run(packageDir, ["bun", "test", "--timeout", "1800000", "./src/main/process-fence-extension-packaged.test.ts"], {
      ...process.env,
      CODEPUPPY_TEST_SIGNED_FENCE: "1",
    })
    return { step: "signed-fence", status: "passed" }
  } catch (error) {
    return failure("signed-fence", error)
  }
}

function notarizedPackage(packageDir: string): PackagingGateResult {
  // The fence fixture re-signs a rewritten ASAR, so notarization is checked on this untouched production App only.
  const env = packagingEnv({ OPENCODE_CHANNEL: "prod", ALPHA_ENV: "prod", CODEPUPPY_SIGN: "1" }, { keepSigning: true })
  try {
    withCleanTree(packageDir, () => {
      run(packageDir, ["bun", "run", "build"], env)
      run(packageDir, ["bun", "run", "package:mac", "--publish", "never"], env)
    })
    const app = packagedApp(packageDir)
    if (!app) throw new PackagingGateError("command-failed", "package:mac produced no .app under dist/")
    run(packageDir, ["xcrun", "stapler", "validate", app], process.env)
    run(packageDir, ["codesign", "--verify", "--deep", "--strict", app], process.env)
    return { step: "notarization", status: "passed", artifact: app }
  } catch (error) {
    return failure("notarization", error)
  }
}

/** The build must neither need nor leave changes: porcelain (untracked included) empty before and after, even on failure. */
export function withCleanTree(packageDir: string, work: () => void) {
  const before = porcelain(packageDir)
  if (before) throw new PackagingGateError("dirty-tree", `working tree is not clean before packaging:\n${before}`)
  let workError: unknown
  try {
    work()
  } catch (error) {
    workError = error
  }
  const after = porcelain(packageDir)
  if (after) throw new PackagingGateError("dirty-tree", `packaging changed the working tree:\n${after}`)
  if (workError) throw workError
}

function porcelain(cwd: string) {
  const result = spawnSync("git", ["status", "--porcelain", "-z", "--untracked-files=all"], { cwd, encoding: "utf8" })
  if (result.status !== 0) throw new PackagingGateError("command-failed", `git status failed: ${tail(result.stderr)}`)
  return result.stdout.split("\0").filter(Boolean).join("\n")
}

/** Developer ID signing and notarization stay off unless the step asks for them; CI detection is never inherited. */
function packagingEnv(extra: NodeJS.ProcessEnv, options: { keepSigning?: boolean } = {}): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...process.env }
  delete env.GITHUB_ACTIONS
  if (!options.keepSigning)
    for (const key of Object.keys(env))
      if (/^(CODEPUPPY_SIGN|CSC_|APPLE_)/.test(key)) delete env[key]
  return { ...env, ...extra }
}

function hasDeveloperIdIdentity() {
  const result = spawnSync("security", ["find-identity", "-v", "-p", "codesigning"], { encoding: "utf8" })
  return result.status === 0 && result.stdout.includes("Developer ID Application")
}

/** electron-builder's notarization credentials: API key, Apple ID, or a keychain profile. */
function hasNotaryCredentials() {
  const env = process.env
  return (
    !!(env.APPLE_API_KEY && env.APPLE_API_KEY_ID && env.APPLE_API_ISSUER) ||
    !!(env.APPLE_ID && env.APPLE_APP_SPECIFIC_PASSWORD && env.APPLE_TEAM_ID) ||
    !!env.APPLE_KEYCHAIN_PROFILE
  )
}

/** The packaged .app under dist/mac*; release:cut and the gate read the same location. */
export function packagedApp(packageDir: string): string | undefined {
  const dist = join(packageDir, "dist")
  if (!existsSync(dist)) return
  for (const dir of readdirSync(dist).filter((name) => name.startsWith("mac")).sort()) {
    const app = readdirSync(join(dist, dir)).find((name) => name.endsWith(".app"))
    if (app) return join(dist, dir, app)
  }
}

/** argv subprocess with inherited output; any non-zero exit is a command-failed error. */
export function run(cwd: string, argv: string[], env: NodeJS.ProcessEnv) {
  const result = spawnSync(argv[0]!, argv.slice(1), { cwd, env, stdio: ["ignore", "inherit", "inherit"] })
  if (result.error) throw new PackagingGateError("command-failed", `${argv.join(" ")}: ${result.error.message}`)
  if (result.status !== 0)
    throw new PackagingGateError("command-failed", `${argv.join(" ")} exited ${result.status ?? result.signal}`)
}

function failure(step: PackagingGateStep, error: unknown): PackagingGateResult {
  if (error instanceof PackagingGateError) return { step, status: "failed", detail: error.message, code: error.code }
  return { step, status: "failed", detail: error instanceof Error ? error.message : String(error) }
}

function skip(step: PackagingGateStep, reason: Extract<PackagingGateResult, { status: "skipped" }>["reason"]): PackagingGateResult {
  return { step, status: "skipped", reason }
}

function tail(text: string | undefined) {
  return (text ?? "").trim().split("\n").slice(-20).join("\n")
}
