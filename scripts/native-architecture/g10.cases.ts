// The G10 gate over the real tree and the evidence committed with it, and over both with one defect at a time. The one place that runs
// it is `scripts/native-architecture/gates.fast.test.ts`. It needs no candidate: what a candidate showed is in the evidence.
import { expect, test } from "bun:test"
import { join, resolve } from "node:path"
import { ENGINE_DIRECTORY, ENGINE_FILES, PRODUCT_NAMES, SERVICE_PROGRAMS, TICKET_FILE, forbiddenContents, missingContents } from "../native-package/candidate"
import { EVIDENCE_FILE, MANIFEST_FILE, SAMPLES, TRUST_FILE, UPGRADE_FILE, feedBridgeProblems } from "../native-package/release"
import { buildSbom, checkSbom, type RuntimeManifest } from "../native-package/sbom"
import { checkG10, collectG10Violations, G10_EVIDENCE, G10_GATE, readG10Inputs, type G10Inputs } from "./g10"
import { readWorkspaceSources } from "./rules"

const root = resolve(import.meta.dir, "../..")
const files = readWorkspaceSources(join(root, "codepuppy-desktop"))
const inputs = readG10Inputs(root)
type Tree = { files: Map<string, string>; inputs: G10Inputs }
/** How a ticket begins: the same twelve bytes in Google Chrome, Visual Studio Code, Telegram and nine more applications as their publishers released them. */
const TICKET = Buffer.from("7338636801000000f0050000", "hex").toString("latin1")

const found = ({ files, inputs }: Tree) => collectG10Violations(files, inputs).violations.map(({ rule, subject }) => `${rule}: ${subject}`)
const real = (): Tree => ({ files: new Map(files), inputs: { ...inputs, scripts: new Map(inputs.scripts), evidence: new Map(inputs.evidence) } })

function rust(file: string, from: string | RegExp, to: string): Tree {
  const tree = real()
  const text = tree.files.get(file)!
  const edited = text.replace(from, to)
  expect(edited, `${file} has ${from}`).not.toBe(text)
  tree.files.set(file, edited)
  return tree
}
function script(file: string, from: string | RegExp, to: string): Tree {
  const tree = real()
  const text = tree.inputs.scripts.get(file)!
  const edited = text.replaceAll(from, to)
  expect(edited, `${file} has ${from}`).not.toBe(text)
  tree.inputs.scripts.set(file, edited)
  return tree
}
function sample(file: string, edit: (text: string) => string): Tree {
  const tree = real()
  const path = `${SAMPLES}/${file}`
  const text = tree.inputs.evidence.get(path)!.toString("utf8")
  const edited = edit(text)
  expect(edited).not.toBe(text)
  tree.inputs.evidence.set(path, Buffer.from(edited))
  return tree
}
function claim(edit: (platforms: Record<string, any>) => void): Tree {
  const tree = real()
  const evidence = JSON.parse(tree.inputs.evidence.get(EVIDENCE_FILE)!.toString("utf8"))
  edit(evidence.platforms)
  tree.inputs.evidence.set(EVIDENCE_FILE, Buffer.from(JSON.stringify(evidence)))
  return tree
}

test("the real tree and its evidence hold", () => {
  expect(collectG10Violations(files, inputs).violations.map((item) => item.message)).toEqual([])
  expect(checkG10(files, inputs)).toEqual({
    proofs: 6,
    tests: 7,
    refused: 18,
    platforms: { "macOS-arm64": "verified-detached-candidate", "Windows-x64": "contracts-verified" },
  })
})

test("each part of the proof needs a test that runs", () => {
  const { target, file } = G10_GATE
  const manifest = "apps/desktop/Cargo.toml"
  expect(found(rust(manifest, `name = "${target}"`, `name = "another"`))).toEqual([`gate-test: ${target}`])
  expect(found(rust(file, "#[test]\nfn a_packaged", "#[test]\n#[ignore]\nfn a_packaged"))).toEqual([`gate-test: ${target}`, "proof: bundled-engine"])
  expect(found(rust(file, "#[test]\nfn a_packaged", `#[test]\n#[cfg(target_os = "linux")]\nfn a_packaged`))).toEqual([`gate-test: ${target}`, "proof: bundled-engine"])
  const cases: [string, string | RegExp, string][] = [
    ["clean-root", /"default\.dat"/g, `"other.dat"`],
    ["windows-contracts", "job_limit::KILL_ON_JOB_CLOSE |", ""],
    ["online-backup", "assert_eq!(ledger.backup(at), Err(PackagesDbError::Integrity));", ""],
    ["coexistence", "assert_eq!(documents(), before", "assert_eq!(before, before"],
    ["signed-release", "assert_eq!(verify(&bytes, &revoked), Err(ReleaseVerifyError::SigningKeyRevoked));", ""],
    ["bundled-engine", "command.env_clear()", "command"],
  ]
  for (const [subject, from, to] of cases) expect(found(rust(file, from, to)), subject).toEqual([`proof: ${subject}`])
})

test("a candidate holds nothing of Electron, of the TypeScript desktop or of a developer", () => {
  const at = (path: string, text = "") => [{ path, bytes: Buffer.from(text) }]
  const machine = ["/work/checkout"]
  const engine = (path: string) => `${ENGINE_DIRECTORY}/${path}`
  const refused: [string, string, string?][] = [
    ["an Electron archive", "Contents/Resources/app.asar"],
    ["has no place", "Contents/Resources/app.asar.unpacked/node.node"],
    ["an Electron runtime", "Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework"],
    ["an Electron runtime", "Contents/Frameworks/Squirrel.framework/Squirrel"],
    ["a Chromium runtime", "Contents/Frameworks/icudtl.dat"],
    ["a preload script", engine("preload.cjs")],
    ["a build of the Electron desktop", "Contents/Resources/out/main/index.js"],
    ["a source map", engine("sidecar.js.map")],
    ["has no place", "Contents/Resources/readme.md"],
    ["has no place", "Contents/MacOS/codepuppy-desktop"],
    ["has no place", engine("../other/index.js")],
    // The list of what is sealed has the name of the ticket, and a ticket lies in one place only.
    ["is no ticket of Apple", TICKET_FILE, "<plist version=\"1.0\">"],
    ["is no ticket of Apple", TICKET_FILE],
    ["has no place", "Contents/Resources/CodeResources", TICKET],
    ["has no place", "Contents/CodeResources.txt", TICKET],
    ["a link to Electron", `Contents/MacOS/${PRODUCT_NAMES.prod}`, "@rpath/Electron Framework.framework/Electron Framework"],
    ["Electron run as Node", engine(ENGINE_FILES.entry), `env.ELECTRON_RUN_AS_NODE = "1"`],
    ["Electron run as Node", "Contents/Info.plist", "<key>ELECTRON_RUN_AS_NODE</key><string>1</string>"],
    ["an import of Electron", engine(ENGINE_FILES.engine), `await import("electron")`],
    ["/work/checkout", engine(ENGINE_FILES.node), "/work/checkout/build"],
    ["/Users/somebody/", engine(ENGINE_FILES.fence), "/Users/somebody/fence.node"],
    ["/home/runner/", engine(ENGINE_FILES.engine), "/home/runner/work"],
  ]
  const secrets: [string, string][] = [
    ["a private key", `-----BEGIN RSA PRIVATE${" "}KEY-----\\n${"A".repeat(64)}`],
    ["a token of GitHub", ["gh", "o_", "a".repeat(36)].join("")],
    ["a key of a model provider", ["sk", "-or-v1-", "0".repeat(64)].join("")],
    ["a key of a model provider", ["sk", "-ant-api03-", "x".repeat(80)].join("")],
    ["a key of Google", ["AI", "za", "b".repeat(35)].join("")],
    ["a token of Slack", ["xo", "xb-", "1".repeat(12), "-", "2".repeat(12), "-", "d".repeat(24)].join("")],
    ["a token of npm", ["npm", "_", "c".repeat(36)].join("")],
    ["an address with a password", ["https://robot:", "hunter2", "@registry.example/"].join("")],
  ]
  // Also where a publisher built the file, and its words are not repeated.
  for (const [why, text] of secrets) for (const path of [engine(ENGINE_FILES.engine), engine("assets/some-package/index.js")]) expect(forbiddenContents(at(path, text), machine), why).toEqual([`${path}: holds ${why}`])
  for (const [why, path, text] of refused) expect(forbiddenContents(at(path, text), machine), path).toEqual([expect.stringContaining(why)])
  // Taking the variable away, comparing it, and the published files of others are none of that.
  const allowed: [string, string][] = [
    [TICKET_FILE, TICKET],
    [engine(ENGINE_FILES.entry), "delete process.env.ELECTRON_RUN_AS_NODE"],
    [engine(ENGINE_FILES.entry), `if (env.ELECTRON_RUN_AS_NODE === "1") leave()`],
    [engine("assets/web-tree-sitter/tree-sitter.wasm"), "/Users/runner/work/tree-sitter"],
    // How a program looks that knows the beginnings of such tokens, to take them out of what it sends.
    [`Contents/MacOS/${PRODUCT_NAMES.prod}`, "xoxb-xoxa-xoxp-xoxr-xoxs-constraintsallowed_toolsprivate-key-blockopenai-anthropic-key"],
    [engine("assets/some-package/index.js"), "-----BEGIN PRIVATE KEY----- is how a key begins"],
    [engine(ENGINE_FILES.engine), "https://user:${password}@example.org and https://example.org/a:b@c"],
  ]
  for (const [path, text] of allowed) expect(forbiddenContents(at(path, text), machine), text).toEqual([])
  // Of others too, a link to Electron or a folder of this machine is none.
  expect(forbiddenContents(at(engine("document-assets/node_modules/some-package/some.js.map"), "/Users/runner/work"), machine)).toEqual([])
  expect(forbiddenContents(at(engine("office-runtime/lib/some.py"), "/work/checkout/build"), machine)).toEqual([expect.stringContaining("/work/checkout")])
  expect(forbiddenContents(at(engine("office-runtime/lib/some.py"), secrets.map(([, text]) => text).join("\n")), machine).length).toBe(new Set(secrets.map(([why]) => why)).size - 1)
  // What this repository built for a service is not the word of a publisher.
  expect(forbiddenContents(at(engine("video-mcp/node_modules/@fugood/node-whisper-darwin-arm64/index.node"), "/Users/somebody/whisper"), machine)).toEqual([expect.stringContaining("/Users/somebody/")])
  // The driver knows the name of what other applications are made of.
  expect(forbiddenContents(at(engine(SERVICE_PROGRAMS.computerDriver), "Contents/Frameworks/Electron Framework.framework"), machine)).toEqual([])
  expect(forbiddenContents(at(engine(SERVICE_PROGRAMS.search), "Contents/Frameworks/Electron Framework.framework"), machine)).toEqual([expect.stringContaining("a link to Electron")])
  const missing = missingContents(new Set(), "prod")
  expect(new Set(missing).size).toBe(missing.length)
  for (const part of [...Object.values(ENGINE_FILES), ...Object.values(SERVICE_PROGRAMS), "video-mcp/server.js", "cua-mcp/server.js", "office-mcp/server.py", "document-runtime", "catalog-v2", "pinned-files.json"]) expect(missing).toContain(`${engine(part)}: missing`)
  expect(missing).toContain("Contents/Resources/NOTICE.txt: missing")
  // The program of another channel is not the one a package of this channel starts.
  expect(missingContents(new Set([`Contents/MacOS/${PRODUCT_NAMES.beta}`]), "prod")).toContain(`Contents/MacOS/${PRODUCT_NAMES.prod}: missing`)
})

test("a package keeps the names the native code looks for", () => {
  expect(found(rust("crates/codepuppy-platform/src/data_root.rs", `BuildChannel::Beta => "com.tide.codepuppy.native.beta"`, `BuildChannel::Beta => "com.tide.codepuppy.preview"`))).toEqual(["package-layout: beta"])
  expect(found(rust("apps/desktop/src/composition/managed_engine.rs", `engine.join("sidecar.js")`, `engine.join("main.js")`))).toEqual([`package-layout: ${ENGINE_FILES.entry}`])
  // Without its page the desktop shows a document as text, and says nothing of it.
  expect(found(rust("apps/desktop/src/composition/production.rs", `.join("office-page")`, `.join("office-preview")`))).toEqual(["package-layout: office-page"])
  // Nor of a formula or a diagram, which would be there as they were written.
  expect(found(rust("apps/desktop/src/composition/production.rs", `.join("drawing-page")`, `.join("drawings")`))).toEqual(["package-layout: drawing-page"])
})

test("a package has the identity of the released client and shares nothing else with it", () => {
  const [roots, production] = ["crates/codepuppy-platform/src/data_root.rs", "apps/desktop/src/composition/production.rs"]
  // The native release would open the data of the client it replaces.
  expect(found(rust(roots, `BuildChannel::Prod => "com.tide.codepuppy.native"`, `BuildChannel::Prod => "com.tide.codepuppy"`))).toEqual(["package-layout: prod", "package-layout: older client"])
  expect(found(rust(roots, `BuildChannel::Prod => "com.tide.codepuppy.native"`, `BuildChannel::Prod => "com.tide.CodePuppy"`))).toEqual(["package-layout: prod", "package-layout: older client"])
  expect(found(rust(roots, `["com.tide.codepuppy", `, `["com.tide.another", `))).toEqual(["package-layout: older client"])
  for (const service of ["Code Puppy Safe Storage", "Code Puppy Dev Safe Storage", "com.tide.codepuppy"]) expect(found(rust(production, `"com.tide.codepuppy.desktop"`, `"${service}"`)), service).toEqual(["package-layout: key store"])
  // A name nobody can read is none that was checked.
  expect(found(rust(production, "KeyStoreLabel::new(KEY_SERVICE, ", "KeyStoreLabel::new(service(), "))).toEqual(["package-layout: key store"])
  expect(found(rust(production, "fn sign_in_client()", "fn kept() { NSUserDefaults::standard(); }\nfn sign_in_client()"))).toEqual(["package-layout: preferences"])
})

test("the packaging scripts keep their checks and take nothing from an Electron build", () => {
  const builder = "packaging-script: build-candidate.ts"
  for (const call of ["forbiddenContents(", "missingContents(", "checkSbom(", "releaseProblems(", "NATIVE_ORIGIN: originOf(", " origin: originOf("]) expect(found(script("build-candidate.ts", call, "skip(")), call).toEqual([builder])
  for (const call of ["chooseBuild(", "= clientVersion()", "= versionProblems(", "...identityProblems(", "= desktopNotices(", "= applicationNotice(", "...noticeProblems("]) expect(found(script("build-candidate.ts", call, "skip")), call).toEqual([builder])
  for (const [name, call] of [["engine-runtime.ts", "placeNode("], ["engine-runtime.ts", "askNode("], ["engine-drive.ts", "= runningProblems("], ["detached.ts", "refuse(manifestProblems("], ["detached.ts", "...versionProblems("], ["detached.ts", "...identityProblems("], ["detached.ts", "...noticeProblems("]] as const)
    expect(found(script(name, call, "skip")), `${name} ${call}`).toEqual([`packaging-script: ${name}`])
  // Nothing of a candidate is chosen by whoever happens to build it.
  for (const line of [`Bun.which("node")`, "values.node", "values.version", "process.env.CODEPUPPY_SDK_MODE", "process.env.CODEPUPPY_NATIVE_BUILD"]) {
    for (const [name, at] of [["build-candidate.ts", "async function main() {"], ["engine-runtime.ts", "export async function buildEngineRuntime("]] as const)
      expect(found(script(name, at, `const taken = ${line}\n${at}`)), `${name} ${line}`).toEqual([`packaging-script: ${name}`])
  }
  for (const call of ["driveEngine(", "lsof", `"--engine-smoke"`]) expect(found(script("verify-candidate.ts", call, "skip")), call).toEqual(["packaging-script: verify-candidate.ts"])
  // A released client is started only where it reaches no keychain and no server, and installs only what was looked at.
  for (const [call, instead] of [[`"a keychain is in reach"`, `""`], ["request.targetBundleURL", "installed"], ["= await offer(native, true)", "= await offer(native, false)"], ["!request.launchAfterInstallation", "true"]] as const)
    expect(found(script("verify-upgrade.ts", call, instead)), call).toEqual(["packaging-script: verify-upgrade.ts"])
  for (const line of ["packages/ui-mac/out/main/index.js", "../../packages/ui-mac/src/main/sidecar.ts", "electron-builder", "/Users/somebody/checkout/"]) {
    expect(found(script("build-candidate.ts", "async function main() {", `const taken = "${line}"\nasync function main() {`)), line).toEqual([builder])
  }
})

test("the release documents verify byte by byte and under their own key only", () => {
  const own = `${MANIFEST_FILE}.sig`
  // Without a manifest that verifies, nothing can be said of the release the evidence names.
  const unverified = ["release: signature", "platform-evidence: macOS-arm64"]
  expect(found(sample(MANIFEST_FILE, (text) => text.replace(/"version": "0/, `"version": "1`)))).toEqual(unverified)
  expect(found(sample(MANIFEST_FILE, (text) => text + " "))).toEqual(unverified)
  expect(found(sample(own, (text) => (text.startsWith("A") ? "B" : "A") + text.slice(1)))).toEqual(unverified)
  expect(found(sample(TRUST_FILE, (text) => text.replace(`"active"`, `"revoked"`)))).toEqual(unverified)
  const feed = [...inputs.evidence.keys()].map((path) => path.split("/").at(-1)!).find((name) => name.endsWith(".yml"))!
  expect(found(sample(feed, (text) => text.replace(/size: \d+/, "size: 1")))).toEqual([`release: ${feed}`])
  const published = real()
  published.inputs.publishedTrust = JSON.parse(inputs.evidence.get(`${SAMPLES}/${TRUST_FILE}`)!.toString("utf8"))
  expect(found(published)).toEqual(["release: published trust"])
  const missing = real()
  missing.inputs.evidence.delete(`${SAMPLES}/${own}`)
  expect(found(missing)).toEqual(["release: samples", "platform-evidence: macOS-arm64"])
})

test("the signed digest of the bill is checked whatever became of Cargo.lock", () => {
  const { cargoLockSha256, candidateBuildCommit } = JSON.parse(inputs.evidence.get(EVIDENCE_FILE)!.toString("utf8")).platforms["macOS-arm64"].release
  // The copy beside the evidence and not the commit: a squash merge leaves no clone with the commit of the candidate.
  const kept = `${SAMPLES}/Cargo.lock`
  const built = inputs.evidence.get(kept)!.toString("utf8")
  expect(new Bun.CryptoHasher("sha256").update(built).digest("hex")).toBe(cargoLockSha256)
  /** The tree after a dependency went on, with `copy` beside the evidence and `known` at the commit of the candidate. */
  const moved = (tree: Tree, { copy, known }: { copy?: string; known?: string } = { copy: built }): Tree => {
    const evidence = new Map(tree.inputs.evidence)
    evidence.delete(kept)
    if (copy !== undefined) evidence.set(kept, Buffer.from(copy))
    return {
      files: new Map(tree.files).set("Cargo.lock", built + '\n[[package]]\nname = "one-more"\nversion = "1.0.0"\n'),
      inputs: { ...tree.inputs, evidence, cargoLockAt: (commit) => (commit === candidateBuildCommit ? known : undefined) },
    }
  }
  expect(found(moved(real())), "the copy, and a commit nobody has").toEqual([])
  expect(found(moved(real(), { known: built })), "the commit, and no copy").toEqual([])
  const swapped = sample("runtime-manifest.json", (text) => text.replace(/"sha256": "[0-9a-f]{64}"/, `"sha256": "${"0".repeat(64)}"`))
  for (const tree of [swapped, moved(swapped)]) expect(found(tree)).toEqual(["sbom: digest", "sbom: candidate"])

  const [lock, mac] = ["sbom: Cargo.lock", "platform-evidence: macOS-arm64"]
  expect(found(moved(real(), {})), "no copy, and a commit nobody has").toEqual([lock])
  expect(found(moved(real(), { known: built + "# another\n" })), "another file at that commit").toEqual([lock])
  expect(found(moved(real(), { copy: built + "# another\n", known: built })), "another file beside the evidence").toEqual([lock])
  const says: [string, (release: any, facts: any) => void, string[]][] = [
    ["no digest", (release) => delete release.cargoLockSha256, [lock]],
    ["another digest", (release) => (release.cargoLockSha256 = "0".repeat(64)), [lock]],
    ["no commit", (release) => delete release.candidateBuildCommit, [lock]],
    ["another commit", (release) => (release.candidateBuildCommit = "0".repeat(40)), [lock]],
    ["another commit on both sides", (release, facts) => (release.candidateBuildCommit = facts.candidate.sourceCommit = "0".repeat(40)), [lock]],
    ["another bill", (release) => (release.sbomSha256 = "0".repeat(64)), [mac]],
  ]
  for (const [name, edit, expected] of says) {
    const tree = claim((all) => edit(all["macOS-arm64"].release, all["macOS-arm64"]))
    expect(found(tree), name).toEqual(expected)
    expect(found(moved(tree)), name + ", later").toEqual(expected)
  }
})

test("the bill names every crate and file, and depends on them alone", () => {
  const runtime = JSON.parse(inputs.evidence.get(`${SAMPLES}/runtime-manifest.json`)!.toString("utf8")) as RuntimeManifest
  const input = { name: "candidate", version: "1.0.0", channel: "dev", timestamp: "2026-12-22T00:00:00.000Z", cargoLock: files.get("Cargo.lock")!, runtime }
  const bill = buildSbom(input)
  expect(buildSbom({ ...input, runtime: { ...runtime, files: runtime.files.toReversed() } })).toBe(bill)
  expect(checkSbom(bill, input)).toEqual([])
  const crates = (Bun.TOML.parse(input.cargoLock) as { package: unknown[] }).package.length
  const { bomFormat, specVersion, components } = JSON.parse(bill)
  expect([bomFormat, specVersion, components.length]).toEqual(["CycloneDX", "1.6", crates + runtime.files.filter((file) => !("link" in file)).length + (runtime.components?.length ?? 0) + 2])
  expect(checkSbom(bill.replace(`"1.6"`, `"1.5"`), input)).toHaveLength(2)
  // Where a crate comes from is written into the bill: an address with an account or a folder of the builder's is not.
  for (const source of [["git+https://robot:", "hunter2", "@example.org/repo#abc"].join(""), "git+https://token@example.org/repo?branch=main#abc", "git+file:///srv/repo#abc", "registry+file:///srv/index"]) {
    const cargoLock = `${input.cargoLock}\n[[package]]\nname = "one-more"\nversion = "1.0.0"\nsource = "${source}"\n`
    expect(checkSbom(buildSbom({ ...input, cargoLock }), { ...input, cargoLock }), source).toEqual(["one-more comes from an address that is for the builder only"])
  }
  expect(checkSbom(bill, { ...input, runtime: { ...runtime, files: [...runtime.files, { path: "more.js", bytes: 1, sha256: "0".repeat(64) }] } })).toEqual([expect.stringContaining("more.js")])
  expect(checkSbom(bill, { ...input, cargoLock: input.cargoLock.replace(/checksum = "[0-9a-f]{4}/, `checksum = "zzzz`) })).toHaveLength(1)
})

test("the feed names the files of the release, and says which installed version it replaces", () => {
  const { updater, artifacts, version } = JSON.parse(inputs.evidence.get(`${SAMPLES}/${MANIFEST_FILE}`)!.toString("utf8"))
  const feed = inputs.evidence.get(`${SAMPLES}/${updater.feeds[0].filename}`)!.toString("utf8")
  expect(feedBridgeProblems({ feed, platform: "darwin", artifacts, installed: "0.3.10" })).toEqual([])
  // Such a client does not take this one: it has a newer version already. A release that replaces it needs a higher one.
  expect(feedBridgeProblems({ feed, platform: "darwin", artifacts, installed: "99.0.0" })).toEqual([`${version} is not newer than the installed 99.0.0`])
  const order = ["0.3.10", "0.4.0-alpha.1", "0.4.0-beta.1", "0.4.0-beta.2", "0.4.0-beta.10", "0.4.0", "0.4.1-beta.1", "0.10.0"]
  for (const [at, installed] of order.entries())
    for (const [than, offered] of order.entries())
      expect(feedBridgeProblems({ feed: feed.replace(version, offered), platform: "darwin", artifacts, installed }), `${offered} over ${installed}`).toEqual(than > at ? [] : [`${offered} is not newer than the installed ${installed}`])
})

test("a released client updates itself to the version of the candidate, and its data stays as it was", () => {
  const upgraded = (edit: (seen: any) => void) => {
    const tree = real()
    const seen = JSON.parse(inputs.evidence.get(UPGRADE_FILE)!.toString("utf8"))
    edit(seen)
    tree.inputs.evidence.set(UPGRADE_FILE, Buffer.from(JSON.stringify(seen)))
    return found(tree)
  }
  expect(upgraded(() => {})).toEqual([])
  const claims: [string, (seen: any) => void, string][] = [
    ["another application", (seen) => (seen.native.bundleId = "com.tide.codepuppy.native"), "identity"],
    ["a client that takes another one", (seen) => (seen.released.requirement = seen.released.requirement.replace("com.tide.codepuppy", "com.example")), "identity"],
    ["a client of no version", (seen) => delete seen.released.version, "exchange"],
    ["another version", (seen) => (seen.update.offered = "0.0.1"), "exchange"],
    ["a second application beside it", (seen) => (seen.update.startableApplications = 2), "exchange"],
    ["a changed file", (seen) => (seen.data.changed = 1), "data"],
    ["no file to compare", (seen) => (seen.data.files = 0), "data"],
  ]
  for (const [name, edit, subject] of claims) expect(new Set(upgraded(edit)), name).toEqual(new Set([`upgrade: ${subject}`]))
  // A client that has the version already takes no update, whatever the record says of one.
  expect(upgraded((seen) => (seen.released.version = seen.update.offered))).toEqual(["release: latest-mac.yml"])
  const silent = real()
  silent.inputs.evidence.delete(UPGRADE_FILE)
  expect(found(silent)).toEqual(["upgrade: record"])
})

test("a platform is verified by facts of its own only, and leaves no process behind", () => {
  const [mac, windows] = ["platform-evidence: macOS-arm64", "platform-evidence: Windows-x64"]
  const only = (tree: Tree, subject: string, name: string) => {
    const subjects = found(tree)
    expect(subjects.length, name).toBeGreaterThan(0)
    expect(new Set(subjects), name).toEqual(new Set([subject]))
  }
  /** What was seen on a Mac, with the host, the platform and the signature of Windows. */
  const windowsWords = (mac: any) => ({
    ...structuredClone(mac), host: { platform: "win32", arch: "x64" }, signing: { authenticode: "Valid" }, status: "verified-detached-candidate",
    candidate: { ...structuredClone(mac.candidate), platform: "Windows-x64" },
  })
  const windowsClaims: [string, (platforms: Record<string, any>) => void][] = [
    ["installed without facts", (all) => (all["Windows-x64"].status = "verified-installed-candidate")],
    ["detached without facts", (all) => (all["Windows-x64"].status = "verified-detached-candidate")],
    ["the facts of a Mac", (all) => (all["Windows-x64"] = structuredClone(all["macOS-arm64"]))],
    ["the facts of a Mac under its own host", (all) => (all["Windows-x64"] = { ...structuredClone(all["macOS-arm64"]), host: { platform: "win32", arch: "x64" }, status: "verified-installed-candidate" })],
    ["the run of a Mac with every word of it turned", (all) => (all["Windows-x64"] = windowsWords(all["macOS-arm64"]))],
    ["the archive of a Mac under another name", (all) => {
      const facts = windowsWords(all["macOS-arm64"])
      for (const file of facts.release.artifacts) file.filename = file.filename.replace("mac-arm64", "win-x64").replace(/dmg|zip/, "exe")
      facts.execution.installedFrom = facts.release.artifacts[1].filename
      facts.execution.engine.entry = facts.execution.engine.entry.replace(/[^/]+\.app\/Contents\/Resources/, "Code Puppy")
      all["Windows-x64"] = facts
    }],
    ["a word of its own", (all) => (all["Windows-x64"].status = "ready")],
    ["no gap", (all) => (all["Windows-x64"].unverified = [])],
    ["a contract nobody tests", (all) => (all["Windows-x64"].contracts[0].test = "a_test_that_is_not_there")],
    ["no contract", (all) => (all["Windows-x64"].contracts = [])],
    ["nothing said", (all) => delete all["Windows-x64"]],
  ]
  for (const [name, edit] of windowsClaims) only(claim(edit), windows, name)
  const macClaims: [string, (facts: any) => void][] = [
    ["a child left", (facts) => (facts.execution.ownedChildrenAfterExit = 1)],
    ["a child of the engine left", (facts) => (facts.execution.engine.ownedChildrenAfterExit = 1)],
    ["children not counted", (facts) => delete facts.execution.ownedChildrenAfterExit],
    ["a file of the developer", (facts) => (facts.execution.session.developerFiles = 1)],
    ["a file of Electron", (facts) => (facts.execution.engine.electronFiles = 1)],
    ["an engine that failed", (facts) => (facts.execution.engine.exit = 1)],
    ["no turn", (facts) => (facts.execution.session.turn.modelRequests = [])],
    ["an open door", (facts) => (facts.execution.session.handshake.withoutPassword = 200)],
    ["a changed older client", (facts) => (facts.execution.olderClient.filesChanged = 1)],
    ["files outside the data root", (facts) => (facts.execution.dataRoot.filesOutside = 1)],
    ["a source nobody can look up", (facts) => facts.candidate.modified.push(" M codepuppy-desktop/Cargo.toml")],
    ["installed without a signature", (facts) => (facts.status = "verified-installed-candidate")],
    ["silent about notarization", (facts) => (facts.unverified = ["a window on a screen"])],
    ["another host", (facts) => (facts.host.arch = "x64")],
    ["a candidate of another platform", (facts) => (facts.candidate.platform = "Windows-x64")],
    ["an artifact of another platform", (facts) => (facts.release.artifacts[1].filename = "codepuppy-win-x64.exe")],
    ["an artifact nobody signed for", (facts) => (facts.release.artifacts[1].sha256 = "0".repeat(64))],
    ["no artifact", (facts) => (facts.release.artifacts = [])],
    ["another archive than the released one", (facts) => (facts.execution.installedFrom = "codepuppy.zip")],
    ["an engine outside an application", (facts) => (facts.execution.engine.entry = "engine/sidecar.js")],
    ["another manifest", (facts) => (facts.release.manifestSha256 = "0".repeat(64))],
    ["the published trust", (facts) => (facts.release.acceptedByPublishedTrust = true)],
  ]
  for (const [name, edit] of macClaims) only(claim((all) => edit(all["macOS-arm64"])), mac, name)
  expect(found(claim((all) => (all["Linux-x64"] = { status: "unverified" })))).toEqual(["platform-evidence: Linux-x64"])
})

test("evidence that is not there is a violation", () => {
  const tree = real()
  tree.inputs.evidence = new Map()
  expect(() => checkG10(tree.files, tree.inputs)).toThrow(G10_EVIDENCE)
})

test("the committed T25 report is judged by what each of its runs saw", () => {
  const measured = (edit: (report: any) => void) => {
    const tree = real()
    const report = JSON.parse(inputs.benchmarks!)
    edit(report)
    tree.inputs.benchmarks = JSON.stringify(report)
    return collectG10Violations(tree.files, tree.inputs).violations.map(({ rule, message }) => [rule, message] as const)
  }
  expect(measured(() => {})).toEqual([])
  /** One run of the combined cell; every number the cells hold stays as it was. */
  const run = (edit: (measured: any) => void) => measured((report) => edit(report.raw.at(-1).measured))
  const cases: [string, ReturnType<typeof run>, string][] = [
    ["a connection nobody used", run((one) => (one.zeroPerRunParts.unusedConnections[Object.keys(one.zeroPerRunParts.unusedConnections)[0]!] = 1)), "unusedConnections is 0, of "],
    ["connectors the engine does not know", run((one) => (one.found.connectorsKnownToTheEngine = 0)), "the engine knew 0 connectors of 30"],
    ["a connector that was started", run((one) => (one.found.connectorsStarted = 1)), "1 connectors were started"],
    ["fewer providers", run((one) => (one.found.installed.providers = 0)), '"providers":0'],
    ["a second event stream", run((one) => Object.assign(one.connections.engine, { accepted: one.connections.engine.accepted + 1, eventStreams: 2 })), "the event streams are"],
    ["another candidate", measured((report) => report.candidate.modified.push(" M codepuppy-desktop/Cargo.toml")), "no committed candidate"],
    ["a cell of its own", measured((report) => (report.cells[0].counters.releases.p50 += 1)), "not what its raw runs come to"],
  ]
  for (const [name, violations, said] of cases) {
    expect(new Set(violations.map(([rule]) => rule)), name).toEqual(new Set(["benchmarks"]))
    expect(violations.map(([, message]) => message).join("\n"), name).toContain(said)
  }
  for (const text of [undefined, "", "null", "{}"]) {
    const tree = real()
    tree.inputs.benchmarks = text
    expect(found(tree), String(text)).toContain("benchmarks: T25")
  }
})
