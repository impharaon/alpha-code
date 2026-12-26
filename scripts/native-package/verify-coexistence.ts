#!/usr/bin/env bun
// Runs the real Electron client of this repository and the real native desktop at the same time in one throwaway home, and says what
// each of them did (AC-16, AC-21, U-15; ADR-053#roots, ADR-059#runtime):
//
//   bun scripts/native-package/verify-coexistence.ts
//
// The older client is `packages/ui-mac` as its own package builds and declares it, on the Electron it depends on. A script loaded in
// front of it keeps every window, dialog, notification and link of it off the screen and every connection of it on this machine and
// away from the owner's Docker, and then uses it through the interface its pages use: it saves settings and
// its page's values (`default.dat`), commits to `packages.db` and has a scheduled task that falls due meanwhile.
// The native desktop is the compiled program for its first start, its engine and its restart. In between, the same library works
// inside the test program of `tests/integration/candidate_packaging_and_backup.rs`, because the program itself saves nothing without
// a window. It is ended in the middle of that work, and the older client has to go on.
//
// The two directions are not held alike. The kernel ends a native program that reads or writes the older client's data, or the
// keychains and the application data of whoever runs this. Nothing stops the older client from going to the native data, nor the
// native engine start, which has a sandbox of its own and cannot be put into another: those are looked at. `lsof` lists their open
// files and connections every so often, so a short access can be missed; what the older client writes is found by its marks in the
// native files, and after the native programs ended by a digest of every byte of their data root. What holds is written to EVIDENCE.
import { Database } from "bun:sqlite"
import { execFileSync, spawn } from "node:child_process"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, openSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { homedir } from "node:os"
import { dirname, join } from "node:path"
import { receiptOf } from "../native-architecture/records"
import { homeVariables } from "../test-isolation/home"
import { filesBelow } from "./bundle-files"
import { APP_IDS, DATA_ROOTS, DESKTOP_CRATE, appBundle, engineDirectory, executable } from "./candidate"
import { detachedFolder, developerFolders, machineFacts, place } from "./detached"
import { buildEngineRuntime, repository } from "./engine-runtime"
import { expect, problems, watch } from "./verify-candidate"

const EVIDENCE = join(repository, receiptOf("t09-evidence.json"))
const NATIVE_TEST = "candidate_packaging_and_backup"
const NATIVE_CASE = "an_older_client_and_the_native_desktop_share_no_state_and_run_each_task_once"
const TRACE = "T09-TRACE "
/** Marks the home of a run. The test program works in no home without it, so never in that of whoever runs this. */
const SANDBOX_MARK = ".codepuppy-coexistence-sandbox"
/** The Electron copy of a run has an identity of its own: macOS keeps preferences by it, whatever the home is. */
const COPY_ID = "com.tide.codepuppy.coexistence-check"
const OLDER_ID = APP_IDS.dev
/** What each client leaves in its data and the other must not have: the names it saves, its prompt, its account and its store. */
const OLDER_MARK = "electron-side-"
const OLDER_PROMPT = "旧端的晨报"
const NATIVE_MARKS = ["acme:native-", "acct_native", "写一份晨报"]
const uiMac = join(repository, "packages/ui-mac")

const run = (command: string, args: string[], cwd = "/") => execFileSync(command, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 })
const sha256 = (bytes: string | Buffer) => createHash("sha256").update(bytes).digest("hex")
const alive = (pid: number) => {
  try {
    return process.kill(pid, 0)
  } catch {
    return false
  }
}

async function until<T>(what: string, seconds: number, ready: () => T | undefined | false): Promise<T> {
  for (const end = performance.now() + seconds * 1000; performance.now() < end; await Bun.sleep(50)) {
    const found = ready()
    if (found) return found
  }
  throw new Error(`${what} did not happen within ${seconds} seconds`)
}

/** What the older client said of each change it made through its own interface. */
interface OlderChange {
  change: number
  fontSize: number
  denied: string
  saved: boolean
  committed: boolean
  visibleWindows: number
  tasks: { id: string; prompt: string; runs: { runId?: string; status: string }[] }[]
}

/**
 * Loaded by Electron before the client's own entry. It shows nothing of the client, and once the client's page is there it goes on
 * making changes through `window.api` until `stop` exists. Once `due` exists it has a task that is due in a few seconds. Everything
 * it sees goes to `log`, a line each.
 */
const hiddenClient = (input: { folder: string; log: string; due: string; stop: string; project: string; prompt: string; mark: string }) => `
const { app, BrowserWindow, Notification, dialog, shell } = require("electron")
const { appendFileSync, existsSync } = require("node:fs")
const { Socket } = require("node:net")
const input = ${JSON.stringify(input)}
const say = (entry) => appendFileSync(input.log, JSON.stringify(entry) + "\\n")
const keepBack = (target, names, answer) => names.forEach((name) => { target[name] = function (...asked) { say({ keptBack: name, asked: name.startsWith("show") && target === dialog ? asked.filter((one) => typeof one === "string") : [] }); return answer } })
app.setActivationPolicy("prohibited")
keepBack(BrowserWindow.prototype, ["show", "showInactive", "focus", "restore", "maximize", "moveTop", "setFullScreen"])
keepBack(app, ["focus", "show", "setAsDefaultProtocolClient", "setLoginItemSettings"])
keepBack(Notification.prototype, ["show"])
keepBack(dialog, ["showErrorBox"])
keepBack(dialog, ["showMessageBoxSync"], 0)
keepBack(dialog, ["showMessageBox", "showOpenDialog", "showSaveDialog"], Promise.resolve({ response: 0, canceled: true, filePaths: [] }))
keepBack(shell, ["openExternal", "openPath"], Promise.resolve(""))

// At its start the client removes the containers of clients that are gone, which would be the owner's, and it asks its services. Its
// engine and its connectors only get out through this process.
const connect = Socket.prototype.connect
Socket.prototype.connect = function (...asked) {
  const [first, second] = asked
  const to = Array.isArray(first) ? first[0] : first && typeof first === "object" ? first : isNaN(first) ? { path: first } : { port: first, host: typeof second === "string" ? second : undefined }
  const near = to.path ? to.path.replace(/^\\/private/, "").startsWith(input.folder.replace(/^\\/private/, "") + "/") : ["localhost", "127.0.0.1", "::1"].includes(to.host || "localhost")
  if (near) return connect.apply(this, asked)
  say({ refused: to.path ?? to.host + ":" + to.port })
  process.nextTick(() => this.destroy(Object.assign(new Error("refused by the coexistence check"), { code: "ECONNREFUSED" })))
  return this
}

async function makeChange(change, input, schedule) {
  const { settings, storeSet, ext, automations } = window.api
  if (schedule) {
    const at = new Date(Date.now() + 3_000).toISOString()
    const task = { id: "brief", name: "brief", nlText: input.prompt, prompt: input.prompt, schedule: { kind: "once", at }, target: { projectDir: input.project },
      execution: "local", budget: { maxDurationMin: 1 }, overlapPolicy: "skip", catchUpPolicy: "skip", notify: { system: false }, enabled: true, createdAt: new Date().toISOString() }
    const saved = await automations.save(task)
    if (!saved.ok) throw new Error("the task is not saved: " + JSON.stringify(saved))
  }
  const fontSize = 30 + (change % 4)
  const current = await settings.read()
  const saved = await settings.write({ value: { ...current.value, appearance: { ...current.value.appearance, fontSize } }, expectedRevision: current.revision })
  const { gov } = await ext.builtinRead()
  const denied = input.mark + change
  await storeSet("default.dat", "coexistence-check", denied)
  const applied = await ext.builtinApply({ ...gov, skills: { ...gov.skills, deny: [denied] } }, [], false)
  const { tasks } = await automations.list()
  return { change, fontSize, denied, saved: saved.ok && saved.changed, committed: applied.ok,
    tasks: tasks.map((task) => ({ id: task.id, prompt: task.prompt, runs: (task.history ?? []).map(({ runId, status }) => ({ runId, status })) })) }
}

app.whenReady().then(async () => {
  const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
  // A page that is loaded again never answers what was asked of it before.
  const ask = (window, code) => Promise.race([window.webContents.executeJavaScript(code), pause(10_000).then(() => { throw new Error("the page did not answer") })])
  const page = async () => {
    for (;;) {
      for (const window of BrowserWindow.getAllWindows())
        if (await ask(window, "typeof window.api?.automations?.save === 'function'").catch((error) => say({ waiting: String(error), url: window.webContents.getURL() }))) return window
      await pause(100)
    }
  }
  say({ userData: app.getPath("userData"), appData: app.getPath("appData"), home: app.getPath("home") })
  const window = await page()
  let scheduled = false
  for (let change = 1; !existsSync(input.stop); ) {
    const schedule = !scheduled && existsSync(input.due)
    try {
      const made = await ask(window, "(" + makeChange + ")(" + [change, JSON.stringify(input), schedule] + ")")
      say({ ...made, visibleWindows: BrowserWindow.getAllWindows().filter((one) => one.isVisible()).length })
      scheduled ||= schedule
      change += 1
    } catch (error) {
      say({ failed: String(error) })
    }
    await pause(100)
  }
  say({ stopped: true })
})
`

/**
 * For the development channel, whose name and data the native one of that channel lies beside. `prod` is the only environment the
 * client knows; the addresses that come with it are taken away again when it runs.
 */
const OLDER_BUILD = { channel: "dev", environment: "prod" }

/** The Electron client as its own package builds it. It is built again when `packages` changed since. */
async function olderClientBuild() {
  const declared = JSON.parse(readFileSync(join(uiMac, "package.json"), "utf8")) as { main: string; version: string }
  const entry = join(uiMac, declared.main)
  const builtFrom = () => {
    const context = join(dirname(entry), "build-context.json")
    if (!existsSync(entry) || !existsSync(context)) return
    const { channel, environment, identity } = JSON.parse(readFileSync(context, "utf8"))
    if (channel !== OLDER_BUILD.channel || environment !== OLDER_BUILD.environment) return
    const commit = JSON.parse(identity["import.meta.env.CODEPUPPY_BUILD_COMMIT"]) as string
    return Bun.spawnSync(["git", "diff", "--quiet", commit, "--", "packages"], { cwd: repository }).exitCode === 0 ? commit : undefined
  }
  if (!builtFrom()) {
    const gate = Bun.which("gate") ? ["gate", "slot", "--"] : []
    for (const step of [["scripts/predev.ts"], ["scripts/launch.ts", "build"]]) {
      const build = Bun.spawn([...gate, process.execPath, ...step], { cwd: uiMac, env: { ...process.env, ALPHA_ENV: OLDER_BUILD.environment, OPENCODE_CHANNEL: OLDER_BUILD.channel }, stdout: "ignore", stderr: "inherit" })
      if ((await build.exited) !== 0) throw new Error(`${step.join(" ")} did not build the older client`)
    }
  }
  const sourceCommit = builtFrom()
  if (!sourceCommit) throw new Error("the build of the older client is not of these sources")
  return { version: declared.version, ...OLDER_BUILD, sourceCommit, entrySha256: sha256(readFileSync(entry)) }
}

/**
 * The built client in `packages`, as it was built and on the modules of this checkout. Outside of a package the client looks for its
 * resources two folders above the file `resourcesRoot()` was built into, and that file lies one folder deeper than it expects
 * (`packages/ui-mac/src/main/runtime-resources.ts`). The three links are what it then looks for; the checkout stays without them.
 */
function stagedClient(packages: string) {
  const [client, extension] = [join(packages, "ui-mac"), join(packages, "ext")]
  for (const folder of [client, extension]) mkdirSync(folder, { recursive: true })
  for (const name of ["package.json", "out", "resources", "native"]) run("/bin/cp", ["-c", "-R", join(uiMac, name), client])
  for (const name of ["dist", "resources", "native", "out", "dist-video", "dist-cua-mcp"]) run("/bin/cp", ["-c", "-R", join(repository, "packages/ext", name), extension])
  symlinkSync(join(uiMac, "node_modules"), join(client, "node_modules"))
  symlinkSync("../resources", join(client, "out/resources"))
  symlinkSync("../ext", join(client, "ext"))
  symlinkSync(".", join(client, "out/out"))
  return client
}

/** The compiled desktop and the test program over the same library. */
async function nativePrograms() {
  const gate = Bun.which("gate") ? ["gate", "slot", "--"] : []
  const command = ["cargo", "test", "--no-run", "--locked", "--offline", "--manifest-path", join(repository, "codepuppy-desktop/Cargo.toml"), "-p", DESKTOP_CRATE, "--test", NATIVE_TEST]
  const child = Bun.spawn([...gate, ...command, "--message-format=json"], { cwd: repository, stdout: "pipe", stderr: "ignore" })
  const [printed, code] = await Promise.all([new Response(child.stdout).text(), child.exited])
  if (code !== 0) throw new Error(`cargo did not build the desktop:\n${command.join(" ")}`)
  const built = printed.split("\n").filter((line) => line.startsWith("{")).map((line) => JSON.parse(line)).filter((made) => made.reason === "compiler-artifact" && made.executable)
  const program = (name: string) => {
    const made = built.find((one) => one.target.name === name)
    if (!made) throw new Error(`cargo built no ${name}`)
    return made.executable as string
  }
  return { desktop: program(DESKTOP_CRATE), worker: program(NATIVE_TEST) }
}

/** What of the owner's a run could touch by mistake: the state of the installed client, and new names of ours in their library. */
function ownersSide() {
  const library = join(homedir(), "Library")
  const state = join(library, "Application Support/alpha-code-state/env")
  const configs = existsSync(state) ? readdirSync(state).map((name) => join(state, name, "alpha.jsonc")).filter((file) => existsSync(file)) : []
  const names = ["", "Application Support", "Caches", "HTTPStorages", "Logs", "Preferences", "Saved Application State"].flatMap((folder) => {
    const at = join(library, folder)
    return existsSync(at) ? readdirSync(at).filter((name) => /codepuppy|code puppy|opencode|electron/i.test(name)).map((name) => join(folder, name)) : []
  })
  const text = configs.map((file) => readFileSync(file, "utf8"))
  return {
    names: names.sort(),
    installedState: { present: existsSync(dirname(state)), configs: configs.length, sha256: text.map(sha256), linesOnWorktrees: text.join("\n").split("\n").filter((line) => /worktrees|\/wt\//.test(line)).length },
  }
}

/** Who came to the front, and where the processes of `folder` were connected to outside of this machine, until it is ended. */
function lookout(folder: string) {
  const [fronts, remotes] = [new Set<number>(), new Set<string>()]
  let [samples, stopped] = [0, false]
  const looking = (async () => {
    for (; !stopped; await Bun.sleep(250)) {
      const [front, processes] = await Promise.all([Bun.$`/usr/bin/lsappinfo info -only pid $(/usr/bin/lsappinfo front)`.nothrow().quiet().text(), Bun.$`/bin/ps -axwwo pid=,command=`.quiet().text()])
      const pid = front.match(/=(\d+)/)?.[1]
      if (pid) fronts.add(Number(pid))
      const mine = processes.split("\n").filter((line) => line.includes(folder)).map((line) => Number.parseInt(line))
      if (mine.length === 0) continue
      const connections = await Bun.$`/usr/sbin/lsof -nPw -i -a -p ${mine.join(",")} -Fn`.nothrow().quiet().text()
      for (const [, remote] of connections.matchAll(/^n.*->(.*)$/gm)) if (!/^(127\.0\.0\.1|\[::1\]):/.test(remote!)) remotes.add(remote!)
      samples += 1
    }
  })()
  return {
    async end() {
      stopped = true
      await looking
      return { fronts: [...fronts], remotes: [...remotes].sort(), samples }
    },
  }
}

/** One digest of every file below `root`. */
const digestOf = (root: string) => sha256(filesBelow(root).map((file) => `${file.path}\0${sha256(file.bytes)}`).sort().join("\n"))

/** The files below `root` that hold one of `marks`. */
const holding = (root: string, marks: readonly string[]) => filesBelow(root).filter((file) => marks.some((mark) => file.bytes.includes(mark))).map((file) => file.path)

function ledgerOf<T>(root: string, query: string) {
  const ledger = new Database(join(root, "state/packages.db"))
  try {
    const { integrity_check } = ledger.query("PRAGMA integrity_check").get() as { integrity_check: string }
    return { integrity: integrity_check, rows: ledger.query(query).all() as T[] }
  } finally {
    ledger.close()
  }
}

async function main() {
  if (process.platform !== "darwin") throw new Error("this runs the macOS clients")
  const began = performance.now()
  const owners = ownersSide()
  const folder = detachedFolder("native-coexistence")
  const at = (...names: string[]) => {
    mkdirSync(join(folder, ...names), { recursive: true })
    return join(folder, ...names)
  }
  // Each client has its programs and temporary files in a folder of its own, by which its processes are told apart. The home is one.
  const [home, olderFolder, nativeFolder] = [at("home"), at("older"), at("native")]
  writeFileSync(join(home, SANDBOX_MARK), "")
  const support = at("home", "Library/Application Support")
  const nativeRoot = join(support, DATA_ROOTS.dev)
  const [log, due, stop, output] = ["changes.log", "due", "stop", "output.log"].map((name) => join(folder, name)) as [string, string, string, string]
  const copy = join(olderFolder, "Electron.app")
  const started: number[] = []
  const lines = <T,>() => (existsSync(log) ? readFileSync(log, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)) : []) as T[]
  const changes = () => lines<OlderChange>().filter((line) => line.change)

  try {
    const app = join(nativeFolder, "Applications", appBundle("dev"))
    const [olderBuild, programs] = [await olderClientBuild(), await nativePrograms()]
    // After the older client, whose build uses the same folders.
    const engine = await buildEngineRuntime({ out: engineDirectory(app), buildId: "native267", marker: "coexistence" })
    const desktop = place(programs.desktop, executable(app))
    const worker = place(programs.worker, join(nativeFolder, "runner", NATIVE_TEST))
    const built = performance.now()

    // An Electron without a place in the Dock, under a name of this run.
    const declared = realpathSync(createRequire(join(uiMac, "package.json")).resolve("electron/package.json"))
    const { version: electron } = JSON.parse(readFileSync(declared, "utf8")) as { version: string }
    run("/bin/cp", ["-c", "-R", join(dirname(declared), "dist/Electron.app"), copy])
    for (const change of [["LSUIElement", "-bool", "YES"], ["CFBundleIdentifier", "-string", COPY_ID]]) run("/usr/bin/plutil", ["-replace", ...change, join(copy, "Contents/Info.plist")])
    const client = stagedClient(join(olderFolder, "packages"))
    writeFileSync(join(olderFolder, "hidden.cjs"), hiddenClient({ folder, log, due, stop, project: at("home", "project"), prompt: OLDER_PROMPT, mark: OLDER_MARK }))

    const common = { ...homeVariables(home), PATH: "/usr/bin:/bin:/usr/sbin:/sbin", USER: "coexistence", LOGNAME: "coexistence", LANG: "zh_CN.UTF-8" }
    const nowhere = "http://127.0.0.1:1"
    const xdg = Object.fromEntries(["DATA", "CONFIG", "CACHE", "STATE"].map((name) => [`XDG_${name}_HOME`, at("older", "xdg", name.toLowerCase())]))
    const services = Object.fromEntries(["WEB", "PLATFORM", "ACCOUNT", "CLOUD", "MCP"].map((name) => [`CODEPUPPY_${name}_URL`, nowhere]))
    const olderEnvironment = { ...common, ...xdg, ...services, TMPDIR: at("older", "tmp"), SHELL: "/bin/zsh", OPENCODE_TEST_ONBOARDING: "1", HTTP_PROXY: nowhere, HTTPS_PROXY: nowhere }
    const olderFlags = ["--use-mock-keychain", "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1 , EXCLUDE localhost"]
    const olderWatch = watch(olderFolder)
    const older = spawn(join(copy, "Contents/MacOS/Electron"), [...olderFlags, "-r", join(olderFolder, "hidden.cjs"), client], { cwd: olderFolder, env: olderEnvironment, stdio: ["ignore", openSync(output, "w"), openSync(output, "a")], detached: true })
    const olderPid = older.pid!
    started.push(olderPid)
    const olderExit = new Promise<string>((resolve) => older.once("exit", (code, signal) => resolve(signal ?? String(code))))
    await until("the first changes of the older client", 30, () => {
      if (!alive(olderPid)) throw new Error("the older client ended")
      return changes().length >= 3
    })
    const [olderStart] = lines<{ userData: string; appData: string; home: string }>()
    const olderRoot = realpathSync(olderStart!.userData)
    expect(olderRoot.startsWith(`${realpathSync(olderFolder)}/`) && realpathSync(olderStart!.appData) === realpathSync(support) && realpathSync(olderStart!.home) === realpathSync(home), `the older client is not in the sandbox: ${JSON.stringify(olderStart)}`)
    // Its test mode keeps its data beside its temporary files. This is where the native desktop would look for an older client.
    symlinkSync(olderRoot, join(support, OLDER_ID))

    const seen = lookout(folder)

    const nativeWatch = watch(nativeFolder)
    const forbidden = [olderRoot, ...["Keychains", "Application Support"].map((name) => join(realpathSync(homedir()), "Library", name))]
    const trap = `(version 1)(allow default)(deny file-read-data file-write* ${forbidden.map((path) => `(subpath ${JSON.stringify(path)})`).join(" ")} (with send-signal SIGKILL))`
    const trapped = (...command: string[]) => ["/usr/bin/sandbox-exec", "-p", trap, ...command]
    const nativeEnvironment = { ...common, TMPDIR: at("native", "tmp"), CODEPUPPY_COEXISTENCE_HOME: home }
    const start = (command: string[]) => {
      const child = Bun.spawn(command, { cwd: at("native", "elsewhere"), env: nativeEnvironment, stdin: "ignore", stdout: "pipe", stderr: "pipe" })
      started.push(child.pid)
      return child
    }
    const finished = async (command: string[]) => {
      const child = start(command)
      const [out, err] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
      return { out: out.trim(), err: err.trim(), code: child.exitCode, signal: child.signalCode }
    }
    // The trap ends a program that goes there, also by the usual name of the older client's folder.
    const caught = await finished(trapped("/bin/cat", join(support, OLDER_ID, "settings.json")))
    expect(caught.signal === "SIGKILL" && caught.out === "", `the older client's data can be read: ${JSON.stringify(caught)}`)

    const headless = () => finished(trapped(desktop.path, "--headless-smoke"))
    const first = await headless()

    // Both at work at once.
    const before = changes().length
    writeFileSync(due, "")
    const working = start(trapped(worker.path, NATIVE_CASE, "--exact", "--nocapture"))
    let said = ""
    const listening = (async () => {
      const decoder = new TextDecoder()
      for await (const chunk of working.stdout) said += decoder.decode(chunk, { stream: true })
    })()
    const complaints = new Response(working.stderr).text()
    const nativeChanges = () => said.split("\n").filter((line) => line.includes(TRACE) && line.endsWith("}")).map((line) => JSON.parse(line.slice(line.indexOf(TRACE) + TRACE.length)) as { pid: number; change: number; fontSize: number; runs: number })
    const olderRan = () => changes().at(-1)?.tasks.some((task) => task.runs.some((one) => one.status !== "unconfirmed"))
    await until("the work of both at once", 45, () => {
      if (working.exitCode !== null || working.signalCode) throw new Error(`the native desktop ended early: ${working.exitCode ?? working.signalCode}\n${said.slice(-2_000)}`)
      return nativeChanges().length >= 40 && changes().length >= before + 20 && olderRan()
    })
    const together = { olderAlive: alive(olderPid), nativeAlive: alive(nativeChanges()[0]!.pid), olderChanges: changes().length - before, nativeChanges: nativeChanges().length }
    working.kill("SIGKILL")
    await working.exited
    await Promise.all([listening, complaints])
    const atStop = changes().length
    await until("the older client's work after the native desktop was ended", 20, () => changes().length >= atStop + 10)
    expect(alive(olderPid) && together.olderAlive && together.nativeAlive, `not both were running: ${JSON.stringify(together)}`)

    // The program again, on what the killed one left.
    const smoke = await finished([desktop.path, "--engine-smoke"])
    const again = await headless()
    for (const { out, err, code, signal } of [first, again]) expect(code === 0 && /^headless-smoke surface=\w+ .* elements=[1-9]\d*$/.test(out), `the native start ended with ${code ?? signal}: ${out} ${err}`)
    expect(smoke.code === 0 && smoke.out.startsWith(`engine-smoke version=${engine.engineVersion} `) && smoke.out.includes(" stopped=true "), `the native engine did not start: ${smoke.out} ${smoke.err}`)
    await until("the end of what the native desktop started", 10, () => !run("/bin/ps", ["-axwwo", "command="]).includes(nativeFolder)).catch(() => {})

    // Nobody writes the native data root now but someone who should not.
    const left = digestOf(nativeRoot)
    const afterNative = changes().length
    await until("the older client's last changes", 20, () => changes().length >= afterNative + 10)
    const untouched = digestOf(nativeRoot) === left
    expect(untouched, "the native data root changed after the native desktop had ended")

    writeFileSync(stop, "")
    await until("the end of the older client's changes", 10, () => lines<{ stopped?: boolean }>().some((line) => line.stopped))
    expect(alive(olderPid), "the older client ended before it was asked to")
    process.kill(olderPid, "SIGTERM")
    const ended = await Promise.race([olderExit, Bun.sleep(20_000).then(() => "nothing")])
    expect(ended === "0", `the older client ended with ${ended}`)
    await until("the end of what the older client started", 10, () => !run("/bin/ps", ["-axwwo", "command="]).includes(folder)).catch(() => {})
    // Both to the very end, so nothing that is left or comes late goes unseen.
    const [olderSeen, nativeSeen, { fronts, remotes, samples }] = await Promise.all([olderWatch.end(), nativeWatch.end(), seen.end()])

    // What each has on the disk is what it said it wrote, and nothing of the other.
    const made = changes()
    const last = made.at(-1)!
    const documentOf = (root: string, name: string) => JSON.parse(readFileSync(join(root, name), "utf8"))
    // The older client saves what its interface is told in `default.dat`; its `settings.json` has what it began with.
    const [olderSize, olderFirstSize, nativeSize] = [[olderRoot, "default.dat"], [olderRoot, "settings.json"], [nativeRoot, "settings.json"]].map(([root, name]) => documentOf(root!, name!).ui.appearance.fontSize as number)
    const pageStore = documentOf(olderRoot, "state/ui/default.dat")["coexistence-check"] as string
    const olderLedger = ledgerOf<{ policy_json: string }>(olderRoot, "SELECT policy_json FROM builtin_governance")
    const nativeLedger = ledgerOf<{ package_id: string }>(nativeRoot, "SELECT package_id FROM packages")
    const nativeMade = nativeChanges()
    const failures = lines<{ failed?: string }>().flatMap((line) => line.failed ?? [])
    expect(made.every((one) => one.saved && one.committed) && failures.length === 0, `the older client could not save: ${[...failures, JSON.stringify(made.find((one) => !one.saved || !one.committed))][0]}`)
    expect(olderSize === last.fontSize && pageStore === last.denied, `the older client's files hold ${olderSize} and ${pageStore}, and not ${last.fontSize} and ${last.denied}`)
    expect(olderLedger.integrity === "ok" && olderLedger.rows.length === 1 && olderLedger.rows[0]!.policy_json.includes(`"${last.denied}"`), `the older ledger is ${JSON.stringify(olderLedger)}`)
    // One more may be committed and not said yet when it is killed.
    const [olderSizes, nativeSizes] = [made, nativeMade].map((all) => new Set(all.map((one) => one.fontSize)))
    expect(nativeSizes!.has(nativeSize!) && !olderSizes!.has(nativeSize!), `the native settings.json holds ${nativeSize}`)
    expect(!nativeSizes!.has(olderFirstSize!) && !nativeSizes!.has(olderSize!), `the older client's files hold the native ${olderFirstSize} or ${olderSize}`)
    expect(nativeLedger.integrity === "ok" && [0, 1].includes(nativeLedger.rows.length - nativeMade.length), `the native ledger is ${nativeLedger.integrity} with ${nativeLedger.rows.length} packages after ${nativeMade.length}`)

    const [olderTask, ...otherTasks] = last.tasks
    expect(olderTask?.prompt === OLDER_PROMPT && olderTask.runs.length === 1 && otherTasks.length === 0, `the older client's tasks are ${JSON.stringify(last.tasks)}`)
    expect(nativeMade.every((one) => one.runs === 1), "the native task ran more than once")
    const adopted = holding(nativeRoot, [OLDER_MARK, OLDER_PROMPT])
    const leaked = holding(olderRoot, NATIVE_MARKS)
    const stores = filesBelow(nativeRoot).map((file) => file.path).filter((path) => path.endsWith("default.dat"))
    expect(adopted.length === 0 && stores.length === 0, `the native data root holds the older client's ${[...adopted, ...stores].join(", ")}`)
    expect(leaked.length === 0, `the older client's data root holds the native desktop's ${leaked.join(", ")}`)

    const filesOf = (seen: { opened: string[] }) => seen.opened.filter((path) => path.startsWith(`${folder}/`) && statSync(path, { throwIfNoEntry: false })?.isDirectory() !== true)
    const both = filesOf(olderSeen).filter((path) => filesOf(nativeSeen).includes(path))
    expect(both.length === 0, `both clients opened ${both.join(", ")}`)
    // Seen in samples, not refused: this is all there is against the older client in the native data root and for the engine start.
    const inside = (path: string, folders: readonly string[]) => folders.some((one) => path === one || path.startsWith(`${one}/`))
    const nativeForeign = nativeSeen.opened.filter((path) => inside(path, [...developerFolders(), olderRoot]))
    // The older client runs from this checkout, and may open that.
    const olderForeign = olderSeen.opened.filter((path) => inside(path, [realpathSync(homedir()), nativeRoot]) && !inside(path, [realpathSync(repository)]))
    expect(nativeForeign.length === 0, `the native desktop opened ${nativeForeign[0]}`)
    expect(olderForeign.length === 0, `the older client opened ${olderForeign[0]}`)
    expect(filesOf(olderSeen).some((path) => path.startsWith(olderRoot)) && filesOf(nativeSeen).length > 0, "the files of a client were not seen")
    const orphans = [...olderSeen.left, ...nativeSeen.left].map((one) => one.command.replaceAll(folder, ""))
    expect(orphans.length === 0, `left running: ${orphans.join("; ")}`)
    const ours = new Set([...olderSeen.seen, ...nativeSeen.seen].map((one) => one.pid))
    const visible = made.reduce((most, one) => Math.max(most, one.visibleWindows), 0)
    expect(fronts.length > 0 && fronts.every((pid) => !ours.has(pid)) && visible === 0, `a client came to the front, or showed ${visible} windows`)

    expect(samples > 0 && remotes.length === 0, `connected to ${remotes.join(", ")}`)

    unregister()
    const now = ownersSide()
    const strays = now.names.filter((name) => !owners.names.includes(name))
    expect(strays.length === 0, `new in the owner's library: ${strays.join(", ")}`)
    expect(Bun.deepEquals(now.installedState, owners.installedState), "the state of the owner's installed client changed")

    const programsOf = (seen: { seen: { program: string }[] }) => [...new Set(seen.seen.map((one) => one.program.replace(/^.*\/native-coexistence-[^/]+/, "")))].sort()
    const facts = {
      schemaVersion: 1,
      status: problems.length === 0 ? "passed" : "failed",
      checkedAt: new Date().toISOString(),
      sourceCommit: run("git", ["rev-parse", "HEAD"], repository).trim(),
      modified: run("git", ["status", "--porcelain", "--", "codepuppy-desktop", "packages", "scripts/native-package"], repository).split("\n").filter(Boolean),
      seconds: { build: Math.round((built - began) / 1000), run: Math.round((performance.now() - built) / 1000) },
      machine: machineFacts(),
      olderClient: {
        ...olderBuild,
        electron,
        flags: olderFlags,
        environment: Object.keys(olderEnvironment).sort(),
        programs: programsOf(olderSeen),
        dataRoot: olderRoot.replace(folder, "").replace(/onboarding-[0-9a-f-]+/, "onboarding-<uuid>"),
        changes: made.length,
        task: olderTask,
        ledgerIntegrity: olderLedger.integrity,
        exit: ended,
      },
      native: {
        desktopSha256: desktop.sha256,
        engine,
        programs: programsOf(nativeSeen),
        dataRoot: nativeRoot.replace(folder, ""),
        firstStart: first.out,
        engineStart: smoke.out.replaceAll(folder, "").replace(/pid=\d+/, "pid=<pid>"),
        restart: again.out,
        changes: nativeMade.length,
        packages: nativeLedger.rows.length,
        taskRuns: nativeMade.at(-1)?.runs,
        ledgerIntegrity: nativeLedger.integrity,
        endedBy: working.signalCode,
      },
      together,
      afterNativeWasKilled: { olderChanges: made.length - atStop, nativeRootUnchanged: untouched },
      isolation: {
        trap: "SIGKILL on file-read-data and file-write*, for every native program but the engine start",
        trapped: ["the older client's data root", "~/Library/Keychains", "~/Library/Application Support"],
        trapProof: caught.signal,
        observedOnly: ["the older client in the native data root", "the files and connections of the native engine start"],
        filesOpenedByBoth: both.length,
        nativeFilesHoldingOlderData: adopted.length,
        olderFilesHoldingNativeData: leaked.length,
        samples: { older: olderSeen.samples, native: nativeSeen.samples },
        openedInTheOwnersHome: { older: olderForeign.length, native: nativeForeign.length },
        visibleWindows: visible,
        broughtToFront: fronts.filter((pid) => ours.has(pid)).length,
        connections: { samples, remote: remotes.length, refused: [...new Set(lines<{ refused?: string }>().flatMap((line) => line.refused?.replace(homedir(), "~") ?? []))].sort() },
        keptBack: [...new Set(lines<{ keptBack?: string }>().flatMap((line) => line.keptBack ?? []))].sort(),
        ownersLibrary: { newNames: strays.length, installedState: now.installedState },
      },
      ownedChildrenAfterExit: orphans.length,
    }
    console.log(JSON.stringify(facts, null, 2))
    if (problems.length > 0) throw new Error(`the clients do not live side by side:\n${problems.join("\n")}`)
    mkdirSync(dirname(EVIDENCE), { recursive: true })
    writeFileSync(EVIDENCE, `${JSON.stringify(facts, null, 2)}\n`)
  } catch (error) {
    for (const path of [log, output, ...new Bun.Glob("older/tmp/*/desktop/logs/**/*.log").scanSync({ cwd: folder, absolute: true })].filter((file) => existsSync(file)))
      console.error(`== ${path.replace(folder, "")}\n${readFileSync(path, "utf8").trimEnd().split("\n").slice(-12).join("\n")}`)
    throw error
  } finally {
    // By the numbers of what was started here and the folder of this run, never by a name: the owner's own client may be running.
    const mine = run("/bin/ps", ["-axwwo", "pid=,command="]).split("\n").filter((line) => line.includes(folder)).map((line) => Number.parseInt(line))
    for (const pid of new Set([...started, ...mine])) if (pid !== process.pid && mine.includes(pid) && alive(pid)) process.kill(pid, "SIGKILL")
    unregister()
    rmSync(folder, { recursive: true, force: true })
  }

  /** Takes back what macOS noted of the Electron copy: its applications and its preferences. */
  function unregister() {
    if (!existsSync(copy)) return
    const frameworks = join(copy, "Contents/Frameworks")
    const lsregister = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    for (const application of [copy, ...readdirSync(frameworks).filter((name) => name.endsWith(".app")).map((name) => join(frameworks, name))]) Bun.spawnSync([lsregister, "-u", application])
    Bun.spawnSync(["/usr/bin/defaults", "delete", COPY_ID])
    rmSync(join(homedir(), "Library/Preferences", `${COPY_ID}.plist`), { force: true })
  }
}

if (import.meta.main) await main()
