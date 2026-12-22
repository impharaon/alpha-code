#!/usr/bin/env bun
// Runs a built candidate the way a computer without a checkout does, and says what it saw:
//
//   bun scripts/native-package/verify-candidate.ts --bundle <…/CodePuppyNative.app> [--evidence <folder>]
//
// What is run is not the bundle but the application taken out of the archive beside it, in a folder of its own with an empty
// home and three variables. An older client's data root lies in that home, and its ledger is written to all the while. The
// desktop runs where the kernel refuses it every file of the developer's; the engine, whose children need a sandbox of their
// own, runs without that and is watched. With `--evidence` the findings replace the `macOS-arm64` part of
// `<folder>/g10-evidence.json`, and the small release documents they speak of are copied beside it for the G10 gate.
import { Database } from "bun:sqlite"
import { execFileSync } from "node:child_process"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs"
import { homedir, release, tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { bundleFiles, machineFolders, runtimeManifest } from "./build-candidate"
import {
  APP_BUNDLE,
  BUNDLE_IDS,
  ENGINE_DIRECTORY,
  ENGINE_FILES,
  EXECUTABLE,
  RUNTIME_MANIFEST,
  SBOM_FILE,
  URL_SCHEME,
  engineDirectory,
  executable,
  forbiddenContents,
  missingContents,
  type BundleFile,
  type Channel,
} from "./candidate"
import { REPLY, driveEngine } from "./engine-drive"
import { repository } from "./engine-runtime"
import { EVIDENCE_FILE, MANIFEST_FILE, SAMPLES, TRUST_FILE, releaseProblems } from "./release"
import { checkSbom, type RuntimeManifest } from "./sbom"

const PUBLISHED_TRUST = join(repository, "docs/contracts/desktop-release-manifest.trust.json")
/** What a data root holds after a start (`crates/codepuppy-storage/src/layout.rs`). */
const LAYERS = ["settings.json", "config.jsonc", "credentials", "state", "cache", "runtimes", "opencode", "engine-scratch-cwd", "logs"]

const run = (command: string, args: string[], cwd = "/") => execFileSync(command, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 })
export const problems: string[] = []
export const expect = (holds: unknown, problem: string) => void (holds || problems.push(problem))

/** Every library a Mach-O file of the bundle loads. */
function linked(files: readonly BundleFile[], bundle: string) {
  const programs = files.filter((file) => file.bytes.length > 4 && [0xfeedfacf, 0xcafebabe].includes(file.bytes.readUInt32LE(0)))
  const libraries = programs.flatMap((file) => {
    const own = run("otool", ["-D", join(bundle, file.path)]).trim().split("\n").slice(1)
    const loaded = run("otool", ["-L", join(bundle, file.path)]).split("\n").slice(1).map((line) => line.trim().split(" (")[0]!)
    return loaded.filter((name) => name && !own.includes(name)).map((name) => ({ file: file.path, name }))
  })
  for (const { file, name } of libraries) expect(/^(\/usr\/lib|\/System\/Library)\//.test(name), `${file} loads ${name}, which is no part of macOS`)
  return { programs: programs.map((file) => file.path), libraries: [...new Set(libraries.map((library) => library.name))].sort() }
}

/** What can be said of the bundle and the release without running them. */
function inspect(bundle: string) {
  const files = bundleFiles(bundle)
  problems.push(...missingContents(new Set(files.map((file) => file.path))), ...forbiddenContents(files, machineFolders()))
  const runtime = JSON.parse(readFileSync(join(engineDirectory(bundle), RUNTIME_MANIFEST), "utf8")) as RuntimeManifest
  expect(Bun.deepEquals(runtime, runtimeManifest(engineDirectory(bundle), runtime)), "the runtime manifest does not name the files that are there")

  const plist = JSON.parse(run("plutil", ["-convert", "json", "-o", "-", join(bundle, "Contents/Info.plist")]))
  const channel = (Object.keys(BUNDLE_IDS) as Channel[]).find((name) => BUNDLE_IDS[name] === plist.CFBundleIdentifier)
  if (!channel) throw new Error(`${plist.CFBundleIdentifier} is the identifier of no channel`)
  const schemes = plist.CFBundleURLTypes?.flatMap((type: { CFBundleURLSchemes: string[] }) => type.CFBundleURLSchemes)
  expect(schemes?.join() === URL_SCHEME && plist.CFBundleExecutable === EXECUTABLE, "Info.plist names another scheme or program")
  run("codesign", ["--verify", "--deep", "--strict", bundle])

  const source = (...args: string[]) => run("git", args, repository)
  const sbom = readFileSync(join(bundle, "Contents/Resources", SBOM_FILE), "utf8")
  const { name, version } = JSON.parse(sbom).metadata.component
  const timestamp = new Date(source("show", "-s", "--format=%cI", runtime.sourceCommit).trim()).toISOString()
  const cargoLock = source("show", `${runtime.sourceCommit}:codepuppy-desktop/Cargo.lock`)
  problems.push(...checkSbom(sbom, { name, version, channel, timestamp, cargoLock, runtime }))

  const published = join(dirname(bundle), "release")
  const read = (file: string) => JSON.parse(readFileSync(join(published, file), "utf8"))
  const unfit = releaseProblems(published, read(TRUST_FILE))
  const byPublishedTrust = releaseProblems(published, JSON.parse(readFileSync(PUBLISHED_TRUST, "utf8")))
  problems.push(...unfit)
  expect(byPublishedTrust.length > 0, "a test key is trusted like the published one")
  expect(readFileSync(join(published, SBOM_FILE), "utf8") === sbom, "the release and the application carry different bills")
  const manifest = read(MANIFEST_FILE)
  const cargoLockSha256 = new Bun.CryptoHasher("sha256").update(cargoLock).digest("hex")
  const trusted = { acceptedByTestTrust: unfit.length === 0, acceptedByPublishedTrust: byPublishedTrust.length === 0 }
  return { files, runtime, channel, manifest, trusted, cargoLockSha256, archive: join(published, manifest.artifacts.find((file: { kind: string }) => file.kind === "updater-archive").filename) }
}

interface Seen {
  pid: number
  /** The file that runs. */
  program: string
  command: string
}

/** Watches everything that runs out of `folder` or descends from it: its programs, variables and open files. */
export function watch(folder: string) {
  const seen = new Map<number, Seen>()
  const [opened, environments] = [new Set<string>(), new Map<number, string>()]
  const processes = () => {
    const programs = new Map(run("/bin/ps", ["-axwwo", "pid=,comm="]).split("\n").map((line) => [Number.parseInt(line), line.trim().replace(/^\d+\s+/, "")]))
    return run("/bin/ps", ["-axwwo", "pid=,ppid=,command="]).split("\n").flatMap((line) => {
      const [, pid, parent, command] = line.match(/^\s*(\d+)\s+(\d+)\s+(.*)$/) ?? []
      const program = programs.get(Number(pid))
      return program && command ? [{ pid: Number(pid), parent: Number(parent), program, command }] : []
    })
  }
  let samples = 0
  const sample = async () => {
    // In the order of their numbers a parent mostly comes first; one that does not is met in the next sample.
    for (const { pid, parent, program, command } of processes()) {
      const ours = pid !== process.pid && (seen.has(parent) || command.includes(folder))
      if (ours && !seen.has(pid)) seen.set(pid, { pid, program, command })
    }
    const living = [...seen.keys()]
    if (living.length === 0) return
    const [files, variables] = await Promise.all([
      Bun.$`/usr/sbin/lsof -nPw -Fn -p ${living.join(",")}`.nothrow().quiet().text(),
      Bun.$`/bin/ps -Ewwo pid=,command= -p ${living.join(",")}`.nothrow().quiet().text(),
    ])
    for (const line of files.split("\n")) if (line.startsWith("n/")) opened.add(line.slice(1))
    for (const line of variables.split("\n")) if (line.trim()) environments.set(Number.parseInt(line), line)
    samples += 1
  }
  let stopped = false
  const watching = (async () => {
    while (!stopped) {
      await sample()
      await Bun.sleep(40)
    }
  })()
  return {
    async end() {
      const left = processes().filter(({ pid, command }) => seen.get(pid)?.command === command || (pid !== process.pid && command.includes(folder)))
      stopped = true
      await watching
      return { seen: [...seen.values()], opened: [...opened].sort(), environments: [...environments.values()], left, samples }
    },
  }
}
type Watched = Awaited<ReturnType<ReturnType<typeof watch>["end"]>>

/** A client of the Electron line in the same home, which goes on writing its ledger. */
function olderClient(home: string, channel: Channel) {
  const root = join(home, "Library/Application Support", BUNDLE_IDS[channel].replace(".native", ""))
  const documents = {
    "default.dat": '{"settings.v3":"{\\"appearance\\":{\\"fontSize\\":22}}"}',
    "settings.json": '{"ui":{"appearance":{"fontSize":22}}}',
    "credentials/auth.json": '{"v":1,"enc":"older-client-secret"}',
    "state/automations/tasks.json": '{"older-client-task":{}}',
  }
  for (const [name, text] of Object.entries(documents)) {
    mkdirSync(dirname(join(root, name)), { recursive: true })
    writeFileSync(join(root, name), text)
  }
  const ledger = new Database(join(root, "state/packages.db"))
  ledger.run("PRAGMA journal_mode = WAL")
  ledger.run("CREATE TABLE packages (id INTEGER PRIMARY KEY, name TEXT NOT NULL)")
  let written = 0
  const writer = setInterval(() => ledger.run("INSERT INTO packages (name) VALUES (?)", [`older-client-package-${written++}`]), 25)
  return () => {
    clearInterval(writer)
    const changed = Object.entries(documents).filter(([name, text]) => readFileSync(join(root, name), "utf8") !== text)
    const added = bundleFiles(root).map((file) => file.path).filter((path) => !(path in documents) && !path.startsWith("state/packages.db"))
    expect(changed.length === 0 && added.length === 0, `the older client's files changed: ${[...changed.map(([name]) => name), ...added].join(", ")}`)
    const rows = (ledger.query("SELECT COUNT(*) AS count FROM packages").get() as { count: number }).count
    const integrity = (ledger.query("PRAGMA integrity_check").get() as { integrity_check: string }).integrity_check
    ledger.close()
    expect(integrity === "ok" && rows === written && written > 0, `the older client's ledger has ${rows} of ${written} rows and says ${integrity}`)
    return { dataRoot: root.slice(home.length + 1), filesChanged: changed.length + added.length, ledgerWritesMeanwhile: written, ledgerIntegrity: integrity }
  }
}

/** Reports what a watched run touched that is not its own. */
export function foreign(what: string, watched: Watched, folder: string, developer: readonly string[]) {
  const electron = [...watched.seen.map((one) => one.program), ...watched.opened].filter((name) => /Electron|app\.asar|Chromium/i.test(name))
  const developerFiles = watched.opened.filter((path) => developer.some((home) => path === home || path.startsWith(`${home}/`)))
  const variables = watched.environments.filter((line) => /ELECTRON_RUN_AS_NODE=/.test(line) || developer.some((home) => line.includes(home)))
  const readable = watched.samples > 0 && watched.opened.length > 0 && watched.environments.some((line) => /\bHOME=/.test(line))
  expect(readable, `${what}: its files or variables were not seen`)
  expect(electron.length === 0, `${what}: uses Electron: ${electron[0]}`)
  expect(developerFiles.length === 0, `${what}: opened ${developerFiles[0]}`)
  expect(variables.length === 0, `${what}: a variable names Electron or a developer's folder`)
  expect(watched.left.length === 0, `${what}: left ${watched.left.map((one) => one.command).join("; ")}`)
  const outside = watched.opened.filter((path) => !path.startsWith(folder)).map((path) => path.split("/").slice(0, 4).join("/"))
  return {
    programs: [...new Set(watched.seen.map((one) => one.program.replace(folder, "")))].sort(),
    samples: watched.samples,
    openedFiles: watched.opened.length,
    openedOutsideItsOwnFolder: [...new Set(outside)],
    developerFiles: developerFiles.length,
    electronFiles: electron.length,
    ownedChildrenAfterExit: watched.left.length,
  }
}

async function main() {
  const { values } = parseArgs({ options: { bundle: { type: "string" }, evidence: { type: "string" } } })
  if (process.platform !== "darwin" || process.arch !== "arm64") throw new Error("a macOS arm64 candidate runs on one")
  if (!values.bundle) throw new Error("--bundle names the application to check")
  const bundle = realpathSync(resolve(values.bundle))
  const developer = [...new Set([repository, homedir(), ...machineFolders()].map((folder) => (existsSync(folder) ? realpathSync(folder) : folder)))]
  const { files, runtime, channel, manifest, trusted, cargoLockSha256, archive } = inspect(bundle)
  const links = linked(files, bundle)

  const folder = mkdtempSync(join(realpathSync(tmpdir()), "native-candidate-"))
  if (developer.some((home) => folder.startsWith(`${home}/`))) throw new Error(`${folder} lies in a developer's folder; TMPDIR has to lead out of it`)
  try {
    const at = (name: string) => {
      mkdirSync(join(folder, name), { recursive: true })
      return join(folder, name)
    }
    const [applications, home, elsewhere, work, temporary] = ["Applications", "home", "other-root", "work", "tmp"].map(at) as [string, string, string, string, string]
    run("ditto", ["-x", "-k", archive, applications])
    const app = join(applications, APP_BUNDLE)
    expect(Bun.deepEquals(bundleFiles(app), files), "the archive holds another application than the bundle")
    run("codesign", ["--verify", "--deep", "--strict", app])

    const environment = { HOME: home, PATH: "/usr/bin:/bin:/usr/sbin:/sbin", TMPDIR: temporary, NODE_PATH: "" }
    const sealed = `(version 1)(allow default)${developer.map((path) => `(deny file-read* file-write* (subpath ${JSON.stringify(path)}))`).join("")}`
    const start = async (command: string[]) => {
      const child = Bun.spawn(command, { cwd: work, env: environment, stdin: "ignore", stdout: "pipe", stderr: "pipe" })
      const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
      return { out: out.trim(), err: err.trim(), code }
    }
    const desktop = (...args: string[]) => start([executable(app), ...args])
    const sealedDesktop = (...args: string[]) => start(["/usr/bin/sandbox-exec", "-p", sealed, executable(app), ...args])

    const older = olderClient(home, channel)
    const dataRoot = join(home, "Library/Application Support", BUNDLE_IDS[channel])

    // The seal holds: the same profile refuses the checkout to a program that asks for it.
    const refused = await start(["/usr/bin/sandbox-exec", "-p", sealed, "/bin/cat", join(repository, "package.json")])
    expect(refused.code !== 0 && refused.out === "", "the seal does not keep a program from the checkout")

    // A first start, a restart on what it left, and a start on a root of the caller's choice.
    const headlessWatch = watch(folder)
    const starts = []
    for (const args of [[], [], ["--data-root", elsewhere]]) starts.push(await sealedDesktop("--headless-smoke", ...args))
    const headlessSeen = foreign("the headless start", await headlessWatch.end(), folder, developer)
    for (const { code, out, err } of starts) expect(code === 0 && /^headless-smoke surface=\w+ .* elements=[1-9]\d*$/.test(out), `the headless start ended with ${code}: ${out} ${err}`)
    expect(new Set(starts.map((one) => one.out)).size === 1, "a restart draws another window")

    const engineWatch = watch(folder)
    const smoke = await desktop("--engine-smoke")
    const smokeSeen = foreign("the engine of the desktop", await engineWatch.end(), folder, developer)
    const entry = join(engineDirectory(app), ENGINE_FILES.entry)
    const said = smoke.out.match(/^engine-smoke version=(\S+) pid=\d+ stopped=true entry=(.*)$/)
    expect(smoke.code === 0 && said?.[1] === runtime.engine && said[2] === entry, `the packaged engine did not start: ${smoke.out} ${smoke.err}`)
    expect(!existsSync(join(dataRoot, "runtimes/engine")), "an engine was put into the data root")

    // Everything in the home that was not there before is the channel's own root or the folder for new projects.
    const made = bundleFiles(home).map((file) => file.path)
    const root = dataRoot.slice(home.length + 1)
    const ours = made.filter((path) => path.startsWith(`${root}/`))
    const strays = made.filter((path) => !path.startsWith(`${root}/`) && !path.startsWith(`${root.replace(".native", "")}/`))
    expect(strays.length === 0, `files outside of the data root: ${strays.join(", ")}`)
    const layers = [...new Set(ours.map((path) => path.slice(root.length + 1).split("/")[0]!))].sort()
    // Beside `Library` the engine makes one folder for work without a project (ADR-025#workspace). Nothing is in it yet.
    const entries = readdirSync(home).sort()
    const others = entries.filter((entry) => entry !== "Library")
    expect(others.length <= 1 && others.every((entry) => readdirSync(join(home, entry)).length === 0), `the home holds ${entries.join(", ")}`)
    expect(layers.every((layer) => LAYERS.includes(layer)), `the data root holds ${layers.join(", ")}`)
    expect(!existsSync(dataRoot) || (statSync(dataRoot).mode & 0o777) === 0o700, "others can read the data root")
    const taken = ours.filter((path) => readFileSync(join(home, path)).includes("older-client"))
    expect(taken.length === 0, `taken from the older client: ${taken.join(", ")}`)

    const turnFolder = at("turn")
    const turnWatch = watch(folder)
    const turn = await driveEngine({ engine: engineDirectory(app), sandbox: turnFolder, denied: developer, started: () => {} })
    const turnSeen = foreign("the session", await turnWatch.end(), folder, developer)
    expect(turn.engineVersion === runtime.engine && turn.extension === "active", `the engine is ${turn.engineVersion} with its extension ${turn.extension}`)
    expect(turn.handshake.withoutPassword === 401 && turn.handshake.withPassword === 200, `the handshake answered ${JSON.stringify(turn.handshake)}`)
    expect(turn.turn.reply === REPLY && turn.turn.modelRequests.length === 1, `the turn ended with ${JSON.stringify(turn.turn)}`)
    expect(turn.exit === 0, `the engine ended with ${turn.exit}`)
    const beside = older()

    const candidate = JSON.parse(readFileSync(join(dirname(bundle), "candidate.json"), "utf8"))
    const facts = {
      status: problems.length === 0 ? "verified-detached-candidate" : "failed",
      checkedAt: new Date().toISOString(),
      host: { platform: process.platform, arch: process.arch, release: release() },
      candidate,
      bundle: {
        files: files.length,
        machO: links.programs.length,
        libraries: links.libraries.length,
        librariesOutsideMacOS: links.libraries.filter((name) => !/^(\/usr\/lib|\/System\/Library)\//.test(name)).length,
        node: `${ENGINE_DIRECTORY}/${ENGINE_FILES.node}`,
      },
      release: {
        manifestSha256: new Bun.CryptoHasher("sha256").update(readFileSync(join(dirname(archive), MANIFEST_FILE))).digest("hex"),
        sbomSha256: manifest.sbom.sha256,
        cargoLockSha256,
        artifacts: manifest.artifacts.map(({ filename, size, sha256 }: { filename: string; size: number; sha256: string }) => ({ filename, size, sha256 })),
        ...trusted,
      },
      signing: { manifestKey: "test", developerId: candidate.macSigning.signed, notarized: candidate.macSigning.notarized },
      execution: {
        installedFrom: archive.slice(dirname(archive).length + 1),
        headless: { starts: starts.length, exit: Math.max(...starts.map((one) => one.code)), said: starts[0]!.out, developerFolders: "refused by the kernel", ...headlessSeen },
        engine: { exit: smoke.code, version: said?.[1], entry: `${APP_BUNDLE}/${ENGINE_DIRECTORY}/${ENGINE_FILES.entry}`, ...smokeSeen },
        session: { ...turn, ...turnSeen },
        dataRoot: { name: BUNDLE_IDS[channel], layers, homeEntries: entries, filesOutside: strays.length },
        olderClient: beside,
        ownedChildrenAfterExit: headlessSeen.ownedChildrenAfterExit + smokeSeen.ownedChildrenAfterExit + turnSeen.ownedChildrenAfterExit,
      },
      unverified: [
        "Apple Developer ID signature and notarization (pending release authorization)",
        "a window on a screen: the desktop ran headless",
        "an update of an installed client through its own updater",
      ],
    }
    console.log(JSON.stringify(facts, null, 2))
    if (problems.length > 0) throw new Error(`the candidate does not hold:\n${problems.join("\n")}`)
    if (values.evidence) {
      const file = join(resolve(values.evidence), EVIDENCE_FILE)
      const evidence = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : { schemaVersion: 1, platforms: {} }
      evidence.platforms = { ...evidence.platforms, "macOS-arm64": facts }
      const samples = join(resolve(values.evidence), SAMPLES)
      mkdirSync(samples, { recursive: true })
      for (const name of [MANIFEST_FILE, `${MANIFEST_FILE}.sig`, TRUST_FILE, manifest.updater.feeds[0].filename]) cpSync(join(dirname(archive), name), join(samples, name))
      cpSync(join(engineDirectory(bundle), RUNTIME_MANIFEST), join(samples, RUNTIME_MANIFEST))
      writeFileSync(file, `${JSON.stringify(evidence, null, 2)}\n`)
    }
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) await main()
