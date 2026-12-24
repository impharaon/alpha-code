#!/usr/bin/env bun
// Builds a macOS arm64 candidate of the native desktop with everything it needs to run, and its release documents:
//
//   bun scripts/native-package/build-candidate.ts --out <folder outside the repository> [--channel dev|beta|prod]
//       [--build native267|native267RustAi]
//
// `<out>/<build>/Code Puppy.app` is the application, under the identity of the released client (`identity.ts`), and
// `<out>/<build>/release/` what would be published. The folder `<out>/<build>` is exchanged as a whole, so a build that fails leaves the
// former candidate and nobody finds parts of two (`place.ts`). Its version is the one of the workspace, and there is no way to give it
// another. Nothing is published here, and the manifest is signed with a key that is made for this one build and kept nowhere.
import { execFileSync } from "node:child_process"
import { createHash, generateKeyPairSync } from "node:crypto"
import { chmodSync, cpSync, mkdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs"
import { homedir } from "node:os"
import { dirname, join, relative, resolve } from "node:path"
import { parseArgs } from "node:util"
import { parseMacSigningOutputs } from "./release-manifest"
import { BUILDS, chooseBuild, type BuildId, type SourceTree } from "./builds"
import {
  APP_IDS,
  BILL_NAME,
  CHANNELS,
  ENGINE_DIRECTORY,
  ENGINE_FILES,
  DESKTOP_CRATE,
  PRODUCT_NAMES,
  RUNTIME_MANIFEST,
  SBOM_FILE,
  URL_SCHEMES,
  appBundle,
  bundleDigest,
  bundleVersion,
  engineDirectory,
  executable,
  forbiddenContents,
  identityProblems,
  missingContents,
  releaseFile,
  versionProblems,
  type BundleFile,
  type Channel,
} from "./candidate"
import { buildEngineRuntime, repository } from "./engine-runtime"
import { exchange, holding, strangers } from "./place"
import { TRUST_FILE, artifact, releaseProblems, testTrust, writeRelease } from "./release"
import { buildSbom, checkSbom, type RuntimeManifest } from "./sbom"

const workspace = join(repository, "codepuppy-desktop")
const readJson = (path: string) => JSON.parse(readFileSync(join(repository, path), "utf8"))

/** The version of the native client: every crate of the workspace takes it from there, and so does all that is said of a candidate. */
export const clientVersion = () => (Bun.TOML.parse(readFileSync(join(workspace, "Cargo.toml"), "utf8")) as any).workspace.package.version as string

/** What there is to choose a build from. */
const sourceTree = (): SourceTree => ({
  engine: readJson("packages/core/package.json").version,
  rustSdk: readJson("scripts/native-architecture/baseline/rust-workspaces.json").classes.engineNative.registered,
})

/** The files of a bundle, by path. A link would lead out of what is signed, so there is none. */
export function bundleFiles(bundle: string): BundleFile[] {
  return [...new Bun.Glob("**/*").scanSync({ cwd: bundle, dot: true, onlyFiles: true, followSymlinks: false })]
    .sort()
    .map((path) => ({ path, bytes: readFileSync(join(bundle, path)) }))
}

/** The folders of this machine that a candidate must not name. */
export const machineFolders = () => {
  const cargo = [process.env.CARGO_HOME, process.env.RUSTUP_HOME, process.env.CARGO_TARGET_DIR]
  return [...new Set([repository, realpathSync(repository), homedir(), ...cargo].filter((folder): folder is string => !!folder))]
}

export function runtimeManifest(engine: string, facts: Pick<RuntimeManifest, "version" | "buildId" | "sourceCommit" | "node" | "engine">): RuntimeManifest {
  const files = bundleFiles(engine)
    .filter((file) => file.path !== RUNTIME_MANIFEST)
    .map((file) => ({ path: file.path, bytes: file.bytes.length, sha256: createHash("sha256").update(file.bytes).digest("hex") }))
  const { version, buildId, sourceCommit, node, engine: opencode } = facts
  return { schemaVersion: 2, version, buildId, sdkMode: BUILDS[buildId], sourceCommit, node, engine: opencode, files }
}

export const infoPlist = (channel: Channel, version: string) => `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
  <key>CFBundleDisplayName</key><string>${PRODUCT_NAMES[channel]}</string>
  <key>CFBundleExecutable</key><string>${PRODUCT_NAMES[channel]}</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundleIdentifier</key><string>${APP_IDS[channel]}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>${PRODUCT_NAMES[channel]}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${bundleVersion(version)}</string>
  <key>CFBundleVersion</key><string>${bundleVersion(version)}</string>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>CFBundleURLName</key><string>${PRODUCT_NAMES[channel]}</string>
      <key>CFBundleURLSchemes</key><array>${Object.values(URL_SCHEMES).map((scheme) => `<string>${scheme}</string>`).join("")}</array>
    </dict>
  </array>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>13.5</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
`

const run = (command: string, args: string[], cwd = "/") => execFileSync(command, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 })
const git = (...args: string[]) => run("git", args, repository).trim()

/**
 * Runs `cargo <command>` as the desktop of `channel` is released, with the folders of this machine left out of what it makes, and
 * returns what it printed.
 */
async function cargoRelease(command: string[], channel: Channel, target: string) {
  const [cargoHome, rustupHome] = [process.env.CARGO_HOME ?? join(homedir(), ".cargo"), process.env.RUSTUP_HOME ?? join(homedir(), ".rustup")]
  // The last matching prefix counts, so the widest comes first.
  const folders = [[homedir(), "/home"], [rustupHome, "/rustup"], [cargoHome, "/cargo"], [target, "/target"], [repository, "/source"]] as const
  const env = {
    ...process.env,
    CODEPUPPY_NATIVE_CHANNEL: channel,
    CARGO_TARGET_DIR: target,
    CARGO_ENCODED_RUSTFLAGS: folders.map(([from, to]) => `--remap-path-prefix=${from}=${to}`).join("\x1f"),
    CFLAGS: folders.map(([from, to]) => `-ffile-prefix-map=${from}=${to}`).join(" "),
    MACOSX_DEPLOYMENT_TARGET: "13.5",
  }
  // One machine-wide build at a time, where the machine has a gate for that.
  const gate = Bun.which("gate") ? ["gate", "slot", "--"] : []
  const build = ["cargo", ...command, "--release", "--locked", "--manifest-path", join(workspace, "Cargo.toml"), "-p", DESKTOP_CRATE]
  const child = Bun.spawn([...gate, ...build], { cwd: repository, env, stdout: "pipe", stderr: "inherit" })
  const [printed, code] = await Promise.all([new Response(child.stdout).text(), child.exited])
  if (code !== 0) throw new Error(`cargo ${command[0]} did not build the desktop`)
  return printed
}

export async function buildDesktop(channel: Channel, target: string) {
  await cargoRelease(["build"], channel, target)
  return join(target, "release", DESKTOP_CRATE)
}

/** Makes the application folder `bundle` of `channel` around the built `desktop`. It holds no engine yet and is not signed. */
export function assembleApplication(bundle: string, desktop: string, channel: Channel, version: string) {
  mkdirSync(join(bundle, "Contents/MacOS"), { recursive: true })
  mkdirSync(join(bundle, "Contents/Resources"), { recursive: true })
  cpSync(desktop, executable(bundle))
  run("strip", ["-S", "-x", executable(bundle)])
  chmodSync(executable(bundle), 0o755)
  writeFileSync(join(bundle, "Contents/Info.plist"), infoPlist(channel, version))
  writeFileSync(join(bundle, "Contents/PkgInfo"), "APPL????")
  cpSync(join(workspace, "apps/desktop/icons", channel, "icon.icns"), join(bundle, "Contents/Resources/icon.icns"))
}

/** Packs an application as the updater of an installed one unpacks it. */
export const archiveApplication = (bundle: string, zip: string) => Bun.$`ditto -c -k --sequesterRsrc --keepParent ${bundle} ${zip}`.quiet()

/**
 * Where cargo keeps what it makes for one build of one channel: a folder of its own below the one it was told of. The channel is
 * compiled in and the program has one name, so two of them in one folder would take each other's.
 */
export const cargoTarget = (buildId: BuildId, channel: Channel, otherwise: string) => join(resolve(process.env.CARGO_TARGET_DIR ?? otherwise), buildId, channel)

/** Builds the test program `name` over the same release build of the desktop a candidate of `channel` carries. */
export async function buildReleaseTest(name: string, channel: Channel, buildId: BuildId = "native267") {
  const target = cargoTarget(buildId, channel, join(workspace, "target"))
  if (!relative(repository, target).startsWith("..")) throw new Error("CARGO_TARGET_DIR lies in the repository")
  const printed = await cargoRelease(["test", "--no-run", "--test", name, "--message-format=json"], channel, target)
  const built = printed.split("\n").filter((line) => line.startsWith("{")).map((line) => JSON.parse(line))
  const program = built.find((made) => made.reason === "compiler-artifact" && made.target.name === name && made.executable)
  if (!program) throw new Error(`cargo built no ${name}`)
  return program.executable as string
}

/** What macOS says about the signature. A tool that refuses answers with a failure, which is an answer here. */
function macSigning(bundle: string) {
  const ask = (command: string, args: string[]) => {
    const { exitCode, stdout, stderr } = Bun.spawnSync([command, ...args])
    return { exitCode, text: `${stdout}${stderr}` }
  }
  const signature = ask("codesign", ["-dvvv", bundle])
  return parseMacSigningOutputs(signature.text, ask("spctl", ["-a", "-vv", bundle]).text, ask("xcrun", ["stapler", "validate", bundle]).exitCode)
}

async function main() {
  const { values } = parseArgs({
    options: { out: { type: "string" }, channel: { type: "string", default: "dev" }, build: { type: "string" } },
  })
  if (process.platform !== "darwin" || process.arch !== "arm64") throw new Error("a macOS arm64 candidate is built on one")
  if (!values.out) throw new Error("--out names the folder to build into")
  const channel = CHANNELS.find((name) => name === values.channel)
  if (!channel) throw new Error(`--channel is one of ${CHANNELS.join(", ")}`)
  const buildId = chooseBuild(values.build, sourceTree())
  const out = join(resolve(values.out), buildId)
  if (!relative(repository, out).startsWith("..")) throw new Error("--out lies in the repository; a candidate is never built into it")
  const others = strangers(out, [...CHANNELS.map(appBundle), "release", "candidate.json"])
  if (others.length > 0) throw new Error(`${out} is replaced as a whole, and it holds ${others.join(", ")}`)
  await holding(out, () => build(out, channel, buildId))
}

/** Builds the candidate, checks it, and lets it take the place of the one at `out`. */
async function build(out: string, channel: Channel, buildId: BuildId) {
  const version = clientVersion()
  const sourceCommit = git("rev-parse", "HEAD")
  // The bill and the manifest of one commit say one time, whenever they are made.
  const timestamp = new Date(git("show", "-s", "--format=%cI", "HEAD")).toISOString()
  const modified = git("status", "--porcelain", "--untracked-files=all").split("\n").filter(Boolean)

  const staging = join(dirname(out), `.staging-${process.pid}`)
  /** Becomes the folder of the candidate as it is. */
  const made = join(staging, buildId)
  const bundle = join(made, appBundle(channel))
  mkdirSync(engineDirectory(bundle), { recursive: true })
  try {
    const target = cargoTarget(buildId, channel, join(dirname(out), ".cargo-target"))
    const [desktop, facts] = await Promise.all([
      // Taken away at once: the next build of this channel writes to the same place.
      buildDesktop(channel, target).then((program) => (cpSync(program, join(staging, DESKTOP_CRATE)), join(staging, DESKTOP_CRATE))),
      buildEngineRuntime({ out: engineDirectory(bundle), buildId, marker: `candidate-${sourceCommit.slice(0, 12)}` }),
    ])
    assembleApplication(bundle, desktop, channel, version)

    const runtime = runtimeManifest(engineDirectory(bundle), { version, buildId, sourceCommit, node: facts.nodeVersion, engine: facts.engineVersion })
    writeFileSync(join(engineDirectory(bundle), RUNTIME_MANIFEST), `${JSON.stringify(runtime, null, 2)}\n`)
    const billed = { name: BILL_NAME, version, channel, timestamp, cargoLock: readFileSync(join(workspace, "Cargo.lock"), "utf8"), runtime }
    const sbom = buildSbom(billed)
    writeFileSync(join(bundle, "Contents/Resources", SBOM_FILE), sbom)
    run("codesign", ["--force", "--sign", "-", "--identifier", APP_IDS[channel], bundle])
    run("codesign", ["--verify", "--deep", "--strict", bundle])

    const files = bundleFiles(bundle)
    const paths = new Set(files.map((file) => file.path))
    // The program is asked, because nothing else shows which version was compiled into it. It draws a frame nobody sees, without a
    // key store or a network, on a data root that goes away with the staging.
    const program = run(executable(bundle), ["--headless-smoke", "--data-root", join(staging, "asked")])
    const plist = readFileSync(join(bundle, "Contents/Info.plist"), "utf8")
    const versions = versionProblems(version, { program, plist, runtimeManifest: runtime.version, bill: JSON.parse(sbom).metadata.component.version })
    const problems = [...missingContents(paths), ...forbiddenContents(files, machineFolders()), ...checkSbom(sbom, billed), ...identityProblems(channel, bundle, plist), ...versions]
    if (problems.length > 0) throw new Error(`this is no candidate:\n${problems.join("\n")}`)

    const release = join(made, "release")
    mkdirSync(release)
    const [zip, dmg] = [join(release, releaseFile("zip")), join(release, releaseFile("dmg"))]
    const image = join(staging, "image")
    mkdirSync(image)
    run("cp", ["-Rc", bundle, image])
    await Promise.all([
      archiveApplication(bundle, zip),
      Bun.$`hdiutil create -quiet -volname ${PRODUCT_NAMES[channel]} -srcfolder ${image} -fs HFS+ -format ULFO ${dmg}`.quiet(),
    ])
    const privateKey = generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" }) as string
    const signing = macSigning(bundle)
    const manifest = writeRelease({
      out: release,
      channel,
      version,
      publishedAt: timestamp,
      artifacts: [artifact(dmg, "darwin", "arm64", "installer"), artifact(zip, "darwin", "arm64", "updater-archive")],
      sbom,
      macSigning: signing,
      privateKey,
    })
    const trust = testTrust(privateKey, timestamp)
    writeFileSync(join(release, TRUST_FILE), `${JSON.stringify(trust, null, 2)}\n`)
    const unfit = releaseProblems(release, trust)
    if (unfit.length > 0) throw new Error(`the release does not verify:\n${unfit.join("\n")}`)

    const candidate = {
      schemaVersion: 1,
      platform: "macOS-arm64",
      channel,
      version,
      buildId,
      sdkMode: runtime.sdkMode,
      bundleId: APP_IDS[channel],
      sourceCommit,
      /** Files that differed from that commit when this was built. */
      modified,
      node: facts.nodeVersion,
      engine: facts.engineVersion,
      rustc: run("rustc", ["--version"], workspace).trim(),
      bun: Bun.version,
      desktopBytes: statSync(executable(bundle)).size,
      bundleBytes: files.reduce((sum, file) => sum + file.bytes.length, 0),
      files: files.length,
      bundleSha256: bundleDigest(files),
      sbom: { components: manifest.sbom.componentCount, sha256: manifest.sbom.sha256 },
      manifest: { keyId: manifest.keyId, testKey: true },
      macSigning: signing,
    }
    writeFileSync(join(made, "candidate.json"), `${JSON.stringify(candidate, null, 2)}\n`)
    // What stood here is replaced only by a candidate that passed, and goes with the staging.
    exchange(made, out)
    console.log(JSON.stringify(candidate, null, 2))
    console.log(`built ${join(out, appBundle(channel))} with ${ENGINE_DIRECTORY}/${ENGINE_FILES.entry}`)
  } finally {
    rmSync(staging, { recursive: true, force: true })
  }
}

if (import.meta.main) await main()
