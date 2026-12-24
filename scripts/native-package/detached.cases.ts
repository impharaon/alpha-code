// The gate in front of a candidate: a small release of the same shape, signed by a key of its own, and that release with one thing
// changed at a time. Its program leaves a mark when it runs, so a check that starts it too early is seen.
import { afterAll, expect, test } from "bun:test"
import { execFileSync, spawnSync } from "node:child_process"
import { generateKeyPairSync } from "node:crypto"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { bundleFiles, infoPlist, runtimeManifest } from "./build-candidate"
import { BUILDS, ENGINE_VERSION, type BuildId } from "./builds"
import { APP_IDS, BILL_NAME, CHANNELS, ENGINE_FILES, RUNTIME_MANIFEST, RUST_SDK_MODULE, SBOM_FILE, appBundle, bundleDigest, engineDirectory, executable, identityProblems, releaseFile } from "./candidate"
import { openCandidate, unpack } from "./detached"
import { repository } from "./engine-runtime"
import { NODE_VERSION } from "./node-runtime"
import { MANIFEST_FILE, TRUST_FILE, artifact, testTrust, writeRelease } from "./release"
import { buildSbom, type RuntimeManifest } from "./sbom"

const folder = realpathSync(mkdtempSync(join(tmpdir(), "candidate-gate-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))
const mark = join(folder, "it-ran")
const git = (...args: string[]) => execFileSync("git", args, { cwd: repository, encoding: "utf8", maxBuffer: 1 << 26 })
const [VERSION, CHANNEL] = ["1.2.3", "dev"] as const
const write = (file: string, text: string, mode = 0o644) => {
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, text, { mode })
}
const edit = (file: string, change: (text: string) => string) => {
  const was = readFileSync(file, "latin1")
  expect(change(was), file).not.toBe(was)
  writeFileSync(file, change(was), "latin1")
}

interface Other {
  /** The Cargo.lock the bill is made of. */
  billed?: (lock: string) => string
  /** The build that was asked for, when the engine is that of another one. */
  asked?: BuildId
  /** The version a part says, when it is not that of the release. */
  plist?: string
  /** Changes what the application says of itself. */
  identity?: (plist: string) => string
  runtime?: string
  bill?: string
  written?: string
  /** What `candidate.json` says beside the rest, whatever is true. */
  noted?: object
  /** Changes the manifest of the engine before anything is made of it. */
  manifest?: (manifest: RuntimeManifest) => object
}

/** Builds the release and returns its bundle. Whatever `other` changes, the signature, the digests and the bill fit what was made. */
function candidate(name: string, buildId: BuildId = "native267", other: Other = {}) {
  const out = join(folder, name)
  const bundle = join(out, appBundle(CHANNEL))
  const program = `#!/bin/sh\necho ran >> '${mark}'\n`
  write(executable(bundle), program, 0o755)
  write(join(bundle, "Contents/Info.plist"), (other.identity ?? ((plist: string) => plist))(infoPlist(CHANNEL, other.plist ?? VERSION)))
  // The engines of two builds are not the same files.
  for (const file of Object.values(ENGINE_FILES)) write(join(engineDirectory(bundle), file), `${program}# ${buildId}\n`, 0o755)
  if (BUILDS[buildId] === "rust") write(join(engineDirectory(bundle), RUST_SDK_MODULE), program)
  const sourceCommit = git("rev-parse", "HEAD").trim()
  const made = runtimeManifest(engineDirectory(bundle), { version: other.runtime ?? VERSION, buildId, sourceCommit, node: NODE_VERSION, engine: ENGINE_VERSION })
  const runtime = (other.manifest?.(made) ?? made) as RuntimeManifest
  write(join(engineDirectory(bundle), RUNTIME_MANIFEST), JSON.stringify(runtime))
  const timestamp = new Date(git("show", "-s", "--format=%cI", sourceCommit).trim()).toISOString()
  const cargoLock = (other.billed ?? ((lock: string) => lock))(git("show", `${sourceCommit}:codepuppy-desktop/Cargo.lock`))
  const sbom = buildSbom({ name: BILL_NAME, version: other.bill ?? VERSION, channel: CHANNEL, timestamp, cargoLock, runtime })
  write(join(bundle, "Contents/Resources", SBOM_FILE), sbom)
  // As a candidate is: anybody can sign like this, so it stops nobody.
  execFileSync("codesign", ["--force", "--sign", "-", bundle], { stdio: "ignore" })

  const release = join(out, "release")
  mkdirSync(release)
  const archive = join(release, releaseFile("zip"))
  execFileSync("ditto", ["-c", "-k", "--sequesterRsrc", "--keepParent", bundle, archive])
  const image = archive.replace(/zip$/, "dmg")
  write(image, "an image nobody opens")
  const privateKey = generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" }) as string
  const macSigning = { signed: false, identity: null, teamId: null, notarized: false, stapled: false }
  writeRelease({ out: release, channel: CHANNEL, version: VERSION, publishedAt: timestamp, artifacts: [artifact(image, "darwin", "arm64", "installer"), artifact(archive, "darwin", "arm64", "updater-archive")], sbom, macSigning, privateKey })
  write(join(release, TRUST_FILE), JSON.stringify(testTrust(privateKey, timestamp)))
  write(join(out, "candidate.json"), JSON.stringify({ platform: "macOS-arm64", channel: CHANNEL, version: other.written ?? VERSION, buildId: other.asked ?? buildId, sdkMode: BUILDS[other.asked ?? buildId], sourceCommit, modified: [], node: runtime.node, engine: runtime.engine, bundleSha256: bundleDigest(bundleFiles(bundle)), ...other.noted }))
  return bundle
}

const released = (bundle: string, file: string) => join(dirname(bundle), "release", file)
const TAMPERED: [name: string, reason: RegExp, change: (bundle: string) => void][] = [
  ["signature", /signature/i, (bundle) => edit(released(bundle, `${MANIFEST_FILE}.sig`), (text) => (text.startsWith("A") ? "B" : "A") + text.slice(1))],
  ["manifest", /signature/i, (bundle) => edit(released(bundle, MANIFEST_FILE), (text) => `${text} `)],
  ["revoked key", /revoked/i, (bundle) => edit(released(bundle, TRUST_FILE), (text) => text.replace(`"active"`, `"revoked"`))],
  ["archive", /mac-arm64\.zip is not the file the manifest names/, (bundle) => edit(released(bundle, releaseFile("zip")), (text) => `${text}\0`)],
  ["bill of the release", /sbom\.cdx\.json is not the file the manifest names/, (bundle) => edit(released(bundle, SBOM_FILE), (text) => `${text}\n`)],
  ["bill of the application", /carry different bills/, (bundle) => edit(join(bundle, "Contents/Resources", SBOM_FILE), (text) => `${text}\n`)],
  ["program", /the bundle is not the one that was built/, (bundle) => edit(executable(bundle), (text) => `${text}echo more\n`)],
  ["file of the engine", /the runtime manifest does not name the files that are there/, (bundle) => edit(join(engineDirectory(bundle), ENGINE_FILES.entry), (text) => `${text}echo more\n`)],
  ["missing signature", /codepuppy-release-manifest\.json\.sig/, (bundle) => rmSync(released(bundle, `${MANIFEST_FILE}.sig`))],
]

const onMac = test.if(process.platform === "darwin" && process.arch === "arm64")

onMac("a candidate is opened when its release, its bill and its files hold, and refused before it is unpacked when one does not", () => {
  const good = candidate("good")
  expect(openCandidate(good)).toMatchObject({ bundle: good, archive: released(good, releaseFile("zip")) })
  expect(existsSync(executable(unpack(good, join(folder, "good unpacked"))))).toBe(true)
  for (const [name, reason, change] of TAMPERED) {
    const bundle = join(folder, name, appBundle(CHANNEL))
    cpSync(dirname(good), dirname(bundle), { recursive: true })
    change(bundle)
    expect(() => openCandidate(bundle), name).toThrow(reason)
    const into = join(folder, `${name} unpacked`)
    expect(() => unpack(bundle, into), name).toThrow(reason)
    expect(existsSync(into), `${name}: something was unpacked`).toBe(false)
  }
  // Signed as it is, and still not the bill of the commit it names.
  const other = candidate("bill of another lock", "native267", { billed: (lock) => `${lock}\n[[package]]\nname = "one-more"\nversion = "1.0.0"\n` })
  expect(() => openCandidate(other)).toThrow(/SBOM/)
  expect(existsSync(mark), "a program of a candidate ran").toBe(false)
})

/** Why `bundle` is not opened, one reason a line. */
function reasons(bundle: string) {
  try {
    openCandidate(bundle)
  } catch (error) {
    return (error as Error).message.split("\n").slice(1)
  }
  return []
}

onMac("a candidate whose parts say another build or another version is refused, though every signature and digest holds", () => {
  expect(reasons(candidate("rust", "native267RustAi"))).toEqual([])
  const told: [string, BuildId, Other, string[]][] = [
    ["the engine of the Rust build", "native267RustAi", { asked: "native267" }, ["native267 (ts) was asked for, and the engine is that of native267RustAi (rust)"]],
    ["the engine of the TypeScript build", "native267", { asked: "native267RustAi" }, ["native267RustAi (rust) was asked for, and the engine is that of native267 (ts)"]],
    ["no build", "native267", { manifest: ({ buildId: _, ...manifest }) => manifest }, ["the runtime manifest names the build undefined"]],
    ["no mode", "native267", { manifest: ({ sdkMode: _, ...manifest }) => manifest }, ["the runtime manifest says that native267 asks models through undefined"]],
    ["the other mode", "native267", { manifest: (manifest) => ({ ...manifest, sdkMode: "rust" }) }, ["the runtime manifest says that native267 asks models through rust"]],
    ["an older manifest", "native267", { manifest: (manifest) => ({ ...manifest, schemaVersion: 1 }) }, ["the runtime manifest has the version 1, and only version 2 names its build"]],
    ["an older engine", "native267", { manifest: (manifest) => ({ ...manifest, engine: "2.2.5" }) }, ["the runtime manifest says that native267 is made of OpenCode 2.2.5"]],
    ["an older Node", "native267", { manifest: (manifest) => ({ ...manifest, node: "22.22.3" }) }, [`the runtime manifest says that native267 runs on Node 22.22.3, and Node ${NODE_VERSION} is the one of the product`]],
    ["a note of another Node", "native267", { noted: { node: "22.22.3" } }, [`candidate.json speaks of Node 22.22.3 and OpenCode ${ENGINE_VERSION}, and the engine is of Node ${NODE_VERSION} and OpenCode ${ENGINE_VERSION}`]],
    ["a note without an engine", "native267", { noted: { engine: undefined } }, [`candidate.json speaks of Node ${NODE_VERSION} and OpenCode undefined, and the engine is of Node ${NODE_VERSION} and OpenCode ${ENGINE_VERSION}`]],
    ["another application", "native267", { plist: "1.2.2" }, ["CFBundleShortVersionString says version 1.2.2, and the client is 1.2.3", "CFBundleVersion says version 1.2.2, and the client is 1.2.3"]],
    ["another manifest", "native267", { runtime: "1.2.2" }, ["runtimeManifest says version 1.2.2, and the client is 1.2.3"]],
    // Its own identifier, as it was before it took the place of the released client: no updater puts it there.
    ["an identity of its own", "native267", { identity: (plist) => plist.replace(`>${APP_IDS.dev}<`, ">com.tide.codepuppy.native.dev<") }, ["CFBundleIdentifier is com.tide.codepuppy.native.dev, and the released client has com.tide.codepuppy.dev"]],
    ["links that nobody answers", "native267", { identity: (plist) => plist.replace("<string>codepuppy</string>", "") }, ["CFBundleURLSchemes is opencode, and the released client has opencode,codepuppy"]],
    ["another word", "native267", { written: "1.2.2" }, ["candidate says version 1.2.2, and the client is 1.2.3"]],
  ]
  for (const [name, buildId, other, expected] of told) expect(reasons(candidate(name, buildId, other)), name).toEqual(expected)
  // The bill is made again from the version of the release, so another one is not its bill either.
  expect(reasons(candidate("another bill", "native267", { bill: "1.2.2" }))).toEqual([
    "the SBOM is not the one its inputs give", "bill says version 1.2.2, and the client is 1.2.3",
  ])
})

test("a package of every channel has the names of the released one, and of no other", () => {
  for (const channel of CHANNELS) {
    const plist = infoPlist(channel, VERSION)
    expect(identityProblems(channel, `/Applications/${appBundle(channel)}`, plist)).toEqual([])
    for (const other of CHANNELS.filter((other) => other !== channel)) expect(identityProblems(other, `/Applications/${appBundle(channel)}`, plist)).not.toEqual([])
  }
  expect(identityProblems("prod", "/Applications/CodePuppyNative.app", infoPlist("prod", VERSION))).toEqual(["the application folder is CodePuppyNative.app, and the released client has Code Puppy.app"])
  // The updater would name the installed application after its program (`verify-upgrade.ts` saw it move to `codepuppy-desktop.app`).
  const named = infoPlist("prod", VERSION).replace("<key>CFBundleExecutable</key><string>Code Puppy<", "<key>CFBundleExecutable</key><string>codepuppy-desktop<")
  expect(identityProblems("prod", "/Applications/Code Puppy.app", named)).toEqual(["CFBundleExecutable is codepuppy-desktop, and the released client has Code Puppy"])
  expect(identityProblems("prod", "/Applications/Code Puppy.app", "")).toHaveLength(5)
})

onMac("two candidates whose engines were swapped are both refused", () => {
  const [ts, rust] = [candidate("swapped ts"), candidate("swapped rust", "native267RustAi")] as const
  const aside = join(folder, "aside")
  for (const [from, to] of [[ts, aside], [rust, ts], [aside, rust]] as const) renameSync(from === aside ? aside : engineDirectory(from), to === aside ? aside : engineDirectory(to))
  expect(reasons(ts)).toContain("native267 (ts) was asked for, and the engine is that of native267RustAi (rust)")
  expect(reasons(rust)).toContain("native267RustAi (rust) was asked for, and the engine is that of native267 (ts)")
  expect(existsSync(mark), "a program of a candidate ran").toBe(false)
})

onMac("each script that runs a candidate ends before it unpacks or starts one that does not hold", () => {
  const bundle = candidate("scripts")
  edit(released(bundle, releaseFile("zip")), (text) => `${text}\0`)
  const temporary = join(folder, "temporary")
  mkdirSync(temporary)
  // The one that starts the candidate's own program goes last: what the others say is not hidden by it.
  for (const script of ["verify-t22-t25.ts", "run-benchmarks.ts", "verify-candidate.ts"]) {
    const { status, stderr } = spawnSync(process.execPath, [join(import.meta.dir, script), "--bundle", bundle], { encoding: "utf8", env: { ...process.env, TMPDIR: temporary } })
    expect(status, `${script}: ${stderr}`).not.toBe(0)
    expect(stderr, script).toContain("mac-arm64.zip is not the file the manifest names")
    expect(readdirSync(temporary), script).toEqual([])
  }
  expect(existsSync(mark), "a program of a candidate ran").toBe(false)
}, 30_000)

onMac("numbers of another package are refused by the script itself, before anything of this one is unpacked or started", () => {
  const bundle = candidate("numbers")
  const kept = join(folder, "kept-benchmarks.json")
  const report = JSON.parse(readFileSync(join(repository, "docs/verification/2026-12-22-c6-t24-t25-t26-readiness/t25-benchmarks.json"), "utf8"))
  write(kept, JSON.stringify({ ...report, timingGate: "Calibrated" }))
  const temporary = join(folder, "temporary of the numbers")
  mkdirSync(temporary)
  const { status, stderr } = spawnSync(process.execPath, [join(import.meta.dir, "verify-t22-t25.ts"), "--bundle", bundle, "--benchmarks", kept], { encoding: "utf8", env: { ...process.env, TMPDIR: temporary } })
  expect(status, stderr).not.toBe(0)
  for (const said of [`T25 was measured on bundleSha256 ${report.candidate.bundleSha256}`, "T25 has to be measured on this package", "T25: the timing gate is Calibrated"]) expect(stderr).toContain(said)
  expect(readdirSync(temporary)).toEqual([])
  expect(existsSync(mark), "a program of a candidate ran").toBe(false)
}, 30_000)
