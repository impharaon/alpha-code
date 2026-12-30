// G10 (ADR-059#runtime, ADR-060#boundaries, ADR-063#entry, plan.md G10): a native candidate carries what it needs and nothing
// of the Electron desktop, its release documents can be checked by anybody, and what is said of a platform was seen on it.
// - gate-test, proof: the T09/T23 test target is registered, runs by default and skips nothing, and a test of it proves each
//   part of PROOFS.
// - bundle-rule: the rules of `scripts/native-package/candidate.ts` refuse every sample of REFUSED and take a plain candidate.
// - package-layout: a package has the folders and names the native code looks for. It has the identity of the released client, so it
//   takes its place, and shares nothing else with it: not its data root, its key store entries or its preferences.
// - packaging-script: the builder and the detached check use those rules, and neither takes anything from an Electron build, a Node of
//   whoever runs it or a version from anywhere but the workspace.
// - release, sbom: the committed samples of a real candidate verify byte by byte, under the key of that candidate only, and the bill
//   its signed manifest names can be made again from the lock file it was built with, which is kept among those samples.
// - upgrade: a released client of the same identity updated itself to that version, and none of its data changed.
// - platform-evidence: a platform is called verified only by facts of a host of that platform, over artifacts its release signs for
//   that platform, with no process left behind.
// - benchmarks: the committed T25 report is of a committed candidate, and everything `scripts/native-package/benchmarks.ts` asks of
//   it holds in every single run.
// It reads the evidence of a candidate; it does not build or run one. `verify-candidate.ts` does.
import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { existsSync, readFileSync, readdirSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { RELEASE_CHANNELS, verifyReleaseManifestBytes, type ReleaseManifestV1 } from "../native-package/release-manifest"
import { receiptOf } from "./records"
import { APP_IDS, BILL_NAME, DATA_ROOTS, ENGINE_DIRECTORY, ENGINE_FILES, NOTICE_FILE, PRODUCT_NAMES, RUNTIME_MANIFEST, SBOM_FILE, SERVICES, SERVICE_PROGRAMS, forbiddenContents, missingContents } from "../native-package/candidate"
import { reportProblems } from "../native-package/benchmarks"
import { EVIDENCE_FILE, MANIFEST_FILE, SAMPLES, TRUST_FILE, UPGRADE_FILE, feedBridgeProblems } from "../native-package/release"
import { buildSbom, checkSbom, type RuntimeManifest } from "../native-package/sbom"
import { type GateTest, readGateTests } from "./gate-tests"

export type G10Rule = "gate-test" | "proof" | "bundle-rule" | "package-layout" | "packaging-script" | "release" | "sbom" | "upgrade" | "platform-evidence" | "benchmarks"
export type G10Violation = { rule: G10Rule; subject: string; location: string; message: string }
export type G10Inputs = {
  /** `scripts/native-package/*.ts` by file name. */
  scripts: Map<string, string>
  /** The folder of the evidence, and its files by their path in it. */
  folder: string
  evidence: Map<string, Buffer>
  publishedTrust: unknown
  /** `codepuppy-desktop/Cargo.lock` at a commit, or nothing when this repository does not have the commit. */
  cargoLockAt: (commit: string) => string | undefined
  /** The committed T25 report. */
  benchmarks: string | undefined
}

export const G10_GATE = { target: "candidate_packaging_and_backup", file: "tests/integration/candidate_packaging_and_backup.rs" }
export const G10_EVIDENCE = dirname(receiptOf("g10-evidence.json"))
export const G10_BENCHMARKS = receiptOf("t25-benchmarks.json")
const SCRIPTS = "scripts/native-package"
const APP = "apps/desktop"
const PRODUCTION = `${APP}/src/composition/production.rs`
const DATA_ROOT = "crates/codepuppy-platform/src/data_root.rs"
const ENGINE = "apps/desktop/src/composition/managed_engine.rs"

type Proof = { subject: string; settles: string; words: string[]; asserts: string[]; text?: RegExp }
const PROOFS: Proof[] = [
  {
    subject: "clean-root", settles: "every channel starts on a clean root of its own beside an older client",
    words: ["prepare_channel_root", "native_data_dir", "owner_only_effective", "ELECTRON_DATA_DIRS", "BuildChannel::ALL"], asserts: ["ElectronRoot", "tree"], text: /^default\.dat$/,
  },
  {
    subject: "windows-contracts", settles: "the Windows access list, job and launcher keep their contract",
    words: ["windows_owner_only_acl_args", "build_windows_fence", "WindowsLauncherDescriptor"], asserts: ["KILL_ON_JOB_CLOSE", "owner_only_acl_commands"],
  },
  {
    subject: "online-backup", settles: "a ledger in use is backed up whole and a damaged one is refused",
    words: ["spawn", "integrity_check", "restore_from_backup"], asserts: ["backup", "restore_from_backup", "Integrity"],
  },
  {
    subject: "coexistence", settles: "an older client and the native desktop share no state and run each task once",
    words: ["ELECTRON_DATA_DIRS", "run_background_schedule", "PackagesDb", "spawn"], asserts: ["runs_of", "prompts_of", "documents"],
  },
  {
    subject: "signed-release", settles: "a release is accepted only as it was signed, and a client of today can update to it",
    words: ["verify_release_manifest", "Ed25519Verifier"], asserts: ["SignatureInvalid", "SigningKeyRevoked", "ManifestRevoked", "UnknownSigningKey"],
    text: /feedBridgeProblems[\s\S]*checkSbom|checkSbom[\s\S]*feedBridgeProblems/,
  },
  {
    subject: "bundled-engine", settles: "the real program runs the engine of its own package and no other",
    words: ["install_engine", "leave_another_engine", "env_clear"], asserts: ["success", "canonicalize"], text: /^--engine-smoke$/,
  },
]

/** What the replaced client calls itself in its development build (`app.setName`), and nobody's package. */
const OLDER_DEV_NAME = "Code Puppy Dev"

/** What no candidate may contain, one sample each. */
const engine = (path: string) => `${ENGINE_DIRECTORY}/${path}`
const REFUSED: { subject: string; path: string; text: string }[] = [
  { subject: "app.asar", path: "Contents/Resources/app.asar", text: "" },
  { subject: "Electron framework", path: "Contents/Frameworks/Electron Framework.framework/Electron Framework", text: "" },
  { subject: "Chromium resources", path: "Contents/Resources/chrome_100_percent.pak", text: "" },
  { subject: "preload script", path: engine("preload.js"), text: "" },
  { subject: "TypeScript host", path: "Contents/Resources/out/main/index.js", text: "" },
  { subject: "renderer", path: "Contents/Resources/out/renderer/index.html", text: "" },
  { subject: "stray file", path: "Contents/Resources/notes.txt", text: "" },
  { subject: "linked Electron", path: `Contents/MacOS/${PRODUCT_NAMES.prod}`, text: "\u0000@rpath/Electron Framework.framework/Electron Framework\u0000" },
  { subject: "Electron as Node", path: engine(ENGINE_FILES.entry), text: `spawn(process.execPath, { env: { ELECTRON_RUN_AS_NODE: "1" } })` },
  { subject: "Electron import", path: engine(ENGINE_FILES.entry), text: `import { app } from "electron"` },
  { subject: "Electron require", path: engine(ENGINE_FILES.engine), text: `const { app } = require("electron/main")` },
  { subject: "checkout", path: engine(ENGINE_FILES.engine), text: `const root = "/work/checkout/packages/opencode"` },
  { subject: "checkout in a published file", path: engine(ENGINE_FILES.node), text: "/work/checkout/node" },
  { subject: "macOS home", path: engine(ENGINE_FILES.ext), text: `const root = "/Users/somebody/project"` },
  { subject: "temporary folder", path: engine(ENGINE_FILES.fence), text: "/private/var/folders/ab/0123456789abcdefghijklmnopqrst/T/fence.o" },
  { subject: "private key", path: engine("assets/some-package/index.js"), text: ["-----BEGIN PRIVATE", ` KEY-----\n${"A".repeat(64)}`].join("") },
  { subject: "token", path: engine(ENGINE_FILES.engine), text: ["gh", "p_", "a".repeat(36)].join("") },
  { subject: "Windows home", path: `Contents/MacOS/${PRODUCT_NAMES.prod}`, text: "C:\\Users\\somebody\\project" },
]

export type PlatformStatus = "unverified" | "contracts-verified" | "verified-detached-candidate" | "verified-installed-candidate"
const STATUSES: PlatformStatus[] = ["unverified", "contracts-verified", "verified-detached-candidate", "verified-installed-candidate"]
/**
 * The host whose facts speak for a platform, what is missing there while nobody has signed for it, what its artifacts are called,
 * where the files of an application lie and how its programs end.
 */
const PLATFORMS = {
  "macOS-arm64": { platform: "darwin", arch: "arm64", signature: /notariz/i, artifact: /-mac-arm64\.(dmg|zip)$/, place: /\.app\/Contents\//, program: /(?<!\.exe)$/ },
  "Windows-x64": { platform: "win32", arch: "x64", signature: /authenticode/i, artifact: /-win-x64\.(exe|zip)$/, place: /^(?!.*\.app\/)/, program: /\.exe$/ },
} as const

const sha256 = (bytes: Buffer | string) => createHash("sha256").update(bytes).digest("hex")
const nameOf = (word: string, names: Set<string>) => [...names].some(name => name === word || name.split("::").includes(word) || name.endsWith("::" + word))

/** Reads what G10 judges besides the Rust sources. */
export function readG10Inputs(root: string): G10Inputs {
  const folder = join(root, G10_EVIDENCE)
  const list = (from: string) => (existsSync(from) ? readdirSync(from, { recursive: true, withFileTypes: true }) : []).filter(entry => entry.isFile())
  const evidence = new Map(list(folder).map(entry => {
    const path = join(entry.parentPath, entry.name)
    return [path.slice(folder.length + 1).replaceAll("\\", "/"), readFileSync(path)] as const
  }))
  const scripts = new Map(list(join(root, SCRIPTS)).filter(entry => entry.name.endsWith(".ts")).map(entry => [entry.name, readFileSync(join(entry.parentPath, entry.name), "utf8")] as const))
  const cargoLockAt = (commit: string) => {
    const shown = spawnSync("git", ["show", `${commit}:codepuppy-desktop/Cargo.lock`], { cwd: root, encoding: "utf8", maxBuffer: 1 << 26 })
    return shown.status === 0 ? shown.stdout : undefined
  }
  const benchmarks = existsSync(join(root, G10_BENCHMARKS)) ? readFileSync(join(root, G10_BENCHMARKS), "utf8") : undefined
  return { scripts, folder: G10_EVIDENCE, evidence, publishedTrust: JSON.parse(readFileSync(join(root, "docs/contracts/desktop-release-manifest.trust.json"), "utf8")), cargoLockAt, benchmarks }
}

export function collectG10Violations(files: Map<string, string>, inputs: G10Inputs): { violations: G10Violation[]; tests: number; platforms: Record<string, string> } {
  const violations: G10Violation[] = []
  const report = (rule: G10Rule, subject: string, location: string, message: string) => void violations.push({ rule, subject, location, message: `G10 ${location}: ${rule}: ${message}` })

  const { tests, problems } = readGateTests(files, APP, G10_GATE.target, G10_GATE.file)
  for (const problem of problems) report("gate-test", G10_GATE.target, problem.location, problem.message)
  const running = tests.filter(test => !test.skipped)
  const proves = (proof: Proof, test: GateTest) =>
    proof.words.every(word => nameOf(word, test.words) || test.paths.has(word))
    && proof.asserts.every(word => test.assertions.some(names => nameOf(word, names)))
    && (!proof.text || [...test.strings].some(text => proof.text!.test(text)))
  for (const proof of PROOFS) {
    if (!running.some(test => proves(proof, test))) {
      report("proof", proof.subject, G10_GATE.file + ":1", `no test proves that ${proof.settles} (it reaches ${proof.words.join(", ")} and asserts on ${proof.asserts.join(", ")})`)
    }
  }

  checkBundleRules(report)
  checkLayout(files, report)
  checkScripts(inputs.scripts, report)
  const manifest = checkRelease(files, inputs, report)
  if (manifest) checkUpgrade(inputs, manifest, report)
  const platforms = checkPlatforms(files, inputs, manifest, report)
  checkBenchmarks(inputs.benchmarks, report)
  return { violations, tests: running.length, platforms }
}
type Report = (rule: G10Rule, subject: string, location: string, message: string) => void

function checkBundleRules(report: Report) {
  const location = SCRIPTS + "/candidate.ts"
  const machine = ["/work/checkout"]
  for (const { subject, path, text } of REFUSED) {
    if (forbiddenContents([{ path, bytes: Buffer.from(text) }], machine).length === 0) report("bundle-rule", subject, location, `a candidate with ${path} (${subject}) is not refused`)
  }
  // One that names no file is there when anything lies in its place.
  const services = SERVICES.filter(service => service.destination !== NOTICE_FILE)
    .flatMap(({ destination, requiredFiles }) => (requiredFiles.length > 0 ? requiredFiles.map(file => `${destination}/${file}`) : [destination]))
    .filter((path, _, all) => !all.some(other => other.startsWith(`${path}/`)) && !Object.values(SERVICE_PROGRAMS).some(program => program.startsWith(`${path}/`)))
  const names = [
    "Contents/Info.plist", "Contents/PkgInfo", "Contents/_CodeSignature/CodeResources", `Contents/MacOS/${PRODUCT_NAMES.prod}`, `Contents/Resources/${SBOM_FILE}`, `Contents/Resources/${NOTICE_FILE}`, "Contents/Resources/icon.icns",
    ...new Set([...Object.values(ENGINE_FILES), RUNTIME_MANIFEST, "node/LICENSE", "assets/web-tree-sitter/tree-sitter.wasm", ...Object.values(SERVICE_PROGRAMS), ...services].map(engine)),
  ]
  // The engine takes the variable out of what its children inherit; that is no use of Electron.
  const plain = names.map(path => ({ path, bytes: Buffer.from(path.endsWith(".js") ? "delete env.ELECTRON_RUN_AS_NODE" : "") }))
  const wrong = [...forbiddenContents(plain, machine), ...missingContents(new Set(names), "prod")]
  if (wrong.length > 0) report("bundle-rule", "plain candidate", location, `a plain candidate is refused: ${wrong[0]}`)
  for (const path of names) {
    if (missingContents(new Set(names.filter(name => name !== path)), "prod").length === 0) report("bundle-rule", path, location, `a candidate without ${path} is not refused`)
  }
}

function checkLayout(files: Map<string, string>, report: Report) {
  const roots = files.get(DATA_ROOT) ?? ""
  const names = new Map([...(roots.match(/fn native_data_dir[\s\S]*?\n}/)?.[0] ?? "").matchAll(/BuildChannel::(\w+) => "([^"]+)"/g)].map(found => [found[1]!.toLowerCase(), found[2]!]))
  for (const [channel, folder] of Object.entries(DATA_ROOTS)) {
    if (names.get(channel) !== folder) report("package-layout", channel, DATA_ROOT + ":1", `the data root of ${channel} is ${names.get(channel)}, and its package says ${folder}`)
  }
  if (names.size !== RELEASE_CHANNELS.length || names.size !== Object.keys(DATA_ROOTS).length) report("package-layout", "channels", DATA_ROOT + ":1", "a channel has a data root and no package, or a package and no release")
  const older = [...(roots.match(/ELECTRON_DATA_DIRS[^=]*= \[([^\]]*)\]/)?.[1] ?? "").matchAll(/"([^"]+)"/g)].map(found => found[1]!)
  // The replaced client keeps its data in a folder with the identifier both have, so the native one stays out of every folder of that name.
  const open = Object.values(APP_IDS).filter(identifier => !older.includes(identifier))
  const shared = [...names.values()].filter(name => older.some(folder => folder.toLowerCase() === name.toLowerCase()))
  if (open.length > 0 || shared.length > 0) report("package-layout", "older client", DATA_ROOT + ":1", `the native client may use the data folder of the Electron client: ${[...open, ...shared].join(", ")}`)

  // The system finds these by their name or by the identifier, whatever the data root is. Electron calls its key `<product> Safe Storage`.
  const taken = new Set<string>([...Object.values(APP_IDS), ...[...Object.values(PRODUCT_NAMES), OLDER_DEV_NAME].map(name => `${name} Safe Storage`)])
  const sources = [...files].filter(([path]) => /^(apps|crates)\/[^/]+\/src\/(?!.*\btests\b).*\.rs$/.test(path))
  // The name stands in the call, or in a constant of that file when something else has to say it too. A file that files
  // several entries under one name is told of that name once.
  const keys = sources.flatMap(([path, text]) => [...new Set([...text.matchAll(/KeyStoreLabel::new\(\s*(?:"([^"]*)"|(\w*))/g)]
    .map(found => found[1] ?? text.match(new RegExp(`\\bconst ${found[2]}: &str = "([^"]*)"`))?.[1]))].map(service => ({ path, service })))
  if (keys.length === 0) report("package-layout", "key store", APP + ":1", "no key store entry of the native client is named")
  for (const { path, service } of keys) {
    if (service === undefined) report("package-layout", "key store", path + ":1", "the name of a key store entry cannot be read")
    else if (taken.has(service)) report("package-layout", "key store", path + ":1", `${service} is the key store entry of the Electron client`)
  }
  for (const [path, text] of sources) {
    const defaults = text.replace(/^\s*\/\/.*$/gm, "").match(/NSUserDefaults|CFPreferences\w*/)?.[0]
    if (defaults) report("package-layout", "preferences", path + ":1", `${defaults} is kept by the identifier, which the Electron client has too`)
  }

  const install = files.get(ENGINE)?.match(/fn in_runtimes[\s\S]*?\n    }\n/)?.[0] ?? ""
  for (const path of ["engine", ENGINE_FILES.node, ENGINE_FILES.entry, ENGINE_FILES.fence, dirname(ENGINE_FILES.ext), ENGINE_FILES.office]) {
    if (!install.includes(path.split("/").map(part => `.join("${part}")`).join(""))) report("package-layout", path, ENGINE + ":1", `the desktop does not look for ${path} in an installed engine`)
  }
  for (const page of [ENGINE_FILES.officePage, ENGINE_FILES.drawingDiagrams].map(file => dirname(file))) {
    if (!files.get(PRODUCTION)?.includes(`.join("engine").join("${page}")`)) report("package-layout", page, PRODUCTION + ":1", `the desktop does not look for ${page} in an installed engine`)
  }
}

function checkScripts(scripts: Map<string, string>, report: Report) {
  const uses = {
    "build-candidate.ts": ["forbiddenContents(", "missingContents(", "processorProblems(", "tellingProblems(", "checkSbom(", "releaseProblems(", "buildEngineRuntime(", `"codesign"`, "chooseBuild(", "= clientVersion()", "= versionProblems(", "...identityProblems(", "= desktopNotices()", "...noticeProblems(", "await holding(out,", "exchange(made, out)", "NATIVE_ORIGIN: originOf(", " origin: originOf("],
    "engine-runtime.ts": ["placeNode(", "askNode(", "await placeServices(", "signPrograms(", "await checkServices("],
    "engine-drive.ts": ["= runningProblems(", "= turnProblems("],
    "verify-candidate.ts": ["openCandidate(", "unpack(opened,", "...links.problems", "driveEngine(", `"--headless-smoke"`, `"--engine-smoke"`, "await checkServices(", "lsof", `"otool"`, "ownedChildrenAfterExit", "smokeProblems(", "strayEngine("],
    // What has to hold before anything of a candidate is unpacked or started.
    "detached.ts": ["releaseProblems(", "checkSbom(", "bundleDigest(", "runtimeManifest(", "refuse(manifestProblems(", "...versionProblems(", "...identityProblems(", "...noticeProblems(", "...missingContents(", "...forbiddenContents(", "...processorProblems(", "...tellingProblems("],
    "verify-t22-t25.ts": ["openCandidate(", "unpack(opened,"],
    "verify-services.ts": ["openCandidate(", "unpack(opened,", "downloadBuildAsset("],
    // The records of the permissions are of the package that was played, and checked once more against it.
    "verify-permissions.ts": ["openCandidate(", "unpack(opened,", "sourceProblems(", "= reportProblems(", "...reportProblems("],
    "verify-scenes.ts": ["openCandidate(", "unpack(opened,", "sourceProblems("],
    "verify-on-screen.ts": ["openCandidate(", "unpack(opened,", "sourceProblems("],
    "run-benchmarks.ts": ["openCandidate(", "unpack(opened,"],
    // Who is replaced and who takes the place, and what is seen before a released client is started and before it installs.
    "verify-upgrade.ts": ["unpack(opened,", "= replacementProblems(", `"a keychain is in reach"`, "untouched(when)", "flatMap(applicationsIn)", "arrived() &&", "= await offer(native, true)", "smokeProblems(", "request.targetBundleURL", "!request.launchAfterInstallation"],
  }
  for (const [name, calls] of Object.entries(uses)) {
    const text = scripts.get(name) ?? ""
    for (const call of calls) if (!text.includes(call)) report("packaging-script", name, `${SCRIPTS}/${name}:1`, `${name} no longer uses ${call}`)
  }
  for (const [name, text] of scripts) {
    // The upgrade check also unpacks a release of the older client.
    if (!["detached.ts", "verify-upgrade.ts"].includes(name) && !name.endsWith(".cases.ts") && /"ditto",\s*\["-x"/.test(text)) report("packaging-script", name, `${SCRIPTS}/${name}:1`, `${name} unpacks a candidate past the check in front of it`)
    // `candidate.ts` names what it refuses.
    const electron = name === "candidate.ts" ? undefined : text.match(/electron-builder|electron-vite|@electron\/|\bout\/(main|preload|renderer)\b|node_modules\/electron\/|process\.versions\.electron/)?.[0]
    if (electron) report("packaging-script", name, `${SCRIPTS}/${name}:1`, `${name} takes ${electron} from an Electron build`)
    // Only the coexistence run builds the older client; a candidate has no input there, whatever its comments speak of.
    const older = electron || name === "verify-coexistence.ts" ? undefined : text.replace(/^\s*(?:\/\/|\/?\*).*$/gm, "").match(/packages\/ui-mac[^"`]*/)?.[0]
    if (older) report("packaging-script", name, `${SCRIPTS}/${name}:1`, `${name} takes ${older} from the older client`)
    const makes = ["build-candidate.ts", "builds.ts", "engine-runtime.ts", "node-runtime.ts", "services.ts"].includes(name)
    const developers = !makes ? undefined : text.match(/which\("node"\)|\bvalues\.(node|version)\b|\benv\.\w*(NODE|SDK|BUILD)\w*/)?.[0]
    if (developers) report("packaging-script", name, `${SCRIPTS}/${name}:1`, `${name} takes ${developers} from whoever runs it`)
    const home = text.match(/\/Users\/(?!<)[a-z][\w.-]*\//)?.[0]
    if (home) report("packaging-script", name, `${SCRIPTS}/${name}:1`, `${name} names a developer's folder, ${home}`)
  }
}

/** Checks the release documents of the candidate the evidence speaks of. */
function checkRelease(files: Map<string, string>, inputs: G10Inputs, report: Report): ReleaseManifestV1 | undefined {
  const at = (file: string) => `${inputs.folder}/${SAMPLES}/${file}`
  const sample = (file: string) => inputs.evidence.get(`${SAMPLES}/${file}`)
  const [bytes, signature, trustBytes, runtimeBytes] = [sample(MANIFEST_FILE), sample(`${MANIFEST_FILE}.sig`)?.toString("utf8"), sample(TRUST_FILE), sample(RUNTIME_MANIFEST)]
  if (!bytes || !signature || !trustBytes || !runtimeBytes) return void report("release", "samples", at(MANIFEST_FILE), "the manifest, its signature, its trust or the runtime manifest is missing")
  const trust = JSON.parse(trustBytes.toString("utf8"))
  const now = new Date(Math.max(Date.now(), Date.parse(trust.publishedAt)))
  const verify = (content: Buffer, by: unknown) => verifyReleaseManifestBytes(content, signature, by, now)
  const checked = verify(bytes, trust)
  if (!checked.ok) return void report("release", "signature", at(MANIFEST_FILE), `the manifest does not verify: ${checked.error}`)
  const { manifest } = checked
  if (verify(Buffer.concat([bytes, Buffer.from("\n")]), trust).ok) report("release", "exact bytes", at(MANIFEST_FILE), "other bytes than the signed ones are accepted")
  const revoked = { ...trust, keys: trust.keys.map((key: object) => ({ ...key, status: "revoked" })) }
  if (verify(bytes, revoked).ok) report("release", "revoked key", at(TRUST_FILE), "a manifest is accepted under a revoked key")
  const withdrawn = { ...trust, revokedManifests: [{ sha256: sha256(bytes), reason: "withdrawn", revokedAt: trust.publishedAt }] }
  if (verify(bytes, withdrawn).ok) report("release", "revoked manifest", at(TRUST_FILE), "a withdrawn manifest is accepted")
  if (verify(bytes, inputs.publishedTrust).ok) report("release", "published trust", at(TRUST_FILE), "a candidate is signed with the published key")

  for (const feed of manifest.updater.feeds) {
    const text = sample(feed.filename)
    if (!text || sha256(text) !== feed.sha256) report("release", feed.filename, at(feed.filename), "the feed is not the one the manifest names")
    else for (const problem of feedBridgeProblems({ feed: text.toString("utf8"), platform: feed.filename.endsWith("-mac.yml") ? "darwin" : "win32", artifacts: manifest.artifacts, installed: readUpgrade(inputs)?.released?.version })) report("release", feed.filename, at(feed.filename), problem)
  }
  if (manifest.updater.feeds.length === 0) report("release", "feed", at(MANIFEST_FILE), "the release has no feed")

  const runtime = JSON.parse(runtimeBytes.toString("utf8")) as RuntimeManifest
  const cargoLock = candidateLock(files, inputs, runtime, report)
  if (cargoLock === undefined) return manifest
  const input = { name: BILL_NAME, version: manifest.version, channel: manifest.channel, timestamp: manifest.publishedAt, cargoLock, runtime }
  const bill = buildSbom(input)
  if (bill !== buildSbom({ ...input, runtime: { ...runtime, files: runtime.files.toReversed() } })) report("sbom", "determinism", SCRIPTS + "/sbom.ts:1", "the bill depends on the order of its inputs")
  for (const problem of checkSbom(bill, input)) report("sbom", "content", SCRIPTS + "/sbom.ts:1", problem)
  const listed = runtime.files.flatMap(file => ("link" in file ? [] : [file.sha256]))
  if (checkSbom(bill.replace(listed[0]!, "0".repeat(64)), input).length === 0) report("sbom", "digest", SCRIPTS + "/sbom.ts:1", "a bill with another digest is accepted")
  if (manifest.sbom.filename !== SBOM_FILE || manifest.sbom.format !== "CycloneDX-1.6") report("sbom", "format", at(MANIFEST_FILE), "the manifest names no CycloneDX 1.6 bill")
  if (sha256(bill) !== manifest.sbom.sha256) report("sbom", "candidate", at(MANIFEST_FILE), "the bill the signed manifest names is not the one the inputs of the candidate give")
  return manifest
}

/** Checks what became of a released client that updated itself to the candidate. That it was this very package is T24's to say. */
function checkUpgrade(inputs: G10Inputs, manifest: ReleaseManifestV1, report: Report) {
  const say = (subject: string, message: string) => report("upgrade", subject, `${inputs.folder}/${UPGRADE_FILE}`, message)
  const seen = readUpgrade(inputs)
  if (!seen) return say("record", "nobody says what becomes of a released client")
  const { released, native, update, data } = seen
  const own = APP_IDS[manifest.channel]
  if (native?.bundleId !== own || !String(released?.requirement).includes(`identifier "${own}"`)) say("identity", `the released client takes an update for ${released?.requirement}, and this one is ${native?.bundleId}`)
  if (!released?.version || update?.offered !== manifest.version || update.startableApplications !== 1) say("exchange", `${released?.version} was offered ${update?.offered}, and ${update?.startableApplications} applications can be started after it`)
  if (!(data?.files > 0) || data.changed !== 0) say("data", `${data?.changed} of ${data?.files} files of the released client changed`)
}
const readUpgrade = (inputs: G10Inputs) => JSON.parse(inputs.evidence.get(UPGRADE_FILE)?.toString("utf8") ?? "null")

/**
 * The lock file the candidate was built from. The dependencies go on after a candidate, and then it is the copy kept with the
 * evidence, or without one the file of the commit the evidence names, which no clone has once that commit was squashed. Without the
 * very file the signed bill cannot be checked, which is a violation and no reason to skip it.
 */
function candidateLock(files: Map<string, string>, inputs: G10Inputs, runtime: RuntimeManifest, report: Report) {
  const { release, candidate } = readEvidence(inputs)?.platforms?.["macOS-arm64"] ?? {}
  const [digest, commit] = [release?.cargoLockSha256, release?.candidateBuildCommit]
  const refuse = (message: string) => void report("sbom", "Cargo.lock", `${inputs.folder}/${EVIDENCE_FILE}`, message)
  if (!/^[0-9a-f]{64}$/.test(digest ?? "") || !/^[0-9a-f]{40}$/.test(commit ?? "")) return refuse(`names no Cargo.lock by its digest and commit: ${digest} at ${commit}`)
  if (commit !== candidate?.sourceCommit || commit !== runtime.sourceCommit) return refuse(`the lock file is of ${commit}, the candidate of ${candidate?.sourceCommit} and its engine of ${runtime.sourceCommit}`)
  const here = files.get("Cargo.lock") ?? ""
  const lock = sha256(here) === digest ? here : (inputs.evidence.get(`${SAMPLES}/Cargo.lock`)?.toString("utf8") ?? inputs.cargoLockAt(commit))
  if (lock === undefined) return refuse(`Cargo.lock went on, ${SAMPLES}/Cargo.lock is missing and ${commit} is not in this repository: restore the copy, or verify a new candidate`)
  if (sha256(lock) !== digest) return refuse(`the Cargo.lock kept of ${commit} is not the file with the digest ${digest}`)
  return lock
}

function readEvidence(inputs: G10Inputs): any {
  try {
    return JSON.parse(inputs.evidence.get(EVIDENCE_FILE)?.toString("utf8") ?? "null")
  } catch {
    return null
  }
}

function checkPlatforms(files: Map<string, string>, inputs: G10Inputs, manifest: ReleaseManifestV1 | undefined, report: Report) {
  const location = `${inputs.folder}/${EVIDENCE_FILE}`
  const evidence = readEvidence(inputs)
  const said = Object.keys(evidence?.platforms ?? {})
  const bytes = inputs.evidence.get(`${SAMPLES}/${MANIFEST_FILE}`)
  const say = (subject: string, message: string) => report("platform-evidence", subject, location, `${subject} ${message}`)
  if (evidence?.schemaVersion !== 1) say("evidence", "is missing or of an unknown version")
  for (const name of said) if (!(name in PLATFORMS)) say(name, "is no platform of this gate")
  for (const [name, host] of Object.entries(PLATFORMS)) {
    const facts = evidence?.platforms?.[name]
    if (!STATUSES.includes(facts?.status)) {
      say(name, `has the status ${facts?.status}`)
      continue
    }
    const { status, execution } = facts
    // Whoever ran something also says what became of it, whatever the status is.
    for (const [part, seen] of Object.entries({ all: execution, ...execution }) as [string, any][]) {
      if (part !== "all" && !["headless", "engine", "session"].includes(part)) continue
      if (seen && seen.ownedChildrenAfterExit !== 0) say(name, `left ${seen.ownedChildrenAfterExit} processes behind (${part})`)
      if (seen && part !== "all" && (seen.developerFiles !== 0 || seen.electronFiles !== 0)) say(name, `opened files of a developer or of Electron (${part})`)
    }
    if (execution && (facts.host?.platform !== host.platform || facts.host?.arch !== host.arch)) say(name, `was run on ${facts.host?.platform} ${facts.host?.arch}, which is another platform`)
    if (status.startsWith("verified-")) {
      const { headless, engine, session, dataRoot, olderClient } = execution ?? {}
      const seen = {
        "a host of its own": facts.host?.platform === host.platform && facts.host?.arch === host.arch,
        "a headless start": headless?.exit === 0 && headless.starts > 1 && /^headless-smoke /.test(headless.said ?? ""),
        "the packaged engine": engine?.exit === 0 && /^\d+\.\d+\.\d+/.test(engine.version ?? "") && String(engine.entry).endsWith(ENGINE_FILES.entry),
        "a session turn": session?.exit === 0 && session.handshake?.withoutPassword === 401 && session.handshake?.withPassword === 200 && !!session.turn?.reply && session.turn?.modelRequests?.length === 1,
        "a clean data root": Object.values(DATA_ROOTS).includes(dataRoot?.name) && dataRoot.filesOutside === 0,
        "an untouched older client": olderClient?.filesChanged === 0 && olderClient.ledgerIntegrity === "ok" && olderClient.ledgerWritesMeanwhile > 0,
        "no process left": execution?.ownedChildrenAfterExit === 0,
        "a committed source": /^[0-9a-f]{40}$/.test(facts.candidate?.sourceCommit ?? "") && facts.candidate?.modified?.length === 0,
      }
      for (const [fact, holds] of Object.entries(seen)) if (!holds) say(name, `is called ${status} without ${fact}`)
    }
    // Artifacts, not words: what was built, released and run is of this platform, and the signed manifest says so too. The
    // documents beside the evidence are those of the macOS candidate, so that one has to be there.
    const { release, candidate } = facts
    if (name === "macOS-arm64" || candidate || release || execution || status.startsWith("verified-")) {
      const programs: string[] = [...(execution?.headless?.programs ?? []), ...(execution?.engine?.programs ?? [])]
      const misplaced = [String(execution?.engine?.entry), ...programs].find(path => !host.place.test(path)) ?? programs.find(path => !host.program.test(path))
      if (candidate?.platform !== name) say(name, `speaks of a candidate for ${candidate?.platform}`)
      if (programs.length === 0 || misplaced) say(name, `ran ${misplaced ?? "no program"}`)
      if (!manifest || !bytes || !release) say(name, "names no release that verifies")
      else {
        const artifacts: { filename: string; size: number; sha256: string }[] = Array.isArray(release.artifacts) ? release.artifacts : []
        const signedFor = (file: (typeof artifacts)[number]) => host.artifact.test(file.filename) && manifest.artifacts.some(known =>
          known.filename === file.filename && known.platform === host.platform && known.arch === host.arch && known.size === file.size && known.sha256 === file.sha256)
        const others = artifacts.filter(file => !signedFor(file)).map(file => file.filename)
        if (artifacts.length === 0 || others.length > 0) say(name, `names ${others.join(", ") || "no artifact"}, and the signed manifest has none such for ${host.platform} ${host.arch}`)
        if (!artifacts.some(file => file.filename === execution?.installedFrom)) say(name, `was run from ${execution?.installedFrom}, which is no artifact of the release`)
        const same = release.manifestSha256 === sha256(bytes) && release.sbomSha256 === manifest.sbom.sha256 && candidate?.version === manifest.version && candidate?.channel === manifest.channel
        if (!same) say(name, "speaks of another release than the documents beside it")
        if (release.acceptedByTestTrust !== true || release.acceptedByPublishedTrust !== false) say(name, "does not say whose trust accepts its release")
      }
    }
    const signed = name === "macOS-arm64" ? facts.signing?.developerId === true && facts.signing?.notarized === true : facts.signing?.authenticode === "Valid"
    if (status === "verified-installed-candidate" && (!signed || !facts.execution?.installed)) say(name, "is called installed without a publisher's signature and an installation")
    const open: string[] = Array.isArray(facts.unverified) ? facts.unverified : []
    if (!signed && !open.some(gap => host.signature.test(gap))) say(name, "does not say that nobody signed for it")
    if (!status.startsWith("verified-") && !(open.some(gap => /build|binary/i.test(gap)) && open.some(gap => /device|execution/i.test(gap)))) say(name, "does not say that nothing was built and run on it")
    for (const { claim, file, test } of facts.contracts ?? []) {
      if (!new RegExp(`#\\[test\\]\\s*(?:#\\[[^\\]]*\\]\\s*)*fn ${test}\\(`).test(files.get(file) ?? "")) say(name, `rests "${claim}" on ${file}::${test}, which is no test`)
    }
    if (status === "contracts-verified" && !facts.contracts?.length) say(name, "names no test of its contracts")
  }
  return Object.fromEntries(Object.keys(PLATFORMS).map(name => [name, String(evidence?.platforms?.[name]?.status)]))
}

function checkBenchmarks(text: string | undefined, report: Report) {
  const say = (message: string) => report("benchmarks", "T25", G10_BENCHMARKS, message)
  if (text === undefined) return say("there is no report")
  let measured: any
  try {
    measured = JSON.parse(text)
  } catch {
    return say("the report is no JSON")
  }
  const { platform, sourceCommit, modified } = measured?.candidate ?? {}
  if (!(platform in PLATFORMS) || !/^[0-9a-f]{40}$/.test(sourceCommit ?? "") || !Array.isArray(modified) || modified.length > 0) say(`it was measured on ${sourceCommit} for ${platform}, which is no committed candidate`)
  for (const problem of reportProblems(measured ?? {})) say(problem)
}

/** Throws with every violation listed; returns what was checked otherwise. */
export function checkG10(files: Map<string, string>, inputs: G10Inputs = readG10Inputs(resolve(import.meta.dirname, "../.."))) {
  const { violations, tests, platforms } = collectG10Violations(files, inputs)
  assert(violations.length === 0, `G10 ${violations.length} candidate violation(s):\n` + violations.map(item => "  " + item.message).join("\n"))
  return { proofs: PROOFS.length, tests, refused: REFUSED.length, platforms }
}
