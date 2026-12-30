// The program a delegated command runs in its fence in the place of the package manager (native/codepuppy-fence/package_manager_helper.m).
// The host answers it alone, by its signature: hardened, without entitlements, and of the team that signed the application.
import { spawnSync } from "node:child_process"
import { mkdirSync } from "node:fs"
import { dirname, join } from "node:path"
import { FENCE_ADDON_ARCHS } from "./build-fence-addon"

export const PACKAGE_MANAGER_HELPER_SOURCE = join(import.meta.dirname, "../native/codepuppy-fence/package_manager_helper.m")

/** Local build uses a strict ad-hoc signature; production packaging replaces only its signing identity. */
export function buildPackageManagerHelper(out: string) {
  mkdirSync(dirname(out), { recursive: true })
  const compile = spawnSync("clang", ["-O2", "-fobjc-arc", ...FENCE_ADDON_ARCHS.flatMap((arch) => ["-arch", arch]), "-mmacosx-version-min=11.0", "-framework", "Foundation", PACKAGE_MANAGER_HELPER_SOURCE, "-o", out], { encoding: "utf8" })
  if (compile.status !== 0) throw new Error(`package-manager helper compile failed: ${compile.stderr}`)
  signPackageManagerHelper(out, "-")
  const architectures = spawnSync("lipo", ["-archs", out], { encoding: "utf8" })
  if (architectures.status !== 0 || FENCE_ADDON_ARCHS.some((arch) => !architectures.stdout.trim().split(/\s+/).includes(arch))) throw new Error("package-manager helper architecture missing")
  return out
}

const codesign = (args: string[]): { status: number | null; stderr: string } => spawnSync("codesign", args, { encoding: "utf8" })

/** What somebody signs is notarized, and Apple takes nothing without its timestamp. An ad-hoc signature (`-`) is nobody's and asks nobody for one. */
export function signPackageManagerHelper(binary: string, identity: string, keychain?: string, run = codesign) {
  const timestamp = identity === "-" ? [] : ["--timestamp"]
  const sign = run(["--force", "--sign", identity, ...timestamp, ...(keychain ? ["--keychain", keychain] : []), "--identifier", "app.codepuppy.package-manager", "--options", "runtime,restrict,kill", binary])
  if (sign.status !== 0) throw new Error(`package-manager helper signing failed: ${sign.stderr}`)
  const check = run(["--verify", "--strict", "--all-architectures", binary])
  if (check.status !== 0) throw new Error(`package-manager helper signature check failed: ${check.stderr}`)
}
