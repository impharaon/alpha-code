#!/usr/bin/env bun
// Lets a copy of the released Electron client update itself to the native client, and says what became of both (T23, AC-02, AC-16):
//
//   bun scripts/native-package/verify-upgrade.ts --released <codepuppy-mac-arm64.zip> [--bundle "<…/Code Puppy.app>"] [--evidence <file>]
//
// `--released` is the archive of a published release and `--bundle` a candidate. Without a candidate the program of this tree takes
// its place in an application that has no engine, and the result says so.
//
// Everything runs in one throwaway folder with a home of its own. The copy keeps the released Electron, its Squirrel and its
// `electron-updater`, and reads a feed on this machine through the same provider and settings as the released client. What differs:
// - Both applications get one identifier of this run and none of the links. macOS finds the job that installs, the preferences and the
//   links by them, and under the real ones that would be the client of whoever runs this. Their real identity is compared before.
// - Both are signed by nobody, with the requirement a Developer ID signature carries cut down to the identifier. No key is used.
// - A script stands in for the client's own code, whose check of the release manifest takes only the published key. That check is in
//   `packages/ui-mac/src/main/updater-wiring.cases.ts`.
// - The copy installs as it quits, and the native client is started by this script. The client asks to be started again, which macOS
//   does in the home of whoever is logged in.
//
// The data of the released client is read file by file before the first update, and is the same after every step: after an update that is
// refused, one that ends before the applications are exchanged, the exchange itself, each start of the native client and a second update.
//
// macOS lets nobody in a sandbox hand it the job that installs. So the copy goes the whole way twice: first where the kernel ends it as
// soon as it asks for a keychain or for a file of whoever runs this, and lets it reach no server, up to that job. Only then it goes
// once more without.
import { execFileSync, spawn } from "node:child_process"
import { createHash } from "node:crypto"
import { chmodSync, existsSync, mkdirSync, openSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { basename, dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import { homeVariables } from "../test-isolation/home"
import { archiveApplication, assembleApplication, buildDesktop, cargoTarget, clientVersion } from "./build-candidate"
import { filesBelow } from "./bundle-files"
import { APP_IDS, DATA_ROOTS, RUNTIME_MANIFEST, appBundle, engineDirectory, executable, identityProblems, releaseFile, type Channel } from "./candidate"
import { subjectOf } from "./benchmarks"
import { smokeProblems } from "./builds"
import { detachedFolder, developerFolders, madeFrom, openCandidate, unpack } from "./detached"
import { repository } from "./engine-runtime"
import { artifact, feedBridgeProblems, feedName, updaterFeed } from "./release"
import { DEFAULT_RELEASE_REPO } from "./release-manifest"

/** The identifier both applications have in a run. */
const TEST_ID = "com.tide.codepuppy.upgrade-check"
/** The job that Squirrel has macOS run to exchange the applications. */
const INSTALLER = `${TEST_ID}.ShipIt`
/** The client that is replaced, and the native one that takes its place, are the ones the user has. */
const RELEASED: Channel = "prod"
const HARNESS = "codepuppy-upgrade-check"

const run = (command: string, args: string[], cwd = "/") => execFileSync(command, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 })
const ask = (command: string, args: string[], env?: Record<string, string>) => {
  const { exitCode, signalCode, stdout, stderr } = Bun.spawnSync([command, ...args], { cwd: "/", ...(env ? { env } : {}) })
  return { exitCode, signal: signalCode, text: `${stdout}${stderr}`.trim() }
}
function hold(holds: unknown, problem: string): asserts holds {
  if (!holds) throw new Error(problem)
}
async function until<T>(what: string, seconds: number, ready: () => T | undefined | false): Promise<T> {
  for (const end = performance.now() + seconds * 1000; performance.now() < end; await Bun.sleep(100)) {
    const found = ready()
    if (found) return found
  }
  throw new Error(`${what} did not happen within ${seconds} seconds`)
}
const plistOf = (bundle: string) => run("plutil", ["-convert", "xml1", "-o", "-", join(bundle, "Contents/Info.plist")])
const versionOf = (bundle: string, plist = "Contents/Info.plist", key = "CFBundleShortVersionString") => run("plutil", ["-extract", key, "raw", "-o", "-", join(bundle, plist)]).trim()
/** Each file below `folder` by its digest. */
export const digests = (folder: string) => Object.fromEntries(filesBelow(folder).map((file) => [file.path, createHash("sha256").update(file.bytes).digest("hex")]))
/** The files that are not the same in `now` as in `before`: another content, gone or new. */
export const changed = (before: Record<string, string>, now: Record<string, string>) =>
  [...new Set([...Object.keys(before), ...Object.keys(now)])].filter((path) => before[path] !== now[path]).sort()

/** Every application below `folder` that can be started, by its path. What an application has inside is a part of it. */
export function applicationsIn(folder: string): string[] {
  if (folder.endsWith(".app")) {
    const programs = join(folder, "Contents/MacOS")
    return existsSync(join(folder, "Contents/Info.plist")) && existsSync(programs) && readdirSync(programs).length > 0 ? [folder] : []
  }
  return readdirSync(folder, { withFileTypes: true }).filter((entry) => entry.isDirectory()).flatMap((entry) => applicationsIn(join(folder, entry.name))).sort()
}

/** An application as it was made: where it lies, and what its `Info.plist` reads. */
interface Made {
  path: string
  plist: string
}
/**
 * Why `native`, a package of `channel`, does not take the place of the `released` client. Both are looked at before they get the
 * identity of the run, which is the same for any two: the applications of two channels have one name, and that says nothing.
 */
export const replacementProblems = (channel: Channel, native: Made, released: Made) => [
  ...(channel === RELEASED ? [] : [`a package of the channel ${channel} is offered to a client of the channel ${RELEASED}`]),
  ...identityProblems(RELEASED, released.path, released.plist).map((problem) => `the released client: ${problem}`),
  ...identityProblems(RELEASED, native.path, native.plist).map((problem) => `the native client: ${problem}`),
]

/** Gives `bundle` the identity of a run. Whatever the system starts of it lives in `home`, though nothing here has it do so. */
function disguise(bundle: string, home: string) {
  const plist = join(bundle, "Contents/Info.plist")
  const set = (key: string, type: string, value: string) => run("plutil", ["-replace", key, type, value, plist])
  set("CFBundleIdentifier", "-string", TEST_ID)
  set("LSUIElement", "-bool", "YES")
  set("LSEnvironment", "-json", JSON.stringify(homeVariables(home)))
  run("plutil", ["-remove", "CFBundleURLTypes", plist])
}
const sign = (bundle: string, identifier = TEST_ID) => {
  run("codesign", ["--force", "--sign", "-", "--identifier", identifier, "--requirements", `=designated => identifier "${identifier}"`, bundle])
  run("codesign", ["--verify", "--deep", "--strict", bundle])
}

/** Switches fuses of the Electron in `bundle` off, by their place in its fuse wire. */
function blowFuses(bundle: string, fuses: readonly number[]) {
  const file = join(bundle, "Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework")
  const [bytes, sentinel] = [readFileSync(file), Buffer.from("dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX")]
  const wire = bytes.indexOf(sentinel) + sentinel.length
  hold(wire > sentinel.length && bytes.indexOf(sentinel, wire) < 0 && bytes[wire] === 1, "the released Electron has another fuse wire")
  for (const fuse of fuses) {
    const at = wire + 2 + fuse
    hold("01".includes(String.fromCharCode(bytes[at]!)), `the released Electron has no fuse ${fuse}`)
    bytes[at] = "0".charCodeAt(0)
  }
  writeFileSync(file, bytes)
}
/** They keep a key in the keychain for cookies, and keep a script like the one below out. */
const [COOKIE_ENCRYPTION, ASAR_INTEGRITY, ONLY_ASAR] = [1, 4, 5]

/** Runs in the released Electron: what `packages/ui-mac/src/main/updater.ts` does with its updater, without a window. */
const harness = (input: { data: string; session: string; log: string; go: string; feed: object }) => `
const { app, autoUpdater: squirrel } = require("electron")
const { appendFileSync, existsSync } = require("node:fs")
const { join } = require("node:path")
const input = ${JSON.stringify(input)}
const say = (entry) => appendFileSync(input.log, JSON.stringify(entry) + "\\n")
const told = (level) => (...words) => say({ level, text: words.map(String).join(" ").slice(0, 2000) })
app.setActivationPolicy("prohibited")
app.setPath("userData", input.data)
// What Chromium keeps for itself lies elsewhere, so that every file of the data folder is one of the client.
app.setPath("sessionData", input.session)
const { autoUpdater } = require(join(process.resourcesPath, "released.asar/node_modules/electron-updater"))
autoUpdater.logger = { info: told("info"), warn: told("warn"), error: told("error"), debug: told("debug") }
autoUpdater.channel = "latest"
autoUpdater.allowPrerelease = false
autoUpdater.allowDowngrade = false
autoUpdater.autoDownload = false
// The client leaves this off and asks to be started again instead.
autoUpdater.autoInstallOnAppQuit = true
app.whenReady().then(async () => {
  say({ updater: require(join(process.resourcesPath, "released.asar/node_modules/electron-updater/package.json")).version, version: app.getVersion(), home: app.getPath("home"), pid: process.pid })
  const ready = new Promise((resolve, reject) => { squirrel.once("update-downloaded", resolve); squirrel.once("error", reject) })
  ready.catch(() => {})
  autoUpdater.setFeedURL(input.feed)
  const found = await autoUpdater.checkForUpdates()
  say({ offered: found.updateInfo.version, available: found.isUpdateAvailable })
  await autoUpdater.downloadUpdate()
  await ready
  say({ ready: true })
  while (!existsSync(input.go)) await new Promise((resolve) => setTimeout(resolve, 100))
  app.quit()
}).catch((error) => { say({ refused: String(error && error.message || error) }); app.exit(3) })
`

/** Answers as the release page of the repository does, with one release. */
function releasePage(folder: string, version: string) {
  const [asked, page] = [[] as string[], `/${DEFAULT_RELEASE_REPO}/releases`]
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request) {
      const { pathname } = new URL(request.url)
      asked.push(pathname)
      if (pathname === `${page}.atom`)
        return new Response(`<?xml version="1.0" encoding="UTF-8"?><feed xmlns="http://www.w3.org/2005/Atom"><entry><title>v${version}</title><link rel="alternate" type="text/html" href="https://github.com${page}/tag/v${version}"/><content type="html">-</content></entry></feed>`)
      if (pathname.endsWith(`/repos${page}/latest`) || pathname === `${page}/latest`) return Response.json({ tag_name: `v${version}` })
      const file = join(folder, basename(pathname))
      return pathname === `${page}/download/v${version}/${basename(pathname)}` && existsSync(file) ? new Response(Bun.file(file)) : new Response("", { status: 404 })
    },
  })
  return { asked, server, feed: { provider: "github", owner: DEFAULT_RELEASE_REPO.split("/")[0], repo: DEFAULT_RELEASE_REPO.split("/")[1], host: `127.0.0.1:${server.port}`, protocol: "http" } }
}

/** What macOS kept of a run in the home and the temporary folder of whoever is logged in, by the identifier of the run. */
const traces = () => {
  const library = ["Preferences", "Caches", "HTTPStorages", "WebKit", "Saved Application State", "Application Support"].map((name) => join(homedir(), "Library", name))
  return [...library, realpathSync(tmpdir())].filter(existsSync).flatMap((folder) => readdirSync(folder).filter((entry) => entry.startsWith(TEST_ID)).map((entry) => join(folder, entry)))
}
/** The preferences macOS keeps for the identifier, which the older and the native client have in common. */
const preferences = () => {
  const { exitCode, text } = ask("defaults", ["export", TEST_ID, "-"])
  return exitCode === 0 ? [...text.matchAll(/^\t<key>([^<]*)<\/key>$/gm)].map((found) => found[1]!) : []
}
const installerRuns = () => /"PID" = \d+/.test(ask("launchctl", ["list", INSTALLER]).text)

/** Where macOS looks up which application answers to an identifier. */
const LSREGISTER = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"

function removeTraces(folder: string) {
  ask("launchctl", ["remove", INSTALLER])
  // Every application that ran is known to macOS by its place, and its helpers still have the identifier of the released ones.
  const known = ask(LSREGISTER, ["-dump"]).text.matchAll(/^path:\s+(.*?)(?: \(0x[0-9a-f]+\))?$/gm)
  for (const [, path] of known) if (path!.startsWith(`${folder}/`)) ask(LSREGISTER, ["-u", path!])
  for (const domain of [TEST_ID, INSTALLER]) ask("defaults", ["delete", domain])
  for (const path of traces()) rmSync(path, { recursive: true, force: true })
}

async function main() {
  const { values } = parseArgs({ options: { released: { type: "string" }, bundle: { type: "string" }, evidence: { type: "string" } } })
  if (process.platform !== "darwin" || process.arch !== "arm64") throw new Error("a macOS arm64 client is updated on one")
  if (!values.released) throw new Error("--released names the archive of a released client")
  hold(traces().length === 0 && ask("launchctl", ["list", INSTALLER]).exitCode !== 0, "another run of this check goes on, or one left something behind")

  const folder = detachedFolder("native-upgrade")
  const at = (...names: string[]) => {
    mkdirSync(join(folder, ...names), { recursive: true })
    return join(folder, ...names)
  }
  const [home, temporary, page] = [at("home"), at("tmp"), at("release")]
  const olderData = at("home/Library/Application Support", APP_IDS[RELEASED])
  const environment = { ...homeVariables(home), PATH: "/usr/bin:/bin:/usr/sbin:/sbin", TMPDIR: temporary, USER: "upgrade", LOGNAME: "upgrade", LANG: "zh_CN.UTF-8" }
  // The kernel ends whoever asks for a keychain or for what belongs to whoever runs this. It only refuses servers: Chromium opens a
  // socket to a public address to learn whether there is IPv6, and sends nothing. The one file let through says how that user's text
  // is encoded: Squirrel unpacks with a tool of macOS that it tells of no home, and every such tool reads it.
  const ends = "(with send-signal SIGKILL)"
  const sealOf = (closed: readonly string[]) => `(version 1)(allow default)(deny file-read-data file-write* ${closed.map((path) => `(subpath ${JSON.stringify(path)})`).join("")} ${ends})(allow file-read-data (literal ${JSON.stringify(join(homedir(), ".CFUserTextEncoding"))}))`
    + `(deny mach-lookup (global-name "com.apple.SecurityServer") (global-name "com.apple.securityd.xpc") (global-name "com.apple.secd") ${ends})`
    + `(deny network-outbound (remote ip "*:*"))(allow network-outbound (remote ip "localhost:*"))`
  const theirs = [...developerFolders(), "/Applications/Code Puppy.app"]
  const seal = sealOf(theirs)
  const sealed = (command: string, args: string[], within = seal) => ask("/usr/bin/sandbox-exec", ["-p", within, command, ...args], environment)
  const children: number[] = []
  let serving: ReturnType<typeof releasePage> | undefined

  try {
    // Before anything is started: nothing in here reaches a keychain, the files of whoever runs this or a server.
    hold(sealed("/usr/bin/security", ["find-generic-password", "-s", TEST_ID]).signal === "SIGKILL", "a keychain is in reach")
    hold(sealed("/bin/cat", [join(repository, "package.json")]).signal === "SIGKILL", "the files of whoever runs this are in reach")
    hold(sealed("/usr/bin/curl", ["-sS", "--max-time", "5", "http://192.0.2.1/"]).exitCode === 7, "the network is in reach")
    hold(sealed("/usr/bin/true", []).exitCode === 0, "nothing runs in the seal")

    const installed = join(at("Applications"), appBundle(RELEASED))
    run("ditto", ["-x", "-k", resolve(values.released), dirname(installed)])
    run("codesign", ["--verify", "--deep", "--strict", installed])
    const electron = versionOf(installed, "Contents/Frameworks/Electron Framework.framework/Versions/A/Resources/Info.plist", "CFBundleVersion")
    const released = { version: versionOf(installed), electron, requirement: ask("codesign", ["-d", "-r-", installed]).text.match(/designated => (.*)/)?.[1] ?? "" }
    hold(released.requirement.includes(`identifier "${APP_IDS[RELEASED]}"`), `the released client asks its update for ${released.requirement}`)

    // The native client, as a candidate holds it or as this tree makes it.
    const native = join(at("native"), appBundle(RELEASED))
    let channel = RELEASED
    let holds = "the application of the candidate"
    let candidate: object | undefined
    if (values.bundle) {
      const opened = openCandidate(values.bundle)
      channel = opened.candidate.channel
      candidate = subjectOf(opened.candidate, opened.runtime, madeFrom(opened.candidate))
      unpack(opened, dirname(native))
    } else {
      holds = "the program of this tree, without an engine"
      assembleApplication(native, await buildDesktop(RELEASED, cargoTarget("native267", RELEASED, join(folder, "cargo"))), RELEASED, clientVersion())
    }
    const unlike = replacementProblems(channel, { path: native, plist: plistOf(native) }, { path: installed, plist: plistOf(installed) })
    hold(unlike.length === 0, unlike.join("\n"))
    const version = versionOf(native)
    disguise(native, home)
    sign(native)
    const expected = digests(native)

    // The released application with the script in front of its own code.
    disguise(installed, home)
    blowFuses(installed, [COOKIE_ENCRYPTION, ASAR_INTEGRITY, ONLY_ASAR])
    const resources = join(installed, "Contents/Resources")
    for (const part of ["app.asar", "app.asar.unpacked"]) renameSync(join(resources, part), join(resources, part.replace("app", "released")))
    const [log, go] = [join(folder, "older.log"), join(folder, "go")]
    serving = releasePage(page, version)
    mkdirSync(join(resources, "app"))
    writeFileSync(join(resources, "app/package.json"), JSON.stringify({ name: HARNESS, version: released.version, main: "main.cjs" }))
    writeFileSync(join(resources, "app/main.cjs"), harness({ data: olderData, session: at("session"), log, go, feed: serving.feed }))
    // The installer lies among the resources of its framework, where `--deep` does not look.
    run("codesign", ["--force", "--sign", "-", join(installed, "Contents/Frameworks/Squirrel.framework/Versions/A/Resources/ShipIt")])
    run("codesign", ["--force", "--deep", "--sign", "-", installed])
    sign(installed)

    const documents = {
      "default.dat": '{"settings.v3":"{\\"appearance\\":{\\"fontSize\\":22}}"}',
      "settings.json": '{"ui":{"appearance":{"fontSize":22}}}',
      "credentials/auth.json": '{"v":1,"enc":"older-client-secret"}',
      "state/automations/tasks.json": '{"older-client-task":{}}',
      "state/packages.db": "the packages of the older client",
      "opencode/opencode.db": "the conversations of the older client",
      // Its updater makes this one with its first question, and keeps it.
      ".updaterId": "8d2c1f0a-6b3e-5c47-9a51-2f7e0b9d4c13",
    }
    for (const [name, text] of Object.entries(documents)) {
      mkdirSync(dirname(join(olderData, name)), { recursive: true })
      writeFileSync(join(olderData, name), text)
    }

    /** Before anything is exchanged: from here on nothing may change in it, whoever runs and however it ends. */
    const kept = digests(olderData)
    const untouched = (when: string) => {
      const now = changed(kept, digests(olderData))
      hold(now.length === 0, `${when} the data of the released client changed: ${now.join(", ")}`)
    }

    /** Offers `application` to the installed client and returns what it said once it quit, with the installer's work done. */
    const offer = async (application: string, inSeal: boolean) => {
      for (const old of [log, go, ...readdirSync(page).map((name) => join(page, name))]) rmSync(old, { force: true })
      const zip = join(page, releaseFile("zip"))
      await archiveApplication(application, zip)
      const archive = artifact(zip, "darwin", "arm64", "updater-archive")
      const feed = updaterFeed({ version, releaseDate: "2026-12-24T00:00:00.000Z", artifacts: [archive] })
      const unfit = feedBridgeProblems({ feed, platform: "darwin", artifacts: [archive], installed: released.version })
      hold(unfit.length === 0, unfit.join("\n"))
      writeFileSync(join(page, feedName(RELEASED, "darwin")), feed)

      const output = join(folder, "older.out")
      // Its messages are wanted in one language. It makes no window, and every name but this machine leads nowhere.
      const client = [join(installed, "Contents/MacOS/Code Puppy"), "--no-sandbox", "--use-mock-keychain", "--disable-gpu", "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1", "-AppleLanguages", "(en)"]
      const [command, ...args] = inSeal ? ["/usr/bin/sandbox-exec", "-p", seal, ...client] : client
      const older = spawn(command!, args, {
        cwd: folder, env: environment, detached: true, stdio: ["ignore", openSync(output, "w"), openSync(output, "a")],
      })
      children.push(older.pid!)
      const exit = new Promise<number | string>((done) => older.once("exit", (code, signal) => done(signal ?? code ?? "")))
      let ended: number | string | undefined
      void exit.then((code) => (ended = code))
      const lines = () => (existsSync(log) ? readFileSync(log, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)) : []) as Record<string, any>[]
      await until("an answer of the released client", 240, () => lines().some((line) => line.ready || line.refused) || ended !== undefined)
      const said = lines()
      if (!said.some((line) => line.ready)) {
        await exit
        const refused = said.find((line) => line.refused)?.refused as string | undefined
        hold(refused, `the released client ended with ${ended}:\n${readFileSync(output, "utf8").slice(-2000)}\n${JSON.stringify(said.slice(-5))}`)
        return { said, refused, request: undefined }
      }
      // What Squirrel is about to do is read before it may: it exchanges the copy, and starts nothing afterwards.
      const caches = join(home, "Library/Caches", INSTALLER)
      const request = JSON.parse(readFileSync(join(caches, "ShipItState.plist"), "utf8")) as Record<string, any>
      hold(realpathSync(fileURLToPath(request.targetBundleURL)) === installed, `the installer was asked to replace ${request.targetBundleURL}`)
      hold(!request.launchAfterInstallation && request.bundleIdentifier === TEST_ID, `the installer was asked for ${JSON.stringify(request)}`)
      writeFileSync(go, "")
      hold((await exit) === 0, `the released client ended with ${ended}`)
      const installer = () => ["stdout", "stderr"].map((name) => join(caches, `ShipIt_${name}.log`)).filter(existsSync).map((path) => readFileSync(path, "utf8").slice(-1500)).join("\n")
      // It is done when what was offered stands there: before it starts, and while it moves things, nothing says that it runs.
      const parts = [join("Contents/MacOS", basename(executable(application))), "Contents/Info.plist"]
      const arrived = () => parts.every((part) => existsSync(join(installed, part)) && readFileSync(join(installed, part)).equals(readFileSync(join(application, part))))
      await until("the exchange of the applications", 60, () => arrived() && !installerRuns()).catch((error: Error) => {
        throw new Error(`${error.message}:\n${installer()}`)
      })
      return { said, refused: undefined, request }
    }

    // Under an identifier of its own, as the native client had it, there is no way from the released one.
    const stranger = join(at("stranger"), basename(native))
    run("cp", ["-Rc", native, dirname(stranger)])
    run("plutil", ["-replace", "CFBundleIdentifier", "-string", `${TEST_ID}.native`, join(stranger, "Contents/Info.plist")])
    sign(stranger, `${TEST_ID}.native`)
    const before = digests(installed)
    const refusal = await offer(stranger, true)
    untouched("after a refused update")
    hold(refusal.refused?.startsWith(`Could not locate update bundle for ${TEST_ID} `), `a client with another identifier was not refused for it: ${refusal.refused}`)
    // The rehearsal: everything the copy does until macOS is asked to exchange the applications.
    const rehearsal = await offer(native, true)
    hold(/CFErrorDomainLaunchd/.test(rehearsal.refused ?? ""), `the released client did not come to the installer: ${rehearsal.refused}`)
    hold(Bun.deepEquals(digests(installed), before), "a refused update changed the installed application")
    untouched("after an update that did not come to its end")

    /** For the second time. The copy stays out of the way of the installer. */
    const again = join(at("again"), basename(installed))
    run("cp", ["-Rc", installed, dirname(again)])
    /** What this script made and laid aside. Any other application is one that somebody could start. */
    const aside = [native, stranger, again]
    const replace = async (when: string) => {
      const taken = await offer(native, false)
      hold(!taken.refused, `the native client was refused: ${taken.refused}`)
      hold(Bun.deepEquals(digests(installed), expected), "the place of the released client holds something else than the native one")
      run("codesign", ["--verify", "--deep", "--strict", installed])
      const startable = [folder, ...traces().filter((path) => statSync(path).isDirectory())].flatMap(applicationsIn).filter((path) => !aside.includes(path))
      hold(startable.length === 1 && startable[0] === installed, `${when} these can be started: ${startable.join(", ")}`)
      untouched(when)
      return taken
    }
    const taken = await replace("after the update")

    const nativeData = join(home, "Library/Application Support", DATA_ROOTS[channel])
    hold(!existsSync(nativeData), "the native client ran before it was started")
    // Here the data of the released client is closed too, and the kernel ends whoever looks into it.
    const withoutOlder = sealOf([...theirs, olderData])
    hold(sealed("/bin/cat", [join(olderData, "settings.json")], withoutOlder).signal === "SIGKILL", "the data of the released client is in reach")
    const preferred = preferences()
    const starts = [1, 2].map(() => sealed(executable(installed), ["--headless-smoke"], withoutOlder))
    for (const { exitCode, text } of starts) hold(exitCode === 0 && text.includes(`version=${version}`), `the native client ended with ${exitCode}: ${text}`)
    untouched("after two starts of the native client")
    // The engine puts its programs into a sandbox of its own, which cannot be made inside of another. So the same data is closed by its
    // folder instead: nobody gets in while the engine runs, and an engine that needs something of it does not get ready.
    chmodSync(olderData, 0)
    const closed = ask("/bin/ls", [olderData]).exitCode !== 0 && ask("/bin/cat", [join(olderData, "settings.json")]).exitCode !== 0
    const engine = values.bundle ? ask(executable(installed), ["--engine-smoke"], environment) : undefined
    chmodSync(olderData, 0o755)
    hold(closed, "the data of the released client is in reach of the engine")
    const runtime = JSON.parse(values.bundle ? readFileSync(join(engineDirectory(installed), RUNTIME_MANIFEST), "utf8") : "null")
    const wrong = engine ? smokeProblems(runtime, engineDirectory(installed), engine.text) : []
    hold(!engine || (engine.exitCode === 0 && wrong.length === 0), `the engine of the native client ended with ${engine?.exitCode}: ${wrong.join("; ")}`)
    // Without an engine nothing is written yet.
    hold(existsSync(nativeData) ? (statSync(nativeData).mode & 0o777) === 0o700 : !engine, "the native client made no data root that is its own")
    untouched("after the engine of the native client")
    hold(Bun.deepEquals(preferences(), preferred), "the native client wrote preferences under the identifier")

    // Whoever goes back to the released client gets the native one again, and finds what it wrote.
    const written = existsSync(nativeData) ? digests(nativeData) : {}
    rmSync(installed, { recursive: true })
    run("cp", ["-Rc", again, dirname(installed)])
    await replace("after the second update")
    const lost = changed(written, existsSync(nativeData) ? digests(nativeData) : {})
    hold(lost.length === 0, `the second update changed the data of the native client: ${lost.join(", ")}`)
    const third = sealed(executable(installed), ["--headless-smoke"], withoutOlder)
    hold(third.exitCode === 0 && third.text === starts[0]!.text, `after the second update the native client ended with ${third.exitCode}: ${third.text}`)
    untouched("after a start that followed the second update")
    const roots = readdirSync(dirname(olderData)).sort()
    hold(roots.every((name) => name === APP_IDS[RELEASED] || name === DATA_ROOTS[channel]), `the home has the data of ${roots.join(", ")}`)

    const first = taken.said.find((line) => line.updater)!
    const report = {
      schemaVersion: 1,
      candidate,
      released: { ...released, electronUpdater: first.updater, archiveSha256: createHash("sha256").update(readFileSync(values.released)).digest("hex") },
      native: { version, channel, holds, bundleId: APP_IDS[channel], program: basename(executable(installed)) },
      underTest: { bundleId: TEST_ID, signature: "ad hoc", requirement: `identifier "${TEST_ID}"` },
      anotherIdentifier: { refused: refusal.refused, installedUnchanged: true },
      rehearsal: { reached: rehearsal.refused, askedForAKeychainOrAFile: false },
      update: {
        requests: [...new Set(serving.asked)],
        offered: taken.said.find((line) => line.offered)!.offered,
        samePath: basename(installed),
        filesNow: Object.keys(expected).length,
        installerStartsClient: taken.request!.launchAfterInstallation ?? false,
        startableApplications: 1,
        times: 2,
      },
      start: { said: starts[0]!.text, again: starts[1]!.text === starts[0]!.text, engine: engine?.text },
      data: {
        released: APP_IDS[RELEASED], files: Object.keys(kept).length, changed: 0,
        comparedAfter: ["a refused update", "an update that did not come to its end", "each of two updates", "each start of the native client"],
        closedToNative: { window: "the kernel ends whoever reads it", engine: engine ? "its folder is closed" : "there is no engine" },
        native: DATA_ROOTS[channel], home: roots,
      },
      preferences: { writtenByReleased: preferred, addedByNative: [] },
      tracesRemoved: traces().map((path) => path.replace(homedir(), "~").replace(realpathSync(tmpdir()), "$TMPDIR")),
    }
    console.log(JSON.stringify(report, null, 2))
    if (values.evidence) writeFileSync(resolve(values.evidence), `${JSON.stringify(report, null, 2)}\n`)
  } finally {
    // The installer waits for the client to end, so it goes first: what stopped this run may be what it was asked to do.
    ask("launchctl", ["remove", INSTALLER])
    for (const pid of children) {
      try {
        process.kill(-pid, "SIGKILL")
      } catch {
        // It ended by itself.
      }
    }
    serving?.server.stop(true)
    removeTraces(folder)
    rmSync(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) await main()
