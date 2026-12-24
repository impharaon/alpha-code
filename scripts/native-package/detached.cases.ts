// The gate in front of a candidate: a small release of the same shape, signed by a key of its own, and that release with one thing
// changed at a time. Its program leaves a mark when it runs, so a check that starts it too early is seen.
import { afterAll, expect, test } from "bun:test"
import { execFileSync, spawnSync } from "node:child_process"
import { generateKeyPairSync } from "node:crypto"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { bundleFiles, runtimeManifest } from "./build-candidate"
import { APP_BUNDLE, APP_NAME, BUNDLE_IDS, ENGINE_FILES, EXECUTABLE, RUNTIME_MANIFEST, SBOM_FILE, bundleDigest, engineDirectory, executable } from "./candidate"
import { openCandidate, unpack } from "./detached"
import { repository } from "./engine-runtime"
import { MANIFEST_FILE, TRUST_FILE, artifact, testTrust, writeRelease } from "./release"
import { buildSbom } from "./sbom"

const folder = realpathSync(mkdtempSync(join(tmpdir(), "candidate-gate-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))
const mark = join(folder, "it-ran")
const git = (...args: string[]) => execFileSync("git", args, { cwd: repository, encoding: "utf8", maxBuffer: 1 << 26 })
const [VERSION, CHANNEL] = ["0.1.0", "dev"] as const
const write = (file: string, text: string, mode = 0o644) => {
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, text, { mode })
}
const edit = (file: string, change: (text: string) => string) => {
  const was = readFileSync(file, "latin1")
  expect(change(was), file).not.toBe(was)
  writeFileSync(file, change(was), "latin1")
}

/** Builds the release and returns its bundle. `billed` is the Cargo.lock the bill is made of. */
function candidate(name: string, billed = (lock: string) => lock) {
  const out = join(folder, name)
  const bundle = join(out, APP_BUNDLE)
  const program = `#!/bin/sh\necho ran >> '${mark}'\n`
  write(executable(bundle), program, 0o755)
  write(join(bundle, "Contents/Info.plist"), `<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${BUNDLE_IDS[CHANNEL]}</string><key>CFBundleExecutable</key><string>${EXECUTABLE}</string></dict></plist>`)
  for (const file of Object.values(ENGINE_FILES)) write(join(engineDirectory(bundle), file), program, 0o755)
  const sourceCommit = git("rev-parse", "HEAD").trim()
  const runtime = runtimeManifest(engineDirectory(bundle), { sourceCommit, node: "22.22.3", engine: "2.2.5" })
  write(join(engineDirectory(bundle), RUNTIME_MANIFEST), JSON.stringify(runtime))
  const timestamp = new Date(git("show", "-s", "--format=%cI", sourceCommit).trim()).toISOString()
  const cargoLock = billed(git("show", `${sourceCommit}:codepuppy-desktop/Cargo.lock`))
  const sbom = buildSbom({ name: APP_NAME, version: VERSION, channel: CHANNEL, timestamp, cargoLock, runtime })
  write(join(bundle, "Contents/Resources", SBOM_FILE), sbom)
  // As a candidate is: anybody can sign like this, so it stops nobody.
  execFileSync("codesign", ["--force", "--sign", "-", bundle], { stdio: "ignore" })

  const release = join(out, "release")
  mkdirSync(release)
  const archive = join(release, `${APP_NAME}-${VERSION}-mac-arm64.zip`)
  execFileSync("ditto", ["-c", "-k", "--sequesterRsrc", "--keepParent", bundle, archive])
  const image = archive.replace(/zip$/, "dmg")
  write(image, "an image nobody opens")
  const privateKey = generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" }) as string
  const macSigning = { signed: false, identity: null, teamId: null, notarized: false, stapled: false }
  writeRelease({ out: release, channel: CHANNEL, version: VERSION, publishedAt: timestamp, artifacts: [artifact(image, "darwin", "arm64", "installer"), artifact(archive, "darwin", "arm64", "updater-archive")], sbom, macSigning, privateKey })
  write(join(release, TRUST_FILE), JSON.stringify(testTrust(privateKey, timestamp)))
  write(join(out, "candidate.json"), JSON.stringify({ platform: "macOS-arm64", channel: CHANNEL, version: VERSION, sourceCommit, modified: [], bundleSha256: bundleDigest(bundleFiles(bundle)) }))
  return bundle
}

const released = (bundle: string, file: string) => join(dirname(bundle), "release", file)
const TAMPERED: [name: string, reason: RegExp, change: (bundle: string) => void][] = [
  ["signature", /signature/i, (bundle) => edit(released(bundle, `${MANIFEST_FILE}.sig`), (text) => (text.startsWith("A") ? "B" : "A") + text.slice(1))],
  ["manifest", /signature/i, (bundle) => edit(released(bundle, MANIFEST_FILE), (text) => `${text} `)],
  ["revoked key", /revoked/i, (bundle) => edit(released(bundle, TRUST_FILE), (text) => text.replace(`"active"`, `"revoked"`))],
  ["archive", /mac-arm64\.zip is not the file the manifest names/, (bundle) => edit(released(bundle, `${APP_NAME}-${VERSION}-mac-arm64.zip`), (text) => `${text}\0`)],
  ["bill of the release", /sbom\.cdx\.json is not the file the manifest names/, (bundle) => edit(released(bundle, SBOM_FILE), (text) => `${text}\n`)],
  ["bill of the application", /carry different bills/, (bundle) => edit(join(bundle, "Contents/Resources", SBOM_FILE), (text) => `${text}\n`)],
  ["program", /the bundle is not the one that was built/, (bundle) => edit(executable(bundle), (text) => `${text}echo more\n`)],
  ["file of the engine", /the runtime manifest does not name the files that are there/, (bundle) => edit(join(engineDirectory(bundle), ENGINE_FILES.entry), (text) => `${text}echo more\n`)],
  ["missing signature", /codepuppy-release-manifest\.json\.sig/, (bundle) => rmSync(released(bundle, `${MANIFEST_FILE}.sig`))],
]

const onMac = test.if(process.platform === "darwin" && process.arch === "arm64")

onMac("a candidate is opened when its release, its bill and its files hold, and refused before it is unpacked when one does not", () => {
  const good = candidate("good")
  expect(openCandidate(good)).toMatchObject({ bundle: good, archive: released(good, `${APP_NAME}-${VERSION}-mac-arm64.zip`) })
  expect(existsSync(executable(unpack(good, join(folder, "good unpacked"))))).toBe(true)
  for (const [name, reason, change] of TAMPERED) {
    const bundle = join(folder, name, APP_BUNDLE)
    cpSync(dirname(good), dirname(bundle), { recursive: true })
    change(bundle)
    expect(() => openCandidate(bundle), name).toThrow(reason)
    const into = join(folder, `${name} unpacked`)
    expect(() => unpack(bundle, into), name).toThrow(reason)
    expect(existsSync(into), `${name}: something was unpacked`).toBe(false)
  }
  // Signed as it is, and still not the bill of the commit it names.
  const other = candidate("bill of another lock", (lock) => `${lock}\n[[package]]\nname = "one-more"\nversion = "1.0.0"\n`)
  expect(() => openCandidate(other)).toThrow(/SBOM/)
  expect(existsSync(mark), "a program of a candidate ran").toBe(false)
})

onMac("each script that runs a candidate ends before it unpacks or starts one that does not hold", () => {
  const bundle = candidate("scripts")
  edit(released(bundle, `${APP_NAME}-${VERSION}-mac-arm64.zip`), (text) => `${text}\0`)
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
