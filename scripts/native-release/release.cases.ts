// The steps of a release over a small package. `codesign`, Apple, the disk images and GitHub are played here: a signature is a mark at the
// end of the file it is made in, a ticket is a file, an image is an archive, and a clock that is only moved by waiting. Everything else
// is what a release does. `scripts/native-architecture/gates.test.ts` runs it.
import { afterAll, expect, test } from "bun:test"
import { generateKeyPairSync } from "node:crypto"
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { basename, dirname, join } from "node:path"
import { infoPlist } from "../native-package/build-candidate"
import { bundleFiles } from "../native-package/bundle-files"
import { ENGINE_FILES, RUNTIME_MANIFEST, SBOM_FILE, SERVICE_PROGRAMS, TICKET_FILE, WATCHER_MODULE, appBundle, bundleDigest, engineDirectory, executable, releaseFile } from "../native-package/candidate"
import { repository } from "../native-package/engine-runtime"
import { exchange } from "../native-package/place"
import { TRUST_FILE, releaseProblems, testTrust } from "../native-package/release"
import { APPLE_TEAM_ID, DEFAULT_RELEASE_REPO, sha256Hex } from "../native-package/release-manifest"
import { SENT_AT_MOST, notarize, type Submission } from "./notarize"
import { SOURCES } from "./offered"
import { pack } from "./pack"
import { publish as publishBeside } from "./publish"
import { sign } from "./sign"
import { AD_HOC, TOOLS, digestOf, type ReleaseRecord, type Said, type Tools } from "./steps"
import { verify as verifyBeside } from "./verify"

const onMac = test.if(process.platform === "darwin")
/** Most of them make several packages. It is the limit of the gate, for whoever plays them without it. */
const LIMIT = 120_000
const folder = realpathSync(mkdtempSync(join(tmpdir(), "native-release-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))
let made = 0
/** A new empty folder. */
const fresh = (name: string) => {
  const path = join(folder, `${name}-${made++}`)
  mkdirSync(path)
  return path
}

const [IDENTITY, NAME, VERSION] = [`Developer ID Application: A Company (${APPLE_TEAM_ID})`, appBundle("prod"), "0.4.0"]
const COMMIT = TOOLS.run("git", "-C", repository, "rev-parse", "HEAD").out.trim()
/** Another commit, which holds the same (`git` in `world`). */
const FORMER = "0123456789".repeat(4)
const MARK = "\n#signed "
const OK: Said = { exitCode: 0, out: "", err: "" }
const refusal = (err: string): Said => ({ exitCode: 1, out: "", err })

/** What a signature says. */
interface Mark {
  identifier: string
  team: string
  flags: string[]
  entitlements: string
  timestamp: boolean
  seal: string
}

/** A file and what is signed of it: of an application every other file too, but for the ticket that is put on later. */
function signedPart(path: string) {
  const file = path.endsWith(".app") ? executable(path) : path
  const text = readFileSync(file, "latin1")
  const at = text.lastIndexOf(MARK)
  const body = at < 0 ? text : text.slice(0, at)
  const around = path === file ? [] : bundleFiles(path).filter((entry) => join(path, entry.path) !== file && entry.path !== TICKET_FILE)
  return { file, body, seal: sha256Hex(body + bundleDigest(around)), mark: at < 0 ? undefined : (JSON.parse(Buffer.from(text.slice(at + MARK.length), "base64").toString("utf8")) as Mark) }
}

/** How this world differs from one in which all goes well. */
interface Differs {
  /** Changes what is signed. */
  mark?: ((name: string, mark: Mark) => Partial<Mark>) | undefined
  /** What Apple says of the submission `id` when it is asked for the `time`-th time. */
  apple?: (id: string, time: number) => Said | string
  /** Changes what somebody finds in an opened image. */
  opened?: (folder: string) => void
  /** A release that is there already, and the files in it. */
  there?: { isDraft: boolean; holds?: string[] }
  /** Changes what is read back. */
  back?: (name: string, bytes: Buffer) => Buffer
  /** Happens right before a program is asked, and may keep it from answering. */
  before?: ((command: string, args: string[]) => Said | undefined) | undefined
}

/** The programs a release asks, and what they were asked. */
function world(differs: Differs = {}) {
  const asked: string[][] = []
  const said: string[] = []
  const times = new Map<string, number>()
  const tickets = new Set<string>()
  let clock = Date.parse("2026-12-30T12:00:00Z")
  let release: { isDraft: boolean; commit: string; files: Map<string, Buffer> } | undefined = differs.there && { isDraft: differs.there.isDraft, commit: COMMIT, files: new Map((differs.there.holds ?? []).map((name) => [name, Buffer.from(name)])) }

  function signing(path: string, identity: string, flags: string[], entitlements: string, timestamp: boolean, identifier: string) {
    const { file, body, seal } = signedPart(path)
    const mark: Mark = { identifier, team: identity === AD_HOC ? "not set" : APPLE_TEAM_ID, flags: identity === AD_HOC ? ["adhoc", ...flags] : flags, entitlements, timestamp, seal }
    const kept = Buffer.from(JSON.stringify({ ...mark, ...differs.mark?.(basename(path), mark) })).toString("base64")
    writeFileSync(file, `${body}${MARK}${kept}`, "latin1")
  }
  function codesign(args: string[]): Said {
    const path = args.at(-1) ?? ""
    const after = (option: string) => (args.includes(option) ? args[args.indexOf(option) + 1]! : "")
    if (path.endsWith(".dmg")) return OK
    if (args.includes("--sign")) {
      const entitlements = after("--entitlements")
      signing(path, after("--sign"), after("--options").split(","), entitlements && readFileSync(entitlements, "utf8"), args.includes("--timestamp"), after("--identifier") || basename(path))
      return OK
    }
    const { mark, seal } = signedPart(path)
    if (!mark) return refusal(`${path}: code object is not signed at all`)
    if (args.includes("--verify")) return mark.seal === seal ? OK : refusal(`${path}: a sealed resource is missing or invalid`)
    const who = mark.team === "not set" ? "Signature=adhoc" : `Authority=${IDENTITY}\n${mark.timestamp ? "Timestamp" : "Signed Time"}=30 Dec 2026 at 12:00:00`
    return { exitCode: 0, out: args.includes("--entitlements") ? mark.entitlements : "", err: `Identifier=${mark.identifier}\nCodeDirectory v=20500 size=1 flags=0x10000(${mark.flags.join(",")}) hashes=1+1 location=embedded\n${who}\nTeamIdentifier=${mark.team}\n` }
  }
  const hasTicket = (path: string) => (path.endsWith(".app") ? existsSync(join(path, TICKET_FILE)) : tickets.has(sha256Hex(readFileSync(path))))
  function xcrun([tool, what, ...rest]: string[]): Said {
    if (tool === "stapler" && what === "validate") return hasTicket(rest[0]!) ? OK : refusal("does not have a ticket stapled to it")
    if (tool === "stapler") {
      if (rest[0]!.endsWith(".app")) writeFileSync(join(rest[0]!, TICKET_FILE), "a ticket")
      else tickets.add(sha256Hex(readFileSync(rest[0]!)))
      return OK
    }
    if (what === "submit") return { ...OK, out: JSON.stringify({ id: `submission-${asked.filter((one) => one[1] === "notarytool" && one[2] === "submit").length}` }) }
    if (what === "log") return { ...OK, out: "The signature does not include a secure timestamp." }
    const time = (times.get(rest[0]!) ?? 0) + 1
    times.set(rest[0]!, time)
    const answer = differs.apple?.(rest[0]!, time) ?? "Accepted"
    return typeof answer === "string" ? { ...OK, out: JSON.stringify({ id: rest[0], status: answer }) } : answer
  }
  function hdiutil([what, ...args]: string[]): Said {
    const after = (option: string) => args[args.indexOf(option) + 1]!
    if (what === "create") return TOOLS.run("ditto", "-c", "-k", "--sequesterRsrc", after("-srcfolder"), args.at(-1)!)
    if (what === "attach") {
      const opened = TOOLS.run("ditto", "-x", "-k", args.at(-1)!, after("-mountpoint"))
      differs.opened?.(after("-mountpoint"))
      return opened
    }
    for (const entry of readdirSync(args.at(-1)!)) rmSync(join(args.at(-1)!, entry), { recursive: true, force: true })
    return OK
  }
  function gh([, what, , ...rest]: string[]): Said {
    const target = rest[rest.indexOf("--target") + 1]!
    if (what === "create") release = { isDraft: rest.includes("--draft"), commit: target, files: new Map() }
    if (!release) return refusal("release not found")
    if (what === "edit") release.commit = target
    if (what === "delete") release = undefined
    if (!release) return OK
    // What it was made with, whatever is put into it later.
    if (what === "view") return { ...OK, out: JSON.stringify({ isDraft: release.isDraft, targetCommitish: release.commit }) }
    if (what === "upload") for (const path of rest.slice(0, rest.indexOf("--repo"))) release.files.set(basename(path), readFileSync(path))
    if (what === "download") for (const [name, bytes] of release.files) writeFileSync(join(rest.at(-1)!, name), differs.back?.(name, bytes) ?? bytes)
    return OK
  }
  const git = (args: string[]) => TOOLS.run("git", ...args.map((arg) => arg.replace(FORMER, COMMIT)))
  const spctl = (args: string[]): Said => (hasTicket(args.at(-1)!) ? { ...OK, err: `${args.at(-1)}: accepted\nsource=Notarized Developer ID` } : refusal(`${args.at(-1)}: rejected`))

  const played: Record<string, (args: string[]) => Said> = { codesign, xcrun, hdiutil, gh, git, spctl }
  const tools: Tools = {
    run(command, ...args) {
      asked.push([command, ...args])
      return differs.before?.(command, args) ?? played[command]?.(args) ?? TOOLS.run(command, ...args)
    },
    now: () => clock,
    sleep: async (milliseconds) => void (clock += milliseconds),
    say: (line) => said.push(line),
  }
  return { tools, said, of: (command: string) => asked.filter(([name]) => name === command).map(([, ...args]) => args), hours: () => (clock - Date.parse("2026-12-30T12:00:00Z")) / 3_600_000 }
}
type World = ReturnType<typeof world>

const PROGRAMS = [ENGINE_FILES.node, ENGINE_FILES.fence, ENGINE_FILES.packages, WATCHER_MODULE, ...Object.values(SERVICE_PROGRAMS)]
/** A built candidate: what a step reads of one, and no more. */
function built(entry = "the entry", { commit = COMMIT, origin = "release" } = {}) {
  const candidate = fresh("candidate")
  const app = join(candidate, NAME)
  const put = (path: string, content: string | Buffer) => {
    mkdirSync(dirname(join(app, path)), { recursive: true })
    writeFileSync(join(app, path), content)
  }
  const inEngine = (file: string) => join(engineDirectory(""), file)
  // The first words of a program for Apple silicon (`mach-o/loader.h`).
  const program = (name: string) => Buffer.concat([Buffer.from("cffaedfe0c000001", "hex"), Buffer.from(name)])
  put("Contents/Info.plist", infoPlist("prod", VERSION))
  put(`Contents/MacOS/${basename(NAME, ".app")}`, program("the desktop"))
  for (const file of PROGRAMS) put(inEngine(file), program(file))
  put(inEngine(ENGINE_FILES.entry), entry)
  put(inEngine("connector-launchers/runtime.json"), JSON.stringify({ files: { "uv/uv": "of the built one" } }))
  put(inEngine("video-mcp/runtime.json"), JSON.stringify({ files: { "helpers/vision": "of the built one" } }))
  for (const file of ["server.js", "speech-worker.js"]) put(inEngine(`video-mcp/${file}`), file)
  put(inEngine(ENGINE_FILES.office), JSON.stringify({ formats: { video: {}, "codepuppy-computer-use": { codeSha256: {} } } }))
  const repaired = [{ path: WATCHER_MODULE, from: "@parcel/watcher@2.5.1", patch: "a patch", sha256: "of the built one" }]
  const facts = { version: VERSION, buildId: "native267", sdkMode: "ts", node: "24.24.0", engine: "2.6.7", sourceCommit: commit }
  writeFileSync(join(candidate, "candidate.json"), JSON.stringify({ ...facts, platform: "macOS-arm64", channel: "prod", origin, modified: [], bundleSha256: digestOf(app) }))
  mkdirSync(join(candidate, "release"))
  writeFileSync(join(candidate, "release", releaseFile("dmg")), "the image of the built one")
  return { candidate, app, runtime: { ...facts, schemaVersion: 2, files: [], repaired } }
}
type Built = ReturnType<typeof built>

/**
 * Signs `candidate` in the folder `release`. Whether it is one is what `openCandidate` decides, which has cases of its own
 * (`detached.cases.ts`). Of that the one is played that keeps two candidates apart: the application is the one `candidate.json` beside it
 * speaks of. `opened` happens right after.
 */
const signed = ({ candidate, runtime }: Built, release: string, { tools }: World, identity = IDENTITY, noted: object = {}, opened = () => {}) =>
  sign({ candidate, release, identity }, tools, {
    open(bundle) {
      const said = JSON.parse(readFileSync(join(dirname(bundle), "candidate.json"), "utf8"))
      if (digestOf(bundle) !== said.bundleSha256) throw new Error("the bundle is not the one that was built")
      opened()
      return { candidate: { ...said, ...noted }, runtime: runtime as never, manifest: { publishedAt: "2026-12-01T09:00:00.000Z" } }
    },
    services: async () => {},
  })

const APPLE = () => ["--key", "a file"]
const nobody = () => {
  throw new Error("a key was asked for")
}
/** How the builder of the helper signs it, but for the time. */
const HELPER = ["--identifier", "app.codepuppy.package-manager", "--options", "runtime,restrict,kill"]
const privateKey = generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" }) as string
const [KEY, TRUST] = [join(folder, "key.pem"), testTrust(privateKey, "2026-01-01T00:00:00.000Z")]
writeFileSync(KEY, privateKey)
/** The source that a licence wants beside this application, and where somebody put it who fetched it. */
const SOURCE = { file: "library-1.0.tar.gz", from: "https://source.example/library-1.0.tar.gz", sha256: sha256Hex(Buffer.from("the source")) }
const sourceIn = (release: string) => join(release, "sources", SOURCE.file)
const fetchSource = (release: string, source = "the source") => {
  mkdirSync(dirname(sourceIn(release)), { recursive: true })
  writeFileSync(sourceIn(release), source)
}
const verify = (given: Parameters<typeof verifyBeside>[0], tools: Tools, trust?: Parameters<typeof verifyBeside>[2]) => verifyBeside(given, tools, trust, [SOURCE])
const publish = (given: Parameters<typeof publishBeside>[0], tools: Tools) => publishBeside(given, tools, [SOURCE])

/** Everything up to the finished files. */
async function packed(release: string, one: World, candidate = built()) {
  fetchSource(release)
  await signed(candidate, release, one)
  await notarize({ release, key: APPLE }, one.tools)
  return pack({ release, key: () => KEY }, one.tools, TRUST)
}
const recordOf = (release: string, step: string) => JSON.parse(readFileSync(join(release, `${step}.json`), "utf8")) as ReleaseRecord
const read = (app: string, file: string) => readFileSync(join(engineDirectory(app), file), "utf8")

onMac("the release steps sign a copy of the candidate from the inside out, and what names a program by its digest names the signed one", async () => {
  const [candidate, release, one] = [built(), fresh("release"), world()]
  const before = digestOf(candidate.app)
  const record = await signed(candidate, release, one)
  expect(digestOf(candidate.app)).toBe(before)
  expect(record).toMatchObject({ step: "sign", result: "done", input: before, commit: COMMIT, identity: IDENTITY, dryRun: false, version: VERSION })

  const app = join(release, "signed", NAME)
  const now = (file: string) => sha256Hex(readFileSync(join(engineDirectory(app), file)))
  const { files, repaired } = JSON.parse(read(app, RUNTIME_MANIFEST)) as { files: { path: string; sha256: string }[]; repaired: { sha256: string }[] }
  for (const file of PROGRAMS) expect(files.find(({ path }) => path === file)?.sha256, file).toBe(now(file))
  expect(repaired[0]?.sha256).toBe(now(WATCHER_MODULE))
  expect(JSON.parse(read(app, "connector-launchers/runtime.json")).files["uv/uv"]).toBe(now(SERVICE_PROGRAMS.packages))
  const { formats } = JSON.parse(read(app, ENGINE_FILES.office))
  expect(formats["codepuppy-computer-use"].codeSha256[SERVICE_PROGRAMS.computerDriver]).toBe(now(SERVICE_PROGRAMS.computerDriver))
  expect(formats.video.codeSha256[SERVICE_PROGRAMS.vision]).toBe(now(SERVICE_PROGRAMS.vision))
  expect(readFileSync(join(app, "Contents/Resources", SBOM_FILE), "utf8")).toContain(now(ENGINE_FILES.node))
  expect(JSON.parse(readFileSync(join(release, "signed/candidate.json"), "utf8"))).toMatchObject({ bundleSha256: digestOf(app), origin: "release", sourceCommit: COMMIT, manifest: { testKey: true } })

  const made = one.of("codesign").filter((args) => args.includes("--sign"))
  expect(made.at(-1)?.at(-1)?.endsWith(NAME)).toBe(true)
  expect(made.filter((args) => args.at(-1)?.endsWith(NAME))).toHaveLength(1)
  // The helper is signed as its builder signs it, by the same certificate, and Apple says when.
  expect(made.filter((args) => args.at(-1)?.endsWith(ENGINE_FILES.packages)).map((args) => args.slice(0, -1))).toEqual([["--force", "--sign", IDENTITY, "--timestamp", ...HELPER]])
  const mark = (file: string) => signedPart(join(engineDirectory(app), file)).mark
  expect(mark(ENGINE_FILES.packages)).toMatchObject({ team: APPLE_TEAM_ID, flags: ["runtime", "restrict", "kill"], entitlements: "", timestamp: true })
  expect(mark(ENGINE_FILES.node)?.entitlements).toContain("allow-jit")
  expect(mark(SERVICE_PROGRAMS.office)).toMatchObject({ flags: ["runtime"], entitlements: "", timestamp: true })
}, LIMIT)

onMac("the release steps name each program that is not signed as one of a release, and nothing follows", async () => {
  const right = `<key>com.apple.security.cs.disable-library-validation</key><true/>`
  const wrong: [name: string, change: (mark: Mark) => Partial<Mark>, reason: string][] = [
    ["rg", () => ({ flags: [] }), "ripgrep/rg: it has no hardened runtime"],
    ["uv", () => ({ team: "ABCDE12345" }), `connector-launchers/uv/uv: its team is ABCDE12345, and has to be ${APPLE_TEAM_ID}`],
    ["codepuppy-package-manager", () => ({ team: "ABCDE12345" }), `codepuppy-fence/codepuppy-package-manager: its team is ABCDE12345, and has to be ${APPLE_TEAM_ID}`],
    ["codepuppy-package-manager", () => ({ flags: ["runtime"] }), "codepuppy-fence/codepuppy-package-manager: it is not signed with restrict"],
    ["python3.11", () => ({ entitlements: right }), "office-runtime/bin/python3.11: it may com.apple.security.cs.disable-library-validation, and has to be allowed nothing"],
    ["node", () => ({ entitlements: "" }), "node/bin/node: it may nothing, and has to be allowed com.apple.security.cs.allow-jit"],
    ["vision", () => ({ timestamp: false }), "video-mcp/helpers/vision: it has no timestamp of Apple"],
    ["cua-driver", () => ({ seal: "another" }), "cua-driver/cua-driver: its signature does not hold"],
    [NAME, () => ({ flags: [] }), `${NAME}: it has no hardened runtime`],
    [NAME, () => ({ identifier: "com.example.other" }), `${NAME}: it calls itself com.example.other`],
  ]
  const candidate = built()
  for (const [name, change, reason] of wrong) {
    const [release, one] = [fresh("release"), world({ mark: (signing, mark) => (signing === name ? change(mark) : {}) })]
    await expect(signed(candidate, release, one), reason).rejects.toThrow(reason)
    expect(recordOf(release, "sign"), reason).toMatchObject({ result: "failed", output: "" })
    expect(existsSync(join(release, "signed")), reason).toBe(false)
    await expect(notarize({ release, key: nobody }, one.tools), reason).rejects.toThrow("notarize comes after sign, which failed")
  }
}, LIMIT)

onMac("the release steps sign nothing that is no candidate, and one with changes in no commit or that calls itself no release only for a dry run", async () => {
  const [candidate, release, one] = [built(), fresh("release"), world()]
  const refused = { open: () => { throw new Error("the bundle is not the one that was built") }, services: async () => {} }
  await expect(sign({ candidate: candidate.candidate, release, identity: IDENTITY }, one.tools, refused)).rejects.toThrow("the bundle is not the one that was built")
  await expect(signed(candidate, release, one, IDENTITY, { modified: ["codepuppy-desktop/Cargo.toml"] })).rejects.toThrow("changes in no commit: codepuppy-desktop/Cargo.toml")
  // The second is a candidate from before this was written down, as the one of 30 December. Its users would read 「本机构建」 all the same.
  for (const origin of ["local", undefined]) await expect(signed(candidate, release, one, IDENTITY, { origin }), origin).rejects.toThrow("CODEPUPPY_SIGN=1 bun scripts/native-package/build-candidate.ts")
  expect(readdirSync(release)).toEqual([])
  expect(one.of("codesign")).toEqual([])
  for (const noted of [{ modified: ["codepuppy-desktop/Cargo.toml"] }, { origin: "local" }, { origin: undefined }]) expect(await signed(candidate, release, one, AD_HOC, noted)).toMatchObject({ result: "done", dryRun: true })
}, LIMIT)

onMac("the release steps begin only over the very package the step before made", async () => {
  const [release, one] = [fresh("release"), world()]
  await expect(notarize({ release, key: nobody }, one.tools)).rejects.toThrow("notarize comes after sign, and")
  await expect(publish({ release, go: true }, one.tools)).rejects.toThrow("publish comes after sign, and")
  await signed(built(), release, one)
  appendFileSync(join(engineDirectory(join(release, "signed", NAME)), ENGINE_FILES.entry), "one more line")
  await expect(notarize({ release, key: nobody }, one.tools)).rejects.toThrow("a file of it changed")
  expect(one.of("xcrun").filter(([tool]) => tool === "notarytool")).toEqual([])

  // It would not be replaced either, so it is put aside.
  renameSync(join(release, "signed"), join(release, "changed"))

  // Another candidate signed in the same folder: what was notarized before is not of it. That somebody looked into the folder changes nothing.
  await signed(built(), release, one)
  writeFileSync(join(release, "signed", ".DS_Store"), "of the Finder")
  await notarize({ release, key: APPLE }, one.tools)
  await signed(built("another entry"), release, one)
  await expect(pack({ release, key: nobody }, one.tools, TRUST)).rejects.toThrow("notarize.json is of another package than")
  await notarize({ release, key: APPLE }, one.tools)
  expect(await pack({ release, key: () => KEY }, one.tools, TRUST)).toMatchObject({ result: "done" })
  appendFileSync(join(release, "packed", "latest-mac.yml"), "\n")
  await expect(verify({ release }, one.tools, TRUST)).rejects.toThrow("a file of it changed")
}, LIMIT)

onMac("the release steps refuse a candidate in the folder of the release, and a release in that of the candidate, before anything is written", async () => {
  const [candidate, release, one] = [built(), fresh("release"), world()]
  await signed(candidate, release, one)
  // What was signed is a candidate too, and is given to be signed in the same folder. Somebody left a note beside it.
  const again = { ...candidate, candidate: join(release, "signed") }
  writeFileSync(join(again.candidate, "notes.txt"), "of somebody")
  const way = join(fresh("ways"), "release")
  symlinkSync(release, way)
  const all = (folder: string) => [digestOf(folder), ...readdirSync(folder)]
  const before = [all(release), all(candidate.candidate)]
  for (const identity of [IDENTITY, AD_HOC])
    for (const [from, to] of [[again.candidate, release], [again.candidate, way], [join(way, "signed"), release], [release, release]] as const)
      await expect(signed({ ...again, candidate: from }, to, one, identity), `${from} in ${to}`).rejects.toThrow("the folder of the release, in which a step replaces what it made before. Nothing was written")
  for (const to of [join(candidate.candidate, "0.4.0"), join(candidate.app, "Contents/made/here")])
    await expect(signed(candidate, to, one), to).rejects.toThrow("which is the candidate. Nothing was written")
  expect([all(release), all(candidate.candidate)]).toEqual(before)
  // One beside the other is as good as anywhere else, also when its name begins like that of the other.
  expect(await signed(candidate, `${candidate.candidate}-release`, one)).toMatchObject({ result: "done" })
}, LIMIT)

onMac("the release steps replace only what they put there themselves: what else lies there is named and stays, and a step that failed is simply done again", async () => {
  const [release, differs, candidate] = [fresh("release"), {} as Differs, built()]
  const one = world(differs)
  const [place, elsewhere] = [join(release, "signed"), fresh("elsewhere")]
  const entry = () => read(join(place, NAME), ENGINE_FILES.entry)
  const holds = (step: string, folder: string, what: string) => `${join(release, folder)} holds what ${step} did not put there, or not as it is now: ${what}. Nothing was replaced`
  const refused = async (what: string) => {
    const before = [digestOf(release), ...readdirSync(release)]
    await expect(signed(built("another entry"), release, one), what).rejects.toThrow(holds("sign", "signed", what))
    expect([digestOf(release), ...readdirSync(release)], what).toEqual(before)
  }
  // A folder that only has the name.
  mkdirSync(place)
  writeFileSync(join(place, "notes.txt"), "of somebody")
  await expect(signed(candidate, release, one)).rejects.toThrow(holds("sign", "signed", "notes.txt"))
  expect(readdirSync(place)).toEqual(["notes.txt"])
  renameSync(place, join(elsewhere, "signed"))
  await signed(candidate, release, one)

  // What somebody puts there afterwards, wherever it is, or changes.
  for (const what of ["notes.txt", "release/log", `${NAME}/Contents/cache.pyc`]) {
    writeFileSync(join(place, what), "of somebody")
    await refused(what)
    renameSync(join(place, what), join(elsewhere, basename(what)))
  }
  symlinkSync(elsewhere, join(place, "way"))
  await expect(signed(candidate, release, one)).rejects.toThrow(holds("sign", "signed", `way: is a link, and leads to no file of the application: ${elsewhere}`))
  rmSync(join(place, "way"))
  const kept = readFileSync(join(place, "candidate.json"))
  appendFileSync(join(place, "candidate.json"), "\n")
  await refused("candidate.json")
  writeFileSync(join(place, "candidate.json"), kept)
  // Nothing of all that was a run, so what was signed is as good as before.
  await notarize({ release, key: APPLE }, one.tools)

  // A step that fails leaves what was there, and is done again without anything being put away.
  differs.mark = (name) => (name === "rg" ? { flags: [] } : {})
  await expect(signed(built("another entry"), release, one)).rejects.toThrow("it has no hardened runtime")
  expect([recordOf(release, "sign").result, entry()]).toEqual(["failed", "the entry"])
  differs.mark = undefined
  await signed(built("another entry"), release, one)
  expect([recordOf(release, "sign").result, entry()]).toEqual(["done", "another entry"])
  // So is one that was broken off after it had put its folder there, and before it had written its record.
  rmSync(join(release, "sign.json"))
  await signed(candidate, release, one)
  expect(entry()).toBe("the entry")

  // While a step is at work something may come as well. It takes its own away again then, and the former stays with what came.
  differs.before = (command) => void (command === "hdiutil" && writeFileSync(join(place, "late.txt"), "of somebody"))
  await expect(signed(built("another entry"), release, one)).rejects.toThrow(holds("sign", "signed", "late.txt"))
  expect([recordOf(release, "sign").result, recordOf(release, "sign").output, entry(), existsSync(join(place, "late.txt"))]).toEqual(["failed", "", "the entry", true])
  expect(readdirSync(release).filter((name) => /^\.(sign|candidate)-/.test(name))).toEqual([])
  differs.before = undefined
  rmSync(join(place, "late.txt"))
  await signed(candidate, release, one)

  // It is the same for every step, and for the record of each.
  await notarize({ release, key: APPLE }, one.tools)
  await pack({ release, key: () => KEY }, one.tools, TRUST)
  appendFileSync(join(release, "packed", "latest-mac.yml"), "# by hand")
  await expect(pack({ release, key: () => KEY }, one.tools, TRUST)).rejects.toThrow(holds("pack", "packed", "latest-mac.yml"))
  renameSync(join(release, "packed"), join(elsewhere, "packed"))
  await pack({ release, key: () => KEY }, one.tools, TRUST)
  writeFileSync(join(release, "verify.json"), "what I looked at")
  await expect(verify({ release }, one.tools, TRUST)).rejects.toThrow(`${join(release, "verify.json")} is no record of verify`)
  expect(readFileSync(join(release, "verify.json"), "utf8")).toBe("what I looked at")
}, LIMIT)

onMac("the release steps sign the very candidate they looked at, whatever a build puts in its place meanwhile", async () => {
  /** What becomes of the release candidate when `exchanges` puts a local build of the same commit in its place, as a build does it. */
  const meanwhile = async (when: (exchanges: () => void) => { differs?: Differs; opened?: () => void }) => {
    const [given, local, release] = [built(), built("the entry of the local build", { origin: "local" }), fresh("release")]
    const digest = digestOf(given.app)
    let isDone = false
    const { differs, opened } = when(() => {
      if (!isDone) exchange(local.candidate, given.candidate)
      isDone = true
    })
    const one = world(differs)
    const ended = await signed(given, release, one, IDENTITY, {}, opened).then(({ input }) => (input === digest ? "signed" : `signed ${input}`), (error: Error) => error.message)
    expect(read(given.app, ENGINE_FILES.entry)).toBe("the entry of the local build")
    return { ended, release, asked: one.of("codesign").length }
  }
  const taking = (part: string) => (exchanges: () => void) => ({ differs: { before: (command: string, args: string[]) => void (command === "cp" && args.some((arg) => arg.endsWith(`/${part}`)) && exchanges()) } })
  // Right after it was looked at: what is signed is the release, and all that is said of it is of that one.
  const well = await meanwhile((opened) => ({ opened }))
  expect(well.ended).toBe("signed")
  const app = join(well.release, "signed", NAME)
  expect(read(app, ENGINE_FILES.entry)).toBe("the entry")
  expect(JSON.parse(readFileSync(join(well.release, "signed/candidate.json"), "utf8"))).toMatchObject({ origin: "release", bundleSha256: digestOf(app) })
  // Before, or while it is copied: that is another candidate, or none.
  for (const [part, reason] of [["candidate.json", "the application does not call itself a release (candidate.json, origin: local)"], [NAME, "the bundle is not the one that was built"]] as const) {
    const { ended, release, asked } = await meanwhile(taking(part))
    expect(ended, part).toContain(reason)
    expect([readdirSync(release), asked], part).toEqual([[], 0])
  }
}, LIMIT)

onMac("the release steps send again what Apple drops or leaves lying, twice at most, and not what it refuses", async () => {
  const candidate = built()
  const gone = refusal("Error: Submission does not exist or does not belong to your team.")
  const said = async (apple: Differs["apple"]) => {
    const [release, one] = [fresh("release"), world({ apple })]
    await signed(candidate, release, one)
    const ended = await notarize({ release, key: APPLE }, one.tools).then(() => "done", (error: Error) => error.message)
    const sent = recordOf(release, "notarize").facts.sent as Submission[]
    return { release, one, ended, sent, statuses: sent.map((submission) => submission.status), submits: one.of("xcrun").filter(([, what]) => what === "submit").length }
  }
  // The application goes first, and then the image that holds it with its ticket.
  const well = await said(undefined)
  expect(well).toMatchObject({ ended: "done", statuses: ["Accepted", "Accepted"] })
  expect(well.sent.map((submission) => submission.file)).toEqual([`${NAME}.zip`, "codepuppy-mac-arm64.dmg"])
  // A line that was down for a moment is no answer, and nobody sends anything for it.
  expect(await said((_, time) => (time < 4 ? refusal("the network connection was lost") : "Accepted"))).toMatchObject({ ended: "done", submits: 2 })
  expect(await said((id) => (id === "submission-1" ? gone : "Accepted"))).toMatchObject({ ended: "done", statuses: ["unknown to Apple", "Accepted", "Accepted"] })
  expect(await said((id) => (id === "submission-1" ? "In Progress" : "Accepted"))).toMatchObject({ ended: "done", statuses: ["In Progress", "Accepted", "Accepted"] })

  const never = await said((id, time) => (id === "submission-2" && time > 3 ? gone : "In Progress"))
  expect(never.submits).toBe(SENT_AT_MOST)
  expect(never.statuses).toEqual(["In Progress", "unknown to Apple", "In Progress"])
  expect(never.one.hours()).toBeCloseTo(2, 0)
  expect(never.ended).toMatch(/submission-1 was In Progress after 60 minutes; submission-2 was unknown to Apple after 2 minutes; submission-3 was In Progress after 60 minutes/)
  expect(new Set(never.sent.map((submission) => submission.sha256)).size).toBe(1)
  await expect(pack({ release: never.release, key: nobody }, never.one.tools, TRUST)).rejects.toThrow("pack comes after notarize, which failed")

  const refused = await said(() => "Invalid")
  expect(refused.submits).toBe(1)
  expect(refused.ended).toContain("The signature does not include a secure timestamp.")
}, LIMIT)

onMac("the release steps go all the way in a dry run, which asks nothing of Apple, takes nobody's key and is never uploaded", async () => {
  const [release, one] = [fresh("release"), world()]
  fetchSource(release)
  await signed(built(), release, one, AD_HOC)
  await notarize({ release, key: nobody }, one.tools)
  await pack({ release, key: nobody }, one.tools)
  expect(await verify({ release }, one.tools)).toMatchObject({ result: "done", dryRun: true, identity: AD_HOC })
  await publish({ release, go: false }, one.tools)
  expect(one.said.join("\n")).toContain("missing: it is a dry run")
  await expect(publish({ release, go: true }, one.tools)).rejects.toThrow("it is a dry run")
  expect(one.of("xcrun").filter(([tool]) => tool === "notarytool")).toEqual([])
  expect(one.of("codesign").filter((args) => args.includes("--timestamp"))).toEqual([])
  expect(one.of("codesign").filter((args) => args.includes("--sign") && args.at(-1)?.endsWith(ENGINE_FILES.packages)).map((args) => args.slice(0, -1))).toEqual([["--force", "--sign", AD_HOC, ...HELPER]])
  expect(one.of("gh")).toEqual([])
}, LIMIT)

onMac("the release steps pack with a key the clients trust, and what a user takes out is the notarized application", async () => {
  const [release, one] = [fresh("release"), world()]
  fetchSource(release)
  await signed(built(), release, one)
  await notarize({ release, key: APPLE }, one.tools)
  // The published trust knows no key of this file.
  await expect(pack({ release, key: () => KEY }, one.tools)).rejects.toThrow("unknown signing key")
  await pack({ release, key: () => KEY }, one.tools, TRUST)
  // What is notarized is a candidate with its ticket, and what is published are the very files of that one.
  const [notarized, app] = [join(release, "notarized"), join(release, "notarized", NAME)]
  expect(JSON.parse(readFileSync(join(notarized, "candidate.json"), "utf8"))).toMatchObject({ bundleSha256: digestOf(app), origin: "release", sourceCommit: COMMIT, manifest: { testKey: true }, macSigning: { notarized: true, stapled: true } })
  expect(releaseProblems(join(notarized, "release"), JSON.parse(readFileSync(join(notarized, "release", TRUST_FILE), "utf8")))).toEqual([])
  const contents = (folder: string) => (["dmg", "zip"] as const).map((extension) => sha256Hex(readFileSync(join(folder, releaseFile(extension)))))
  expect(contents(join(release, "packed"))).toEqual(contents(join(notarized, "release")))
  const record = await verify({ release }, one.tools, TRUST)
  expect(record).toMatchObject({ result: "done", facts: { version: VERSION, commit: COMMIT, buildId: "native267", bundleSha256: digestOf(app) } })
  expect(record.facts.artifacts).toMatchObject([{ filename: "codepuppy-mac-arm64.dmg", signing: { teamId: APPLE_TEAM_ID, notarized: true, stapled: true } }, { filename: "codepuppy-mac-arm64.zip" }])
  await expect(verify({ release }, one.tools)).rejects.toThrow("unknown signing key")
  expect(one.of("hdiutil").filter(([what]) => what === "attach"), "an image nobody vouches for was opened").toHaveLength(1)

  const taken: [reason: string, opened: (folder: string) => void][] = [
    ["the image: it is not, file by file, the application that was notarized", (image) => appendFileSync(join(engineDirectory(join(image, NAME)), ENGINE_FILES.entry), "one more line")],
    [`the image: ${NAME}: its signature does not hold`, (image) => appendFileSync(join(engineDirectory(join(image, NAME)), ENGINE_FILES.entry), "one more line")],
    [`${NAME}: it carries no ticket`, (image) => rmSync(join(image, NAME, TICKET_FILE))],
    [`the image holds Applications, ${NAME}, More.app, and has to hold Applications, ${NAME}`, (image) => mkdirSync(join(image, "More.app"))],
    ["the image: it was built from another commit", (image) => {
      const file = join(engineDirectory(join(image, NAME)), RUNTIME_MANIFEST)
      writeFileSync(file, readFileSync(file, "utf8").replace(`"sourceCommit": "${COMMIT}"`, `"sourceCommit": "another commit"`))
    }],
  ]
  for (const [reason, opened] of taken) {
    const [other, two] = [fresh("release"), world({ opened })]
    await packed(other, two)
    await expect(verify({ release: other }, two.tools, TRUST), reason).rejects.toThrow(reason)
    await expect(publish({ release: other, go: true }, two.tools), reason).rejects.toThrow("publish comes after verify, which failed")
  }
}, LIMIT)

onMac("the release steps upload nothing without the word, and with it fill a draft, read it back and leave it a draft", async () => {
  const uploaded = async (differs: Differs, go = true) => {
    const [release, one] = [fresh("release"), world(differs)]
    await packed(release, one)
    await verify({ release }, one.tools, TRUST)
    const ended = await publish({ release, go }, one.tools).then(() => "done", (error: Error) => error.message)
    return { release, one, ended, asked: one.of("gh").map(([, what]) => what) }
  }
  const silent = await uploaded({}, false)
  expect(silent).toMatchObject({ ended: "done", asked: [] })
  expect(silent.one.said).toContain(`v0.4.0 of ${DEFAULT_RELEASE_REPO}, a draft, from ${COMMIT}, signed by ${IDENTITY}:`)
  expect(silent.one.said.join("\n")).toMatch(/codepuppy-mac-arm64\.zip {2}\d+ bytes {2}sha256 [0-9a-f]{64}/)
  expect(silent.one.said.at(-1)).toContain("nothing was uploaded")
  expect(silent.one.said.join("\n")).not.toContain("missing")
  expect(existsSync(join(silent.release, "publish.json"))).toBe(false)

  const well = await uploaded({})
  expect(well).toMatchObject({ ended: "done", asked: ["view", "create", "upload", "download", "view"] })
  expect(recordOf(well.release, "publish")).toMatchObject({ result: "done", facts: { isDraft: true, tag: "v0.4.0" } })
  expect(well.one.said.at(-2)).toContain(`gh release edit v0.4.0 --repo ${DEFAULT_RELEASE_REPO} --draft=false --latest`)
  // An upload that was broken off is taken up again.
  expect(await uploaded({ there: { isDraft: true } })).toMatchObject({ ended: "done", asked: ["view", "upload", "download", "view"] })
  const left = await uploaded({ there: { isDraft: true, holds: ["codepuppy-mac-x64.zip"] } })
  expect(left.ended).toContain("the draft holds codepuppy-mac-x64.zip, which is no file of this release")
  const seen = await uploaded({ there: { isDraft: false } })
  expect(seen.asked).toEqual(["view"])
  expect(seen.ended).toContain("v0.4.0 is public already")
  const spoiled = await uploaded({ back: (name, bytes) => (name.endsWith(".zip") ? bytes.subarray(1) : bytes) })
  expect(spoiled.ended).toContain("codepuppy-mac-arm64.zip came back as")
  expect(recordOf(spoiled.release, "publish").result).toBe("failed")
  for (const { one } of [silent, well, left, seen, spoiled]) expect(one.of("gh").flat().filter((word) => /draft=|--latest|edit/.test(word))).toEqual([])
}, LIMIT)

onMac("the release steps offer nothing before the source lies there that a licence wants beside the application: they say how it is fetched, and upload it with the rest", async () => {
  const [release, one] = [fresh("release"), world()]
  await packed(release, one)
  const said = (step: Promise<unknown>) => step.then(() => "done", (error: Error) => error.message)
  const fetches = `curl -fL --create-dirs -o "${sourceIn(release)}" ${SOURCE.from}`
  rmSync(dirname(sourceIn(release)), { recursive: true })
  const missing = await said(verify({ release }, one.tools, TRUST))
  expect(missing).toContain(`${SOURCE.file}, the source that a licence wants beside the application, is not at ${sourceIn(release)}`)
  expect(missing).toContain(fetches)
  fetchSource(release, "the source of another version")
  const other = await said(verify({ release }, one.tools, TRUST))
  expect(other).toContain(`is ${sha256Hex(readFileSync(sourceIn(release)))} in ${sourceIn(release)}, and has to be ${SOURCE.sha256}`)
  expect(other).toContain(fetches)

  // It was there when it was looked at, and is gone when it is to be uploaded.
  fetchSource(release)
  await verify({ release }, one.tools, TRUST)
  rmSync(sourceIn(release))
  await publish({ release, go: false }, one.tools)
  expect(one.said.join("\n")).toContain(`missing: ${SOURCE.file}`)
  expect(one.said.join("\n")).toContain(fetches)
  expect(await said(publish({ release, go: true }, one.tools))).toContain(fetches)
  expect(one.of("gh")).toEqual([])
  fetchSource(release)
  const record = await publish({ release, go: true }, one.tools)
  expect(record).toMatchObject({ result: "done", facts: { found: { [SOURCE.file]: SOURCE.sha256 } } })

  // A real release wants those the notice speaks of.
  expect(SOURCES.map(({ file }) => file)).toEqual(["libiconv-1.18.tar.gz", "lxml-6.1.3.tar.gz", "libgit2-sys-0.18.7+1.9.6.crate", "fff-0.10.5.tar.gz"])
  await expect(verifyBeside({ release }, one.tools, TRUST)).rejects.toThrow("libiconv-1.18.tar.gz, the source that a licence wants beside the application, is not at")
}, LIMIT)

onMac("the release steps put nothing into a draft of another commit: they say which one it is of and how it is removed, and remove nothing", async () => {
  const differs: Differs = {}
  const one = world(differs)
  const checked = async (commit: string) => {
    const release = fresh("release")
    await packed(release, one, built(`of ${commit}`, { commit }))
    await verify({ release }, one.tools, TRUST)
    return release
  }
  const [former, now] = [await checked(FORMER), await checked(COMMIT)]
  // The upload is broken off once the draft is there. Then the same version is built from another commit, and uploaded.
  differs.before = (command, args) => (command === "gh" && args[1] === "upload" ? refusal("the connection was lost") : undefined)
  await expect(publish({ release: former, go: true }, one.tools)).rejects.toThrow("the connection was lost")
  differs.before = undefined
  const asked = one.of("gh").length
  const said = await publish({ release: now, go: true }, one.tools).then(() => "done", (error: Error) => error.message)
  expect(said).toContain(`there is a draft v0.4.0 already, of ${FORMER}, and this package is of ${COMMIT}. Nothing was uploaded`)
  const removes = `gh release delete v0.4.0 --repo ${DEFAULT_RELEASE_REPO}`
  expect(said.split("\n").at(-1)?.trim()).toBe(removes)
  expect(one.of("gh").slice(asked).map(([, what]) => what)).toEqual(["view"])
  expect(recordOf(now, "publish")).toMatchObject({ result: "failed" })

  // It is there as it was, for the package it is of. Once somebody removed it, the other one is uploaded.
  expect(await publish({ release: former, go: true }, one.tools)).toMatchObject({ result: "done", facts: { targetCommitish: FORMER } })
  const [command, ...args] = removes.split(" ") as [string, ...string[]]
  one.tools.run(command, ...args)
  expect(await publish({ release: now, go: true }, one.tools)).toMatchObject({ result: "done", facts: { targetCommitish: COMMIT } })
  // A draft that is led to another commit while it is filled is not of this package either.
  differs.before = (name, given) => void (name === "gh" && given[1] === "download" && one.tools.run("gh", "release", "edit", "v0.4.0", "--target", FORMER))
  await expect(publish({ release: now, go: true }, one.tools)).rejects.toThrow(`v0.4.0 is of ${FORMER}, and the package of ${COMMIT}`)
}, LIMIT)
