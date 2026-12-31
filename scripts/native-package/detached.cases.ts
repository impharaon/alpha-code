// The gate in front of a candidate: a small release of the same shape, signed by a key of its own, and that release with one thing
// changed at a time. Its program leaves a mark when it runs, so a check that starts it too early is seen.
import { afterAll, expect, test } from "bun:test"
import { execFileSync, spawnSync } from "node:child_process"
import { generateKeyPairSync } from "node:crypto"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { buildFenceAddon } from "../../packages/ext/scripts/build-fence-addon"
import { changedFiles, infoPlist, machineFolders, originOf, runtimeManifest, spellings } from "./build-candidate"
import { bundleFiles, filesBelow } from "./bundle-files"
import { BUILDS, ENGINE_VERSION, type BuildId, type SdkMode } from "./builds"
import { APP_IDS, BILL_NAME, CHANNELS, ENGINE_FILES, NOTICE_FILE, RUNTIME_MANIFEST, RUST_SDK_MODULE, SBOM_FILE, SERVICES, SERVICE_PROGRAMS, TICKET_FILE, appBundle, bundleDigest, engineDirectory, executable, identityProblems, processors, releaseFile, tellingProblems, type Channel } from "./candidate"
import { detachedEnvironment, detachedFolder, developerFolders, openCandidate, unpack as unpackOpened } from "./detached"
import { repository } from "./engine-runtime"
import { NODE_VERSION } from "./node-runtime"
import { INSIDE, insideName, Texts } from "./notices"
import { MANIFEST_FILE, RELEASED_VERSION, TRUST_FILE, artifact, publishedTrust, testTrust, writeRelease } from "./release"
import { billedCrates, billedLocks, buildSbom, type RuntimeManifest } from "./sbom"
import { linked } from "./verify-candidate"

const folder = realpathSync(mkdtempSync(join(tmpdir(), "candidate-gate-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))
const mark = join(folder, "it-ran")
const unpack = (bundle: string, into: string) => unpackOpened(openCandidate(bundle), into)
/** A program for `archs` that leaves the mark. Where that is, is not written in it as it is: no candidate may name a folder of here. */
function program(...archs: string[]) {
  const made = join(folder, `program-${archs.join("-")}`)
  if (existsSync(made)) return made
  const hidden = [...Buffer.from(mark)].map((byte) => (byte + 1) % 256).join(",")
  write(`${made}.c`, `#include <fcntl.h>
#include <unistd.h>
int main(void) {
  char path[] = {${hidden},0};
  for (char *at = path; *at; at++) --*at;
  return write(open(path, O_CREAT | O_WRONLY | O_APPEND, 0644), "ran\\n", 4) != 4;
}
`)
  execFileSync("clang", [...archs.flatMap((arch) => ["-arch", arch]), "-o", made, `${made}.c`])
  return made
}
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

/** One that every part of the small release can be under. */
const LICENCE = "Permission is hereby granted, free of charge, to any person"
interface Other {
  /** The Cargo.lock the bill is made of. */
  billed?: (lock: string) => string
  /** The build whose crates are in the bill. */
  crates?: { sdkMode: SdkMode }
  /** The build that was asked for, when the engine is that of another one. */
  asked?: BuildId
  /** The version of the release. */
  release?: string
  /** The version a part says, when it is not that of the release. */
  plist?: string
  /** Changes what the application says of itself. */
  identity?: (plist: string) => string
  runtime?: string
  bill?: string
  written?: string
  /** Changes the application before the manifest of its engine is made, and right before it is signed. After that no digest of it is made. */
  made?: (bundle: string) => void
  last?: (bundle: string) => void
  /** Puts in a link that is refused. What that leads to is in no digest, so the one of such an application is of its files alone. */
  link?: (bundle: string) => void
  /** What is put into the application once it was signed, where `stapler` puts the ticket, and whether the release says that it has one. */
  ticket?: string
  stapled?: boolean
  /** Changes the folder that is archived, which holds a copy of the application. */
  archived?: (folder: string) => void
  /** What `candidate.json` says beside the rest, whatever is true. */
  noted?: object
  /** Changes the manifest of the engine before anything is made of it. */
  manifest?: (manifest: RuntimeManifest) => object
}

/** Builds the release and returns its bundle. Whatever `other` changes, the signature, the digests and the bill fit what was made. */
function candidate(name: string, buildId: BuildId = "native267", other: Other = {}) {
  const out = join(folder, name)
  const bundle = join(out, appBundle(CHANNEL))
  const engine = (file: string) => join(engineDirectory(bundle), file)
  mkdirSync(dirname(executable(bundle)), { recursive: true })
  cpSync(program("arm64"), executable(bundle))
  write(join(bundle, "Contents/PkgInfo"), "APPL????")
  write(join(bundle, "Contents/Resources/icon.icns"), "an icon")
  write(join(bundle, "Contents/Info.plist"), (other.identity ?? ((plist: string) => plist))(infoPlist(CHANNEL, other.plist ?? VERSION)))
  // The engines of two builds are not the same files.
  for (const file of [...Object.values(ENGINE_FILES), "node/LICENSE", "assets/web-tree-sitter/tree-sitter.wasm"]) write(engine(file), `${file} of ${buildId}\n`)
  for (const { destination, requiredFiles } of SERVICES) for (const file of requiredFiles.length > 0 ? requiredFiles : ["a file"]) write(engine(/\.\w+$/.test(destination) ? destination : join(destination, file)), `${destination}\n`)
  for (const list of [ENGINE_FILES.packed, ENGINE_FILES.drawingComponents, ENGINE_FILES.driverComponents, ENGINE_FILES.videoComponents]) write(engine(list), JSON.stringify([{ name: `in-${dirname(list)}-of-${buildId}`, version: "1.0.0", license: "MIT" }]))
  write(engine("pinned-files.json"), JSON.stringify({ files: [] }))
  // As the Python of the Office service names itself.
  rmSync(engine("office-runtime/bin/python3"))
  symlinkSync("python3.11", engine("office-runtime/bin/python3"))
  for (const file of [ENGINE_FILES.node, ENGINE_FILES.fence, ENGINE_FILES.packages, ...Object.values(SERVICE_PROGRAMS), ...(BUILDS[buildId] === "rust" ? [RUST_SDK_MODULE] : [])]) cpSync(program("arm64"), engine(file), { recursive: true })
  other.made?.(bundle)
  const sourceCommit = git("rev-parse", "HEAD").trim()
  const source = (path: string) => git("show", `${sourceCommit}:${path}`)
  const made = runtimeManifest(engineDirectory(bundle), { version: other.runtime ?? VERSION, buildId, sourceCommit, node: NODE_VERSION, engine: ENGINE_VERSION, repaired: [] }, source)
  const runtime = (other.manifest?.(made) ?? made) as RuntimeManifest
  write(engine(RUNTIME_MANIFEST), JSON.stringify(runtime))
  const timestamp = new Date(git("show", "-s", "--format=%cI", sourceCommit).trim()).toISOString()
  const { cargoLock, ...locks } = billedLocks(other.crates ?? runtime, source)
  const billed = { ...locks, cargoLock: other.billed?.(cargoLock) ?? cargoLock }
  const sbom = buildSbom({ name: BILL_NAME, version: other.bill ?? VERSION, channel: CHANNEL, timestamp, ...billed, runtime })
  write(join(bundle, "Contents/Resources", SBOM_FILE), sbom)
  const parts = [{ name: "opencode", version: runtime.engine }, ...(runtime.components ?? [])].map((part) => (part.version ? `${part.name}@${part.version}` : part.name))
  const texts = new Texts()
  for (const name of ["The Rust standard library", ...parts, ...billedCrates(billedLocks(runtime, source)).map((crate) => `${crate.name} ${crate.version}`)]) texts.add(name, LICENCE)
  for (const filled of INSIDE.filter(({ part }) => parts.includes(part))) for (const one of filled.holds) texts.add(insideName(filled, one), one.text ? readFileSync(join(import.meta.dir, one.text.file), "utf8") : LICENCE)
  write(join(bundle, "Contents/Resources", NOTICE_FILE), `node@${runtime.node}: runtimes/engine/node/LICENSE\n${texts}`)
  other.last?.(bundle)
  other.link?.(bundle)
  // As a candidate is: anybody can sign like this, so it stops nobody.
  execFileSync("codesign", ["--force", "--sign", "-", bundle], { stdio: "ignore" })
  if (other.ticket) write(join(bundle, TICKET_FILE), other.ticket)

  const release = join(out, "release")
  mkdirSync(release)
  const archive = join(release, releaseFile("zip"))
  if (other.archived) {
    const packed = join(folder, `${name} packed`)
    cpSync(bundle, join(packed, appBundle(CHANNEL)), { recursive: true, verbatimSymlinks: true })
    other.archived(packed)
    execFileSync("ditto", ["-c", "-k", "--sequesterRsrc", packed, archive])
  } else execFileSync("ditto", ["-c", "-k", "--sequesterRsrc", "--keepParent", bundle, archive])
  const image = archive.replace(/zip$/, "dmg")
  write(image, "an image nobody opens")
  const privateKey = generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" }) as string
  const macSigning = { signed: false, identity: null, teamId: null, notarized: false, stapled: other.stapled ?? false }
  writeRelease({ out: release, channel: CHANNEL, version: other.release ?? VERSION, publishedAt: timestamp, artifacts: [artifact(image, "darwin", "arm64", "installer"), artifact(archive, "darwin", "arm64", "updater-archive")], sbom, macSigning, privateKey })
  write(join(release, TRUST_FILE), JSON.stringify(testTrust(privateKey, timestamp)))
  write(join(out, "candidate.json"), JSON.stringify({ platform: "macOS-arm64", channel: CHANNEL, version: other.written ?? VERSION, buildId: other.asked ?? buildId, sdkMode: BUILDS[other.asked ?? buildId], sourceCommit, modified: [], node: runtime.node, engine: runtime.engine, bundleSha256: bundleDigest((other.link ? filesBelow : bundleFiles)(bundle)), ...other.noted }))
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
  ["link of the engine", /the runtime manifest does not name the files that are there/, (bundle) => {
    const link = join(engineDirectory(bundle), "office-runtime/bin/python3")
    rmSync(link)
    symlinkSync("../../ripgrep/rg", link)
  }],
  ["missing signature", /codepuppy-release-manifest\.json\.sig/, (bundle) => rmSync(released(bundle, `${MANIFEST_FILE}.sig`))],
]

const onMac = test.if(process.platform === "darwin" && process.arch === "arm64")

onMac("a candidate is opened when its release, its bill and its files hold, and refused before it is unpacked when one does not", () => {
  const good = candidate("good")
  expect(openCandidate(good)).toMatchObject({ bundle: good, archive: released(good, releaseFile("zip")) })
  expect(existsSync(executable(unpack(good, join(folder, "good unpacked"))))).toBe(true)
  for (const [name, reason, change] of TAMPERED) {
    const bundle = join(folder, name, appBundle(CHANNEL))
    cpSync(dirname(good), dirname(bundle), { recursive: true, verbatimSymlinks: true })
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
    return (error as Error).message.split("\n").filter((line) => line !== "the candidate is not opened:")
  }
  return []
}

onMac("a candidate whose parts say another build or another version is refused, though every signature and digest holds", () => {
  expect(reasons(candidate("rust", "native267RustAi"))).toEqual([])
  const told: [string, BuildId, Other, string[]][] = [
    ["the engine of the Rust build", "native267RustAi", { asked: "native267" }, ["native267 (ts) was asked for, and the engine is that of native267RustAi (rust)"]],
    ["the engine of the TypeScript build", "native267", { asked: "native267RustAi" }, ["native267RustAi (rust) was asked for, and the engine is that of native267 (ts)"]],
    ["no build", "native267", { manifest: ({ buildId: _, ...manifest }) => manifest }, ["the runtime manifest names the build undefined"]],
    ["no word of the services", "native267", { manifest: ({ components: _, ...manifest }) => manifest }, ["the runtime manifest does not say what the services beside the engine are made of"]],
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
  // Its module is made of crates the desktop has no part of.
  expect(reasons(candidate("a bill without the Rust SDK", "native267RustAi", { crates: { sdkMode: "ts" } }))).toEqual([expect.stringMatching(/^the SBOM lacks \d+ components, first pkg:cargo\//)])
  expect(reasons(candidate("a bill with a Rust SDK that is not there", "native267", { crates: { sdkMode: "rust" } }))).toEqual(["the SBOM is not the one its inputs give"])
})

const engineFile = (file: string) => (bundle: string) => join(engineDirectory(bundle), file)
const inEngine = (file: string) => `Contents/Resources/runtimes/engine/${file}`
onMac("a candidate that does not run here or is not all there is refused by name, though every signature and digest holds", () => {
  const node = engineFile(ENGINE_FILES.node)
  /** A candidate whose notice was changed before it was signed. */
  const notice = (change: (text: string) => string): Other => ({ last: (bundle) => edit(join(bundle, "Contents/Resources", NOTICE_FILE), change) })
  const wrong: [string, Other, string[]][] = [
    ["a link out of the application", { link: (bundle) => symlinkSync("/etc/hosts", engineFile("assets/hosts")(bundle)) }, [`${inEngine("assets/hosts")}: is a link, and leads to no file of the application: /etc/hosts`]],
    ["a link to a folder", { link: (bundle) => symlinkSync("runtimes", join(bundle, "Contents/Resources/also")) }, ["Contents/Resources/also: is a link, and leads to no file of the application: runtimes"]],
    ["a link to nothing", { link: (bundle) => symlinkSync("../rg-14", engineFile("assets/rg")(bundle)) }, [`${inEngine("assets/rg")}: is a link, and leads to no file of the application: ../rg-14`]],
    ["a service less", { made: (bundle) => rmSync(engineFile("video-mcp/server.js")(bundle)) }, [`${inEngine("video-mcp/server.js")}: missing`]],
    ["no document scripts", { made: (bundle) => rmSync(engineFile("document-runtime")(bundle), { recursive: true }) }, [`${inEngine("document-runtime")}: missing`]],
    ["a driver of Intel", { made: (bundle) => cpSync(program("x86_64"), engineFile(SERVICE_PROGRAMS.computerDriver)(bundle)) }, [`${inEngine(SERVICE_PROGRAMS.computerDriver)}: is for x86_64, and not for arm64`]],
    ["a Node of Intel", { made: (bundle) => cpSync(program("x86_64"), node(bundle)) }, [`${inEngine(ENGINE_FILES.node)}: is for x86_64, and not for arm64`]],
    ["a library of Intel", { made: (bundle) => cpSync(program("x86_64"), engineFile("assets/some-package/some.node")(bundle), { recursive: true }) }, [`${inEngine("assets/some-package/some.node")}: is for x86_64, and not for arm64`]],
    ["a Node that is a script", { made: (bundle) => write(node(bundle), "#!/bin/sh\n", 0o755) }, [`${inEngine(ENGINE_FILES.node)}: is no program`]],
    ["no licence of Node", { made: (bundle) => rmSync(engineFile("node/LICENSE")(bundle)) }, [`${inEngine("node/LICENSE")}: missing`]],
    ["no assets", { made: (bundle) => rmSync(engineFile("assets")(bundle), { recursive: true }) }, [`${inEngine("assets")}: missing`]],
    ["a notice that is silent about the program", notice((text) => text.replace("The Rust standard library\n", "")), ["Contents/Resources/NOTICE.txt: names no crate of the program"]],
    ["a notice that is silent about what is packed", notice((text) => text.replace("in-cua-mcp-of-native267@1.0.0\n", "")), ["Contents/Resources/NOTICE.txt: does not name in-cua-mcp-of-native267@1.0.0"]],
    ["a notice that is silent about what a publisher built into a file", notice((text) => text.replace("OpenSSL 3.5.5, in cpython@3.11.15\n", "")), ["Contents/Resources/NOTICE.txt: does not name OpenSSL 3.5.5, in cpython@3.11.15"]],
    ["a notice that has the name of what is packed and no text", notice((text) => `in-cua-mcp-of-native267@1.0.0\n${text.replace("in-cua-mcp-of-native267@1.0.0\n", "")}`), ["Contents/Resources/NOTICE.txt: names in-cua-mcp-of-native267@1.0.0, and has neither the text of its licence nor the place of it"]],
    ["a notice of what is not there", notice((text) => `electron@43.1.0\n${text}`), ["Contents/Resources/NOTICE.txt: names electron@43.1.0, which is not in the application"]],
    ["a notice that names a wrong place", notice((text) => text.replace("engine/node/LICENSE", "engine/node_modules/node/LICENSE")), [`Contents/Resources/NOTICE.txt: says that the licence of node@${NODE_VERSION} lies in runtimes/engine/node_modules/node/LICENSE, and nothing does`]],
    ["no list of what is packed", { made: (bundle) => rmSync(engineFile(ENGINE_FILES.videoComponents)(bundle)) }, [`${inEngine(ENGINE_FILES.videoComponents)}: missing`]],
    ["no icon", { made: (bundle) => rmSync(join(bundle, "Contents/Resources/icon.icns")) }, ["Contents/Resources/icon.icns: missing"]],
    ["a ticket the release does not know", { ticket: "s8ch, and the rest" }, ["the release and the application do not agree on the ticket of Apple"]],
    ["a ticket that is not there", { stapled: true }, ["the release and the application do not agree on the ticket of Apple"]],
    ["another file in the place of the ticket", { ticket: "a note", stapled: true }, [`${TICKET_FILE}: is no ticket of Apple`]],
    ["a file of nobody", { made: (bundle) => write(join(bundle, "Contents/Resources/notes.txt"), "") }, ["Contents/Resources/notes.txt: has no place in a candidate"]],
    ["a folder of this machine", { made: (bundle) => write(engineFile(ENGINE_FILES.engine)(bundle), `// ${folder}/packages/opencode`) }, [`${inEngine(ENGINE_FILES.engine)}: names a folder of a build machine, ${dirname(folder)}`]],
    ["a note that names a file of here", { noted: { modified: [`${folder}/notes.txt`] } }, [`candidate.json: names a folder of a build machine, ${dirname(folder)}`]],
    ["a package for Windows", { noted: { platform: "Windows-x64" } }, ["candidate.json speaks of a package for Windows-x64"]],
  ]
  for (const [name, other, expected] of wrong) {
    const bundle = candidate(name, "native267", other)
    expect(reasons(bundle), name).toEqual(expected)
  }
  // The bill lists the crates, so the notice names each of them.
  expect(reasons(candidate("a notice that is silent about a crate", "native267", notice((text) => text.replace(/^serde \d.*\n/m, ""))))).toEqual([expect.stringMatching(/^Contents\/Resources\/NOTICE\.txt: does not name serde \d/)])
  // A notarized one has its ticket.
  expect(reasons(candidate("a ticket of Apple", "native267", { ticket: "s8ch, and the rest", stapled: true }))).toEqual([])
  // One for both processors runs here.
  expect(reasons(candidate("a Node for both", "native267", { made: (bundle) => cpSync(program("x86_64", "arm64"), node(bundle)) }))).toEqual([])
  expect(existsSync(mark), "a program of a candidate ran").toBe(false)
})

onMac("an archive that holds anything but the application is refused, and nothing of it is left", () => {
  const app = appBundle(CHANNEL)
  const wrong: [string, (folder: string) => void, string][] = [
    ["a file beside it", (packed) => write(join(packed, "Read me.txt"), ""), "the archive holds Read me.txt beside the application"],
    ["another application beside it", (packed) => cpSync(join(packed, app), join(packed, "Another.app"), { recursive: true, verbatimSymlinks: true }), "the archive holds Another.app beside the application"],
    ["a link beside it", (packed) => symlinkSync("/Applications", join(packed, "Applications")), "the archive holds Applications beside the application"],
    ["a link in it", (packed) => symlinkSync("/etc/hosts", join(packed, app, "Contents/Resources/hosts")), "Contents/Resources/hosts: is a link"],
    ["a file more", (packed) => write(join(packed, app, "Contents/Resources/more.txt"), ""), "the archive holds another application than the bundle"],
  ]
  for (const [name, archived, said] of wrong) {
    const bundle = candidate(`archive with ${name}`, "native267", { archived })
    expect(reasons(bundle), name).toEqual([])
    const into = join(folder, `unpacked with ${name}`)
    expect(() => unpack(bundle, into), name).toThrow(said)
    expect(readdirSync(into), name).toEqual([])
  }
})

onMac("a run speaks of one candidate: one that takes its place meanwhile is not unpacked, however good it is", () => {
  const [first, second] = [candidate("opened first"), candidate("built meanwhile")]
  const opened = openCandidate(first)
  expect(existsSync(unpackOpened(opened, join(folder, "before")))).toBe(true)
  renameSync(dirname(first), join(folder, "opened before"))
  renameSync(dirname(second), dirname(first))
  // The same files, released by another key: the documents that go into the evidence are not the ones that were checked.
  expect(reasons(first)).toEqual([])
  expect(() => unpackOpened(opened, join(folder, "after"))).toThrow("another candidate was put in the place of the one that was opened")
  expect(existsSync(join(folder, "after"))).toBe(false)
})

test("an application that nobody signed is released to users by no key of theirs, and as a candidate it says so", () => {
  const out = join(folder, "a prod release")
  const at = (file: string) => join(out, file)
  for (const extension of ["zip", "dmg"] as const) write(at(releaseFile(extension)), extension)
  const privateKey = generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" }) as string
  const publishedAt = "2026-12-24T00:00:00.000Z"
  const nobody = { signed: false, identity: null, teamId: null, notarized: false, stapled: false }
  const artifacts = [artifact(at(releaseFile("dmg")), "darwin", "arm64", "installer"), artifact(at(releaseFile("zip")), "darwin", "arm64", "updater-archive")]
  const input = { out, channel: "prod", version: "0.4.0", publishedAt, artifacts, sbom: `{"components":[{}]}`, macSigning: nobody, privateKey } as const
  const { signing } = writeRelease(input).artifacts[0]!
  expect(signing).toEqual({ type: "apple", ...nobody })
  // The same release, once clients trust its key.
  expect(() => writeRelease(input, testTrust(privateKey, publishedAt))).toThrow(/R6 unsigned mac build on prod[\s\S]*R6 mac build not notarized on prod/)
  expect(publishedTrust().keys.length).toBeGreaterThan(0)
})

onMac("what a program loads is read for every processor it is for", () => {
  const at = (name: string) => join(folder, "libraries", name)
  write(at("one.c"), "int one(void) { return 1; }\n")
  write(at("two.c"), "int one(void);\nint two(void) { return one(); }\n")
  const both = ["-arch", "x86_64", "-arch", "arm64"]
  execFileSync("clang", [...both, "-dynamiclib", "-install_name", "/opt/somewhere/one.dylib", "-o", at("one.dylib"), at("one.c")])
  execFileSync("clang", [...both, "-dynamiclib", "-install_name", "@rpath/two.dylib", "-o", at("two.dylib"), at("two.c"), at("one.dylib")])
  // One of its two halves loads what the other does not, and a tool that is asked for a file shows the half that runs here.
  execFileSync("clang", ["-arch", "x86_64", "-dynamiclib", "-install_name", "@rpath/three.dylib", "-o", at("three-x86_64"), at("two.c"), at("one.dylib")])
  execFileSync("clang", ["-arch", "arm64", "-dynamiclib", "-install_name", "@rpath/three.dylib", "-o", at("three-arm64"), at("one.c")])
  execFileSync("lipo", ["-create", at("three-x86_64"), at("three-arm64"), "-output", at("three.dylib")])
  for (const half of ["x86_64", "arm64"]) rmSync(at(`three-${half}`))
  const files = filesBelow(join(folder, "libraries"))
  expect(files.filter((file) => processors(file.bytes).length > 0).map((file) => [file.path, processors(file.bytes)])).toEqual(["one.dylib", "three.dylib", "two.dylib"].map((name) => [name, ["x86_64", "arm64"]]))
  // One that is found from the file that loads it, by its folder or by the folders it searches.
  execFileSync("clang", ["-arch", "arm64", "-dynamiclib", "-install_name", "@rpath/kept/four.dylib", "-o", at("four.dylib"), at("one.c")])
  mkdirSync(at("kept"))
  renameSync(at("four.dylib"), at("kept/four.dylib"))
  for (const [name, search] of [["five", ["-Wl,-rpath,@loader_path"]], ["six", ["-Wl,-rpath,@loader_path/kept"]]] as const)
    execFileSync("clang", ["-arch", "arm64", "-dynamiclib", "-install_name", `@rpath/${name}.dylib`, ...search, "-o", at(`${name}.dylib`), at("two.c"), at("kept/four.dylib")])
  const inside = filesBelow(join(folder, "libraries")).filter((file) => /(four|five|six)\.dylib$/.test(file.path))
  expect(linked(inside, join(folder, "libraries"))).toEqual({
    programs: ["five.dylib", "kept/four.dylib", "six.dylib"],
    libraries: ["/usr/lib/libSystem.B.dylib", "@rpath/kept/four.dylib"],
    problems: ["six.dylib loads @rpath/kept/four.dylib, which is neither a part of macOS nor of the application"],
  })
  expect(linked(files, join(folder, "libraries"))).toEqual({
    programs: ["one.dylib", "three.dylib", "two.dylib"],
    libraries: ["/opt/somewhere/one.dylib", "/usr/lib/libSystem.B.dylib"],
    problems: ["three.dylib", "two.dylib"].map((name) => `${name} loads /opt/somewhere/one.dylib, which is neither a part of macOS nor of the application`),
  })
  // A Java class begins like a library for several processors.
  expect(processors(Buffer.from("cafebabe0000003400290a0008001a09", "hex"))).toEqual([])
  expect(processors(Buffer.from("cafebabe", "hex"))).toEqual([])
})

onMac("the fence names no folder of the machine that built it", () => {
  const out = join(folder, "a build folder", "codepuppy_fence.node")
  buildFenceAddon({ out, buildId: "fence-case" })
  expect(tellingProblems("codepuppy_fence.node", readFileSync(out, "latin1"), machineFolders(dirname(out)))).toEqual([])
  expect(linked([{ path: "codepuppy_fence.node", bytes: readFileSync(out) }], dirname(out)).problems).toEqual([])
})

test("a folder is looked for in every way it is written, and one that everybody has is not", () => {
  const real = realpathSync("/var")
  expect(spellings("/var/folders/xy/build 1").toSorted()).toEqual(["/var/folders/xy/build 1", "/var/folders/xy/build%201", ...(process.platform === "darwin" ? ["/private/var/folders/xy/build 1", "/private/var/folders/xy/build%201"] : [])].toSorted())
  expect(real).toBeTruthy()
  const link = join(folder, "a link to it")
  mkdirSync(join(folder, "the real one"))
  symlinkSync(join(folder, "the real one"), link)
  expect(spellings(link)).toEqual(expect.arrayContaining([link, join(folder, "the real one")]))
  const [before, folders] = [process.env.TMPDIR, machineFolders("/", "/tmp")]
  for (const common of ["/", "/tmp", "/private/tmp"]) expect(folders).not.toContain(common)
  expect(folders).toEqual(expect.arrayContaining([repository, realpathSync(tmpdir())]))
  expect(process.env.TMPDIR).toBe(before)
})

onMac("a run has a folder of its own that is none of a developer's, though no candidate may name where that is", () => {
  const own = detachedFolder("a-case")
  try {
    expect(developerFolders().filter((path) => own.startsWith(path))).toEqual([])
    expect(developerFolders()).toContain(realpathSync(repository))
    expect(machineFolders().some((path) => own.startsWith(path))).toBe(true)
  } finally {
    rmSync(own, { recursive: true, force: true })
  }
})

test("what is said of uncommitted changes names no file that is in no commit", () => {
  expect(changedFiles("")).toEqual([])
  expect(changedFiles(" M scripts/a.ts\nM  scripts/b.ts\nR  old.ts -> /new secret.ts\n D gone.ts\n")).toEqual(["scripts/a.ts", "scripts/b.ts", "old.ts", "gone.ts"])
  expect(changedFiles(" M scripts/a.ts\n?? customer list.txt\nA  notes.md\n")).toEqual(["scripts/a.ts", "(2 files in no commit)"])
})

test("an application calls itself a release only when it was built to be signed as one, and one for developers never does", () => {
  const said = (channel: Channel) => [{ CODEPUPPY_SIGN: "1" }, { GITHUB_ACTIONS: "true" }, {}, { CODEPUPPY_SIGN: "0" }, { GITHUB_ACTIONS: "false" }].map((env) => originOf(channel, env))
  for (const channel of ["prod", "beta"] as const) expect(said(channel), channel).toEqual(["release", "release", "local", "local", "local"])
  expect(said("dev")).toEqual(["local", "local", "local", "local", "local"])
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

onMac("a release that is not newer than the released client is none", () => {
  for (const release of ["0.3.10", "0.3.9", "0.3.10-beta.2", "0.1.0"]) expect(() => candidate(`release ${release}`, "native267", { release }), release).toThrow(`${release} is not newer than the installed ${RELEASED_VERSION}`)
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
  const more: Record<string, string[]> = { "verify-scenes.ts": ["--evidence", temporary], "verify-on-screen.ts": ["--evidence", temporary, "--prepare"] }
  // The one that starts the candidate's own program goes last: what the others say is not hidden by it.
  for (const script of ["verify-t22-t25.ts", "verify-services.ts", "verify-permissions.ts", "verify-scenes.ts", "verify-on-screen.ts", "run-benchmarks.ts", "verify-candidate.ts"]) {
    const { status, stderr } = spawnSync(process.execPath, [join(import.meta.dir, script), "--bundle", bundle, ...(more[script] ?? [])], { encoding: "utf8", env: { ...process.env, TMPDIR: temporary } })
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

test("macOS takes the home of a detached run for that of whoever runs it", () => {
  const environment = detachedEnvironment(join(folder, "detached"))
  const home = execFileSync("/usr/bin/osascript", ["-l", "JavaScript", "-e", `ObjC.import("Foundation"); ObjC.unwrap($.NSHomeDirectory())`], { env: environment, encoding: "utf8" })
  expect(realpathSync(home.trim())).toBe(environment.HOME)
})

test("no harness of the native client names a home but through the shared one, which names it to macOS as well", () => {
  const shared = ["codepuppy-desktop/tests/support/home.rs"]
  const files = git("ls-files", "--cached", "--others", "--exclude-standard", "--", "scripts/native-package", "scripts/native-pages", "codepuppy-desktop/tests").split("\n")
  const own = files.filter((file) => /(?<!\.cases)\.(ts|rs)$/.test(file) && !shared.includes(file) && existsSync(join(repository, file)))
    .filter((file) => /(?<!const )\bHOME: |env\("HOME"|\("HOME", |\bCFFIXED_USER_HOME: /.test(readFileSync(join(repository, file), "utf8")))
  expect(own).toEqual([])
})
