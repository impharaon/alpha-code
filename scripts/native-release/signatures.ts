// How the programs of a released application are signed, what each of them may do, and why a signed one is not as it should be.
import { readFileSync } from "node:fs"
import { basename, join } from "node:path"
import { signPackageManagerHelper } from "../../packages/ext/scripts/build-package-manager-helper.ts"
import { bundleFiles, programsOf } from "../native-package/bundle-files"
import { APP_IDS, ENGINE_DIRECTORY, ENGINE_FILES, SERVICE_PROGRAMS, type Channel } from "../native-package/candidate"
import { repository } from "../native-package/engine-runtime"
import { APPLE_TEAM_ID, parseMacSigningOutputs } from "../native-package/release-manifest"
import { AD_HOC, ask, type Tools } from "./steps"

const entitlements = (name: string) => join(repository, "packages/ext/resources", `${name}-entitlements.plist`)
/**
 * What a program may do although it is hardened, by its place in the engine: that of every candidate (`ALLOWED` in `services.ts`). No
 * other gets anything. They load only what is signed by the same team, and write no code while they run.
 */
export const ENTITLEMENTS: Readonly<Record<string, string>> = {
  [ENGINE_FILES.node]: entitlements("connector-node"),
  [SERVICE_PROGRAMS.computerDriver]: entitlements("cua-driver"),
}
export const APP_ENTITLEMENTS = join(import.meta.dirname, "app-entitlements.plist")
/** How the helper of the package managers is hardened (`signPackageManagerHelper`); every other program is `runtime`. */
const HELPER_FLAGS = ["runtime", "restrict", "kill"]

interface Program {
  /** As it is spoken of. */
  name: string
  path: string
  flags: readonly string[]
  entitlements?: string
  identifier?: string
}

/** Everything in `app` that is signed, the application itself last. None lies in another but in the application. */
function programsIn(app: string, channel: Channel): Program[] {
  const own = `Contents/MacOS/${basename(app, ".app")}`
  const inside = programsOf(bundleFiles(app)).flatMap(({ path }): Program[] => {
    if (path === own) return []
    const name = path.replace(`${ENGINE_DIRECTORY}/`, "")
    return [{ name, path: join(app, path), flags: name === ENGINE_FILES.packages ? HELPER_FLAGS : ["runtime"], entitlements: ENTITLEMENTS[name] }]
  })
  return [...inside, { name: basename(app), path: app, flags: ["runtime"], entitlements: APP_ENTITLEMENTS, identifier: APP_IDS[channel] }]
}

function signOne({ name, path, entitlements, identifier }: Program, identity: string, tools: Tools) {
  // The host answers this one by the signature its own builder gives it, and by no other.
  if (name === ENGINE_FILES.packages) {
    return signPackageManagerHelper(path, identity, undefined, (args) => {
      const { exitCode, err } = tools.run("codesign", ...args)
      return { status: exitCode, stderr: err }
    })
  }
  ask(tools, `signing ${name}`, "codesign", "--force", "--sign", identity, "--options", "runtime", identity === AD_HOC ? "--timestamp=none" : "--timestamp",
    ...(identifier ? ["--identifier", identifier] : []), ...(entitlements ? ["--entitlements", entitlements] : []), path)
}

/** Signs what lies in `app`, then lets `seal` write down what it became, and signs the application around it last. Returns what it signed. */
export async function signAll(app: string, channel: Channel, identity: string, tools: Tools, seal: () => Promise<void>) {
  const programs = programsIn(app, channel)
  for (const program of programs.slice(0, -1)) signOne(program, identity, tools)
  await seal()
  for (const program of programs.slice(-1)) signOne(program, identity, tools)
  return programs.map((program) => program.name)
}

/** What the text of an entitlements file allows. */
const rights = (plist: string) => [...plist.matchAll(/<key>([^<]+)<\/key>\s*<(\w+)/g)].map(([, key, value]) => (value === "true" ? key! : `${key} (${value})`)).sort()

/** Why a program of `app` is not signed as a release of `identity` has to be, each by its name. */
export function signatureProblems(app: string, channel: Channel, identity: string, tools: Tools): string[] {
  const adHoc = identity === AD_HOC
  const team = adHoc ? "not set" : APPLE_TEAM_ID
  return programsIn(app, channel).flatMap(({ name, path, flags, entitlements, identifier }) => {
    const held = tools.run("codesign", "--verify", "--strict", "--all-architectures", path)
    const { out, err } = tools.run("codesign", "-dvvv", "--entitlements", "-", "--xml", path)
    const said = (key: string) => err.match(new RegExp(`^${key}=(.*)$`, "m"))?.[1]
    const has = err.match(/^CodeDirectory .*\bflags=0x[0-9a-f]+\(([^)]*)\)/m)?.[1]?.split(",") ?? []
    const [may, should] = [rights(out), entitlements ? rights(readFileSync(entitlements, "utf8")) : []]
    return [
      ...(held.exitCode === 0 ? [] : [`its signature does not hold: ${held.err.trim()}`]),
      ...flags.filter((flag) => !has.includes(flag)).map((flag) => (flag === "runtime" ? "it has no hardened runtime" : `it is not signed with ${flag}`)),
      ...(said("TeamIdentifier") === team ? [] : [`its team is ${said("TeamIdentifier") ?? "missing"}, and has to be ${team}`]),
      ...(adHoc || /^Authority=Developer ID Application: /m.test(err) ? [] : ["no Developer ID signed it"]),
      ...(adHoc || said("Timestamp") ? [] : ["it has no timestamp of Apple"]),
      ...(may.join() === should.join() ? [] : [`it may ${may.join(", ") || "nothing"}, and has to be allowed ${should.join(", ") || "nothing"}`]),
      ...(identifier && said("Identifier") !== identifier ? [`it calls itself ${said("Identifier")}, and has to be ${identifier}`] : []),
    ].map((problem) => `${name}: ${problem}`)
  })
}

/** What macOS says of the application as a whole, as a manifest gives it. A tool that refuses answers with that. */
export function macSigning(app: string, tools: Tools) {
  const [signature, asked] = [tools.run("codesign", "-dvvv", app), tools.run("spctl", "-a", "-vv", app)]
  return parseMacSigningOutputs(`${signature.out}${signature.err}`, `${asked.out}${asked.err}`, tools.run("xcrun", "stapler", "validate", app).exitCode)
}
