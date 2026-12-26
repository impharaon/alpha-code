#!/usr/bin/env bun
// Runs a built candidate the way a computer without a checkout does, and says what it saw:
//
//   bun scripts/native-package/verify-candidate.ts --bundle "<…/Code Puppy.app>" [--evidence <folder>]
//
// Nothing is unpacked or run before the release beside the bundle verifies: its signature under its trust, its bill and the digest of
// every file of it and of the bundle (`openCandidate`). What is run then is not the bundle but the application taken out of the archive beside it, in a folder of its own with an empty
// home and three variables. An older client's data root lies in that home, and its ledger is written to all the while. The
// desktop runs where the kernel refuses it every file of the developer's; the engine, whose children need a sandbox of their
// own, runs without that and is watched. With `--evidence` the findings replace the `macOS-arm64` part of
// `<folder>/g10-evidence.json`, and the small release documents they speak of and the `Cargo.lock` of the candidate are copied
// beside it for the G10 gate.
import { Database } from "bun:sqlite"
import { execFileSync } from "node:child_process"
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs"
import { release } from "node:os"
import { basename, dirname, join, posix, resolve } from "node:path"
import { parseArgs } from "node:util"
import { homeVariables } from "../test-isolation/home"
import { filesBelow, programsOf } from "./bundle-files"
import { checkServices } from "./services"
import {
  APP_IDS,
  DATA_ROOTS,
  ENGINE_DIRECTORY,
  ENGINE_FILES,
  RUNTIME_MANIFEST,
  appBundle,
  engineDirectory,
  executable,
  processors,
  type BundleFile,
  type Channel,
} from "./candidate"
import { smokeProblems } from "./builds"
import { detachedFolder, developerFolders, madeFrom, openCandidate, unpack } from "./detached"
import { REPLY, driveEngine } from "./engine-drive"
import { repository } from "./engine-runtime"
import { EVIDENCE_FILE, MANIFEST_FILE, SAMPLES } from "./release"

/** What a data root holds after a start (`crates/codepuppy-storage/src/layout.rs`). */
const LAYERS = ["settings.json", "config.jsonc", "credentials", "state", "cache", "runtimes", "opencode", "engine-scratch-cwd", "logs"]
/** What a start may make in the home beside `Library`. */
const HOME_FOLDERS = ["code-puppy", ".config", ".local", ".local/bin"]
/** Where the desktop writes the instructions of its engine (`LayoutKey::Identity`, `LayoutKey::Behavior`). */
const [INSTRUCTIONS, IDENTITY, BEHAVIOR] = ["state/engine", "codepuppy-identity.md", "codepuppy-behavior.md"]

const run = (command: string, args: string[], cwd = "/") => execFileSync(command, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 })
export const problems: string[] = []
export const expect = (holds: unknown, problem: string) => void (holds || problems.push(problem))

/** Every library a Mach-O file of the bundle loads, and those that are neither of macOS nor in the bundle. */
export function linked(files: readonly BundleFile[], bundle: string) {
  const programs = programsOf(files)
  const own = new Set(files.map((file) => file.path))
  /** Whether `name`, as the file at `path` spells it, is a file of the bundle. Such a file says from where it looks for others. */
  const inside = (path: string, name: string) => {
    const from = (spelled: string) => spelled.match(/^@(?:loader|executable)_path(\/.*)?$/) && posix.join(dirname(path), spelled.replace(/^@\w+\/?/, ""))
    const searched = () => [...run("otool", ["-arch", "all", "-l", join(bundle, path)]).matchAll(/cmd LC_RPATH\n.*\n\s*path (.*) \(offset/g)].map((found) => from(found[1]!))
    const places = name.startsWith("@rpath/") ? searched().map((folder) => folder && posix.join(folder, name.slice("@rpath/".length))) : [from(name)]
    return places.some((place) => place && own.has(place))
  }
  const libraries = programs.flatMap((file) => {
    // A line of its own names the file and, where there are several, the processor. What it is called and what it loads follow it.
    const said = (what: string) => run("otool", ["-arch", "all", what, join(bundle, file.path)]).split("\n").filter((line) => line && !line.endsWith(":"))
    const names = said("-D")
    const loaded = said("-L").map((line) => line.trim().split(" (")[0]!)
    return loaded.filter((name) => !names.includes(name)).map((name) => ({ file: file.path, name }))
  })
  const outside = libraries.filter(({ file, name }) => !/^(\/usr\/lib|\/System\/Library)\//.test(name) && !inside(file, name))
  return {
    programs: programs.map((file) => file.path),
    libraries: [...new Set(libraries.map((library) => library.name))].sort(),
    problems: [...new Set(outside.map(({ file, name }) => `${file} loads ${name}, which is neither a part of macOS nor of the application`))],
  }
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
  const root = join(home, "Library/Application Support", APP_IDS[channel])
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
    const added = filesBelow(root).map((file) => file.path).filter((path) => !(path in documents) && !path.startsWith("state/packages.db"))
    expect(changed.length === 0 && added.length === 0, `the older client's files changed: ${[...changed.map(([name]) => name), ...added].join(", ")}`)
    const rows = (ledger.query("SELECT COUNT(*) AS count FROM packages").get() as { count: number }).count
    const integrity = (ledger.query("PRAGMA integrity_check").get() as { integrity_check: string }).integrity_check
    ledger.close()
    expect(integrity === "ok" && rows === written && written > 0, `the older client's ledger has ${rows} of ${written} rows and says ${integrity}`)
    return { dataRoot: root.slice(home.length + 1), filesChanged: changed.length + added.length, ledgerWritesMeanwhile: written, ledgerIntegrity: integrity }
  }
}

/** Puts an engine that must not run where the data root of a channel would carry one: its Node leaves a mark and ends. */
function strayEngine(dataRoot: string) {
  const at = (name: string) => join(dataRoot, "runtimes/engine", name)
  for (const file of Object.values(ENGINE_FILES)) {
    mkdirSync(dirname(at(file)), { recursive: true })
    writeFileSync(at(file), "{}")
  }
  writeFileSync(at(ENGINE_FILES.node), `#!/bin/sh\n: > "$0.ran"\nexit 9\n`, { mode: 0o755 })
  return () => existsSync(`${at(ENGINE_FILES.node)}.ran`)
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
  if (!values.bundle) throw new Error("--bundle names the application to check")
  const opened = openCandidate(values.bundle)
  const { bundle, candidate, files, runtime, manifest, documents, archive, cargoLock, cargoLockSha256, trusted } = opened
  const { channel } = candidate
  const developer = developerFolders()
  run("codesign", ["--verify", "--deep", "--strict", bundle])
  await checkServices(engineDirectory(bundle))
  const links = linked(files, bundle)
  problems.push(...links.problems)
  if (problems.length > 0) throw new Error(`the candidate is not run:\n${problems.join("\n")}`)

  const folder = detachedFolder("native-candidate")
  try {
    const at = (name: string) => {
      mkdirSync(join(folder, name), { recursive: true })
      return join(folder, name)
    }
    const [home, elsewhere, work, temporary] = ["home", "other-root", "work", "tmp"].map(at) as [string, string, string, string]
    const app = unpack(opened, join(folder, "Applications"))

    const environment = { ...homeVariables(home), PATH: "/usr/bin:/bin:/usr/sbin:/sbin", TMPDIR: temporary, NODE_PATH: "" }
    const sealed = `(version 1)(allow default)${developer.map((path) => `(deny file-read* file-write* (subpath ${JSON.stringify(path)}))`).join("")}`
    const start = async (command: string[]) => {
      const child = Bun.spawn(command, { cwd: work, env: environment, stdin: "ignore", stdout: "pipe", stderr: "pipe" })
      const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
      return { out: out.trim(), err: err.trim(), code }
    }
    const desktop = (...args: string[]) => start([executable(app), ...args])
    const sealedDesktop = (...args: string[]) => start(["/usr/bin/sandbox-exec", "-p", sealed, executable(app), ...args])

    const older = olderClient(home, channel)
    const dataRoot = join(home, "Library/Application Support", DATA_ROOTS[channel])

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

    // On a clean data root, and on one that carries an engine of its own.
    const strayRan = strayEngine(elsewhere)
    const engineWatch = watch(folder)
    const smokes = []
    for (const args of [[], ["--data-root", elsewhere]]) smokes.push(await desktop("--engine-smoke", ...args))
    const smokeSeen = foreign("the engine of the desktop", await engineWatch.end(), folder, developer)
    for (const { code, out, err } of smokes) for (const problem of smokeProblems(runtime, engineDirectory(app), out)) expect(false, `${problem} (exit ${code}) ${err}`)
    expect(smokes.every((one) => one.code === 0) && !strayRan(), "the engine of a data root was started")
    expect(!existsSync(join(dataRoot, "runtimes/engine")), "an engine was put into the data root")

    // Everything in the home that was not there before is the channel's own root or the folder for new projects.
    const made = filesBelow(home).map((file) => file.path)
    const root = dataRoot.slice(home.length + 1)
    const ours = made.filter((path) => path.startsWith(`${root}/`))
    const strays = made.filter((path) => !path.startsWith(`${root}/`) && !path.startsWith(`${root.replace(DATA_ROOTS[channel], APP_IDS[channel])}/`))
    expect(strays.length === 0, `files outside of the data root: ${strays.join(", ")}`)
    const layers = [...new Set(ours.map((path) => path.slice(root.length + 1).split("/")[0]!))].sort()
    // Beside `Library` stand the folder for work without a project (ADR-025#workspace) and the two above what the fence protects,
    // which nothing in the fence can make (`free_places.rs`). Nothing is in them yet.
    const entries = readdirSync(home).sort()
    const folders = readdirSync(home, { recursive: true, encoding: "utf8" }).filter((path) => !/^Library(\/|$)/.test(path)).sort()
    expect(folders.every((path) => HOME_FOLDERS.includes(path)), `the home holds ${folders.join(", ")}`)
    expect(layers.every((layer) => LAYERS.includes(layer)), `the data root holds ${layers.join(", ")}`)
    expect(!existsSync(dataRoot) || (statSync(dataRoot).mode & 0o777) === 0o700, "others can read the data root")
    const taken = ours.filter((path) => readFileSync(join(home, path)).includes("older-client"))
    expect(taken.length === 0, `taken from the older client: ${taken.join(", ")}`)
    // What the program tells its engine about itself, where the engine reads it (T11). The start above wrote it; nobody else has.
    const told = (name: string) => (ours.includes(`${root}/${INSTRUCTIONS}/${name}`) ? readFileSync(join(dataRoot, INSTRUCTIONS, name), "utf8") : "")
    const guidance = readFileSync(join(repository, "codepuppy-desktop/crates/codepuppy-engine/assets/response-guidance.md"), "utf8")
    const instructions = { identity: told(IDENTITY).includes("You are running inside **Code Puppy**"), behavior: told(BEHAVIOR) === guidance }
    expect(instructions.identity && instructions.behavior, `the engine of the desktop was not told what it runs in: ${JSON.stringify(instructions)}`)

    const turnFolder = at("turn")
    const turnWatch = watch(folder)
    const turn = await driveEngine({ engine: engineDirectory(app), sandbox: turnFolder, denied: developer, started: () => {} })
    const turnSeen = foreign("the session", await turnWatch.end(), folder, developer)
    expect(turn.engineVersion === runtime.engine && turn.extension === "active", `the engine is ${turn.engineVersion} with its extension ${turn.extension}`)
    expect(turn.handshake.withoutPassword === 401 && turn.handshake.withPassword === 200, `the handshake answered ${JSON.stringify(turn.handshake)}`)
    expect(turn.turn.reply === REPLY && turn.turn.modelRequests.length === 1, `the turn ended with ${JSON.stringify(turn.turn)}`)
    expect(turn.exit === 0, `the engine ended with ${turn.exit}`)
    const beside = older()

    const facts = {
      status: problems.length === 0 ? "verified-detached-candidate" : "failed",
      checkedAt: new Date().toISOString(),
      host: { platform: process.platform, arch: process.arch, release: release() },
      candidate: { ...candidate, ...madeFrom(candidate) },
      bundle: {
        files: files.length,
        machO: links.programs.length,
        libraries: links.libraries.length,
        librariesOutsideMacOS: links.libraries.filter((name) => !/^(\/usr\/lib|\/System\/Library)\//.test(name)).length,
        node: `${ENGINE_DIRECTORY}/${ENGINE_FILES.node}`,
      },
      release: {
        manifestSha256: new Bun.CryptoHasher("sha256").update(documents[MANIFEST_FILE]!).digest("hex"),
        sbomSha256: manifest.sbom.sha256,
        /** Where the lock file of the bill is, so that the bill can be made again after the dependencies went on. */
        candidateBuildCommit: runtime.sourceCommit,
        cargoLockSha256,
        artifacts: manifest.artifacts.map(({ filename, size, sha256 }: { filename: string; size: number; sha256: string }) => ({ filename, size, sha256 })),
        ...trusted,
      },
      signing: { manifestKey: "test", developerId: candidate.macSigning.signed, notarized: candidate.macSigning.notarized },
      execution: {
        installedFrom: basename(archive),
        headless: { starts: starts.length, exit: Math.max(...starts.map((one) => one.code)), said: starts[0]!.out, developerFolders: "refused by the kernel", ...headlessSeen },
        engine: {
          exit: Math.max(...smokes.map((one) => one.code)), starts: smokes.length, version: runtime.engine, node: runtime.node, buildId: runtime.buildId, sdkMode: runtime.sdkMode,
          entry: `${appBundle(channel)}/${ENGINE_DIRECTORY}/${ENGINE_FILES.entry}`, engineOfTheDataRoot: "not started", ...smokeSeen,
        },
        session: { ...turn, ...turnSeen },
        dataRoot: { name: DATA_ROOTS[channel], layers, homeEntries: entries, filesOutside: strays.length, instructions: { folder: INSTRUCTIONS, files: [IDENTITY, BEHAVIOR], ...instructions } },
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
      // As they were opened: another candidate may stand there by now.
      for (const [name, bytes] of Object.entries(documents)) writeFileSync(join(samples, name), bytes)
      writeFileSync(join(samples, RUNTIME_MANIFEST), files.find((file) => file.path === `${ENGINE_DIRECTORY}/${RUNTIME_MANIFEST}`)!.bytes)
      // The bill is made again from it after the dependencies went on and the commit of the candidate was squashed away.
      writeFileSync(join(samples, "Cargo.lock"), cargoLock)
      writeFileSync(file, `${JSON.stringify(evidence, null, 2)}\n`)
    }
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) await main()
