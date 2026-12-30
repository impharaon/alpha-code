#!/usr/bin/env bun
// Everything of the acceptance that only a lit screen shows, in one run of about ten minutes that needs nobody:
//
//   bun scripts/native-package/verify-on-screen.ts --bundle "<…/Code Puppy.app>" --evidence <folder> --prepare
//   bun scripts/native-package/verify-on-screen.ts --bundle "<…/Code Puppy.app>" --evidence <folder>
//
// `--prepare` builds the test programs and unpacks the candidate. It opens no window and can be done at any time, and has to be: the run
// itself builds nothing. The run begins only while the screen is lit and unlocked and nobody has touched the computer for a minute, looks
// at that again before each check, and ends at once, with its windows closed, when somebody touches it. What is missing then is what the
// next run plays; `--again` plays all of it. `--only <suite>` and `--test <name>` play a part. `--wait <minutes>` waits for such a moment that
// long: whoever types the command has just touched the computer.
//
// `--unseen` plays the checks beside whoever works here, whatever the screen shows: that is how a change of a check is tried out. Every
// window is below the picture of the desktop, no program comes forward or has a place in the Dock, the clipboard is one of the run, keys go to
// the program under test alone, and the pointer is not touched. It counts for nothing.
//
// It writes a line for each check, `ok`, `red` or `not run` and why, the pictures and what the programs said. It ends with 0 only when every
// check ran on the screen and passed, with 1 when one is red and with 2 when one did not run.
import { execFileSync, spawn, spawnSync } from "node:child_process"
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { homeVariables } from "../test-isolation/home"
import { buildReleaseTest } from "./build-candidate"
import { madeFrom, machineFacts, openCandidate, place, sourceProblems, unpack } from "./detached"
import { repository } from "./engine-runtime"

export const RESULTS_FILE = "on-screen.json"
const PREPARED_FILE = "prepared.json"
const REGISTER = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
/** For how long nobody has touched the computer when a run begins. */
export const QUIET_SECONDS = 60

/** Programs with their checks, in the order they are played. What everything else rests on comes first: that a window is given the
 * keyboard by a click, that a screen reader reads it, that it gets a dragged file. Wrong about that is told within the first minute. */
export const SUITES = {
  use: {
    program: "on_screen_use",
    seconds: 60,
    checks: [
      "without_the_keyboard_nothing_is_typed_and_with_it_typing_goes_on",
      "a_screen_reader_reads_the_page_and_presses_what_is_on_it",
      "a_file_dragged_onto_the_window_goes_with_the_message",
      "a_text_and_a_picture_of_the_clipboard_are_pasted_and_it_is_as_it_was",
      "the_keys_of_the_user_make_everything_larger_and_smaller_again",
    ],
  },
  packaged: {
    program: "on_screen_packaged",
    seconds: 320,
    // One walk: each step needs those before it.
    together: true,
    checks: ["fresh_process", "process_tree", "login", "choose", "send", "approve", "interrupt", "quit", "restore", "once", "offline_relaunch"],
  },
  slice: {
    program: "on_screen_t05",
    seconds: 150,
    checks: [
      "the_first_slice_is_used_in_a_real_window",
      "it_is_drawn_as_well_with_one_pixel_to_a_point",
      "a_second_start_that_nobody_answers_shows_its_window_and_is_left",
    ],
  },
  shell: {
    program: "native_web_view_shell",
    seconds: 60,
    checks: [
      "a_preview_is_drawn_in_its_place_while_its_page_is_shown",
      "a_document_is_laid_out_in_its_place_at_the_size_the_user_wants",
      "the_wallet_is_drawn_in_a_window_of_its_own_and_goes_with_that_and_its_account",
    ],
  },
  views: {
    program: "native_web_views",
    crate: "codepuppy-platform",
    seconds: 60,
    checks: [
      "a_wallet_is_signed_in_stays_at_its_origin_and_leaves_nothing",
      "a_preview_is_drawn_without_script_or_network",
      "documents_are_drawn_as_they_are_laid_out_and_at_any_size",
      "the_page_that_lays_out_documents_reaches_nothing",
      "recordings_films_and_moving_pictures_are_shown",
      "an_mcp_app_has_its_origins_its_bridge_and_no_storage",
      "a_covered_view_stops_and_a_page_that_ended_comes_back",
    ],
  },
} as const satisfies Record<string, { program: string; crate?: string; seconds: number; together?: boolean; checks: readonly string[] }>
export type SuiteName = keyof typeof SUITES

export type Outcome = "ok" | "red" | "not run"
export interface Result {
  outcome: Outcome
  why?: string
  seconds?: number
  at?: string
}
/** `suite/check` */
export type Results = Record<string, Result>

/** The computer as `outside` tells it: for how many seconds nothing touched it, and for how many the run itself did not. */
export interface State {
  locked: boolean
  dark: boolean
  idle: number
  own: number
}

/** What stands in the way of a window now. A touch right after one of the run is taken for that; the next one is not. */
export function hindrance({ locked, dark, idle, own }: State) {
  if (locked) return "the screen is locked"
  if (dark) return "the screen is dark"
  if (idle < QUIET_SECONDS && idle + 0.5 < own) return `somebody touched the computer ${Math.round(idle)} seconds ago`
}

/** How a program ended: with a code, or ended from here because it took too long or because somebody was there. */
export interface Ending {
  code: number | null
  late?: boolean
  gone?: string
}

/** What came of each of `checks`, which a program played in this order, from what it `said`. Where it stopped is where it failed. */
export function told(checks: readonly string[], said: string, { code, late, gone }: Ending): Record<string, Result> {
  const lines = said.split("\n")
  const panic = lines.findIndex((line) => / panicked at /.test(line))
  const fault = panic < 0 ? undefined : lines.slice(panic + 1, panic + 3).join(" ").trim().slice(0, 300)
  let stopped = false
  return Object.fromEntries(checks.map((check): [string, Result] => {
    const line = lines.find((line) => line.startsWith(`test ${check} ... `))?.slice(`test ${check} ... `.length)
    // A walk says of each step that it is taken, so a fault after it is another one's.
    const isLast = checks.length === 1
    if (line && /^ok\b/.test(line) && !(isLast && code !== 0 && !gone)) return [check, { outcome: "ok" }]
    if (gone) return [check, { outcome: "not run", why: gone }]
    if (line?.startsWith("ignored")) return [check, { outcome: "not run", why: line.replace(/^ignored,?\s*/, "") || "the program left it out" }]
    if (stopped) return [check, { outcome: "not run", why: "a step before it is red" }]
    stopped = true
    if (late) return [check, { outcome: "red", why: "it was not over in time" }]
    return [check, { outcome: "red", why: fault ?? `the program ended with ${code} and says no more` }]
  }))
}

/** A step of a walk has the seconds of the whole. */
const lineOf = (name: string, { outcome, why, seconds }: Result) =>
  [outcome.padEnd(7), name, ...(seconds === undefined ? [] : [`${seconds} s`]), ...(why ? [why] : [])].join("  ")

export const summary = (results: Results, asked: string[]) => {
  const count = (outcome: Outcome) => asked.filter((name) => (results[name]?.outcome ?? "not run") === outcome).length
  const [ok, red, missing] = [count("ok"), count("red"), count("not run")]
  return { text: `${ok} ok, ${red} red, ${missing} not run of ${asked.length}`, code: red > 0 ? 1 : missing > 0 ? 2 : 0 }
}

/** What tells the state of the computer: `outside`, or what a test puts in its place. */
export interface Eyes {
  /** The state now, or why it cannot be told. */
  look(hand: string): State
  /** Calls `gone` once somebody touches the computer or its screen is no longer to be seen, but not for what `hand` says the run did. `id` is
   * the program that watches: it names the folder of the run and is none of what the run leaves. */
  watch(hand: string, gone: (why: string) => void): { id?: number; end(): void }
}

const GONE: Record<string, string> = {
  touched: "somebody touched the computer",
  locked: "the screen was locked",
  dark: "the screen went dark",
}

export function eyes(outside: string): Eyes {
  return {
    look(hand) {
      const said = execFileSync(outside, [hand], { input: '{"do":"may"}\n', encoding: "utf8" })
      return JSON.parse(said.split("\n", 1)[0]!).said
    },
    watch(hand, gone) {
      const program = spawn(outside, ["watch", hand], { stdio: ["ignore", "pipe", "ignore"] })
      let [text, over] = ["", false]
      const ends = (why: string) => {
        if (!over) gone(why)
        over = true
      }
      program.stdout.on("data", (part) => {
        text += part
        const why = text.split("\n").find((line) => line in GONE)
        if (why) ends(GONE[why]!)
      })
      // Nobody watches any more: that is no moment for a window. It ends by itself too, once it has told why.
      program.on("exit", () => ends("nothing tells any more whether somebody is there"))
      return { id: program.pid, end: () => ((over = true), program.kill("SIGKILL"), undefined) }
    },
  }
}

export interface Play {
  suites: { name: SuiteName; checks: string[] }[]
  /** Where the program of a suite is. */
  programOf(name: SuiteName): string
  environment: Record<string, string>
  folder: string
  /** For what the programs say. */
  logs: string
  eyes: Eyes
  unseen: boolean
  say(line: string): void
  /** Hears of each result as soon as there is one. */
  keep(name: string, result: Result): void
  now?: () => Date
}

/** Ends everything of a run that is still there, but not the program `watching`: the group of its program, and what the system started for it out of `folder`. */
async function clear(group: number | undefined, folder: string, watching: number | undefined) {
  const signal = (name: NodeJS.Signals) => {
    if (group) {
      try {
        process.kill(-group, name)
      } catch {}
    }
    const rows = execFileSync("/bin/ps", ["-axwwo", "pid=,command="], { encoding: "utf8", maxBuffer: 1 << 26 }).split("\n")
    // By the folder of this run alone, which no other program knows.
    const ours = rows.filter((row) => row.includes(`${folder}/`)).map((row) => Number.parseInt(row, 10)).filter((id) => id !== process.pid && id !== watching)
    for (const id of ours) {
      try {
        process.kill(id, name)
      } catch {}
    }
    return ours.length
  }
  // The clipboard goes back meanwhile, and applications close their windows.
  for (let waited = 0; waited < 3_000 && signal("SIGTERM") > 0; waited += 200) await Bun.sleep(200)
  for (let waited = 0; waited < 3_000 && signal("SIGKILL") > 0; waited += 100) await Bun.sleep(100)
}

/** Plays the checks, one program after the other. After somebody touched the computer nothing begins any more. */
export async function play({ suites, programOf, environment, folder, logs, eyes, unseen, say, keep, now = () => new Date() }: Play) {
  const hand = join(folder, "own-hand")
  let gone = unseen ? undefined : hindrance(eyes.look(hand))
  let stop: (() => void) | undefined
  const ends = (why: string) => ((gone ??= why), stop?.())
  const watching = unseen || gone ? undefined : eyes.watch(hand, ends)
  // Whoever ends the run gets all of this as well: the windows closed, the clipboard back and the folder gone.
  const leaves = () => ends("the run was ended")
  process.once("SIGINT", leaves)
  process.once("SIGTERM", leaves)
  const began = Date.now()
  try {
    for (const { name, checks } of suites) {
      const suite = SUITES[name]
      const runs = "together" in suite && suite.together ? [checks] : checks.map((check) => [check])
      for (const together of runs) {
        const report = (check: string, result: Result) => {
          say(lineOf(`${name}/${check}`, result))
          keep(`${name}/${check}`, { ...result, at: now().toISOString() })
        }
        // Asked again right before a window opens, beside the watch.
        if (!gone && !unseen) gone = hindrance(eyes.look(hand))
        if (gone) {
          for (const check of together) report(check, { outcome: "not run", why: gone })
          continue
        }
        const started = Date.now()
        const file = join(logs, `${name}-${together.length > 1 ? "walk" : together[0]}.log`)
        const out = openSync(file, "w")
        const words = "together" in suite && suite.together ? [] : [...together]
        const program = spawn(programOf(name), [...words, "--nocapture"], {
          cwd: folder,
          env: { ...environment, CODEPUPPY_ON_SCREEN_HAND: hand },
          stdio: ["ignore", out, out],
          detached: true,
        })
        let late = false
        const ended = new Promise<void>((done) => {
          const limit = setTimeout(() => ((late = true), done()), suite.seconds * 1_000)
          stop = done
          program.on("error", () => (clearTimeout(limit), done()))
          program.on("exit", () => (clearTimeout(limit), done()))
        })
        await ended
        const code = program.exitCode
        stop = undefined
        await clear(program.pid, folder, watching?.id)
        closeSync(out)
        const seconds = Math.round((Date.now() - started) / 100) / 10
        const said = readFileSync(file, "utf8")
        for (const [check, result] of Object.entries(told(together, said, { code, late, gone }))) {
          const counts = !unseen || result.outcome !== "ok"
          report(check, { ...(counts ? result : { outcome: "not run", why: "without a fault, but on no screen" }), seconds })
        }
      }
    }
  } finally {
    watching?.end()
    process.removeListener("SIGINT", leaves)
    process.removeListener("SIGTERM", leaves)
  }
  return Math.round((Date.now() - began) / 1_000)
}

interface Prepared {
  bundleSha256: string
  /** Of the tests: they may be newer than what the candidate was built from. */
  testsCommit: string
  app: string
  programs: Record<string, { path: string; sha256: string }>
}

/** Builds the programs of `names` and takes the candidate out of its archive, into `evidence`. */
async function prepare(bundle: string, evidence: string, names: SuiteName[], unseen: boolean) {
  const opened = openCandidate(bundle)
  const { candidate } = opened
  const foreign = sourceProblems(candidate)
  // The programs are the desktop of the candidate only when they are built from what that was.
  if (foreign.length > 0 && !unseen) throw new Error(foreign.join("\n"))
  if (foreign.length > 0) console.log(`the programs are not of the source of the candidate, which counts for nothing: ${foreign.length} files`)
  const built: [SuiteName, string, string][] = []
  for (const name of names) {
    const { program, crate } = { crate: undefined, ...SUITES[name] }
    built.push([name, program, await buildReleaseTest(program, candidate.channel, candidate.buildId, crate)])
  }
  // What was prepared before stays until all of it is built.
  const folder = join(evidence, "prepared")
  rmSync(folder, { recursive: true, force: true })
  const app = unpack(opened, join(folder, "Applications"))
  const programs: Prepared["programs"] = Object.fromEntries(built.map(([name, program, made]) => [name, place(made, join(folder, program))]))
  const outside = join(folder, "outside")
  const source = join(repository, "codepuppy-desktop/tests/support/outside.m")
  execFileSync("/usr/bin/clang", ["-fobjc-arc", "-O1", "-Wall", "-Werror", "-framework", "AppKit", "-framework", "ApplicationServices", "-framework", "IOKit", "-o", outside, source])
  const testsCommit = execFileSync("git", ["rev-parse", "HEAD"], { cwd: repository, encoding: "utf8" }).trim()
  const prepared: Prepared = { bundleSha256: candidate.bundleSha256, testsCommit, app, programs }
  const facts = { ...prepared, candidate: { ...candidate, ...madeFrom(candidate) }, machine: machineFacts() }
  writeFileSync(join(folder, PREPARED_FILE), `${JSON.stringify(facts, null, 2)}\n`)
  return prepared
}

async function main() {
  const { values } = parseArgs({
    options: {
      bundle: { type: "string" },
      evidence: { type: "string" },
      prepare: { type: "boolean", default: false },
      again: { type: "boolean", default: false },
      unseen: { type: "boolean", default: false },
      wait: { type: "string", default: "0" },
      only: { type: "string" },
      test: { type: "string" },
    },
  })
  if (!values.bundle || !values.evidence) throw new Error("--bundle names the application to check, and --evidence the folder for what is found")
  if (values.only && !Object.hasOwn(SUITES, values.only)) throw new Error(`--only is one of ${Object.keys(SUITES).join(", ")}`)
  const evidence = resolve(values.evidence)
  const names = (values.only ? [values.only] : Object.keys(SUITES)) as SuiteName[]
  if (values.prepare) {
    await prepare(values.bundle, evidence, names, values.unseen)
    console.log(`prepared: ${names.join(", ")}. The run needs a lit screen nobody touches`)
    return 0
  }

  const place = join(evidence, "prepared", PREPARED_FILE)
  if (!existsSync(place)) throw new Error("nothing is prepared; run it with --prepare first, which needs no screen")
  const prepared = JSON.parse(readFileSync(place, "utf8")) as Prepared
  const { bundleSha256 } = JSON.parse(readFileSync(join(dirname(resolve(values.bundle)), "candidate.json"), "utf8"))
  if (bundleSha256 !== prepared.bundleSha256) throw new Error("another candidate was prepared than the one that is named")
  const unprepared = names.filter((name) => !prepared.programs[name])
  if (unprepared.length > 0) throw new Error(`${unprepared.join(", ")}: not prepared`)

  const file = join(evidence, values.unseen ? "unseen.json" : RESULTS_FILE)
  // What passed counts for the same programs and the same application.
  const of = { bundleSha256, programs: Object.fromEntries(Object.entries(prepared.programs).map(([name, { sha256 }]) => [name, sha256])) }
  const before = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : undefined
  const isKept = (name: string) => {
    const suite = name.split("/", 1)[0]!
    return before?.of.bundleSha256 === bundleSha256 && before.of.programs[suite] === of.programs[suite]
  }
  const results: Results = Object.fromEntries(Object.entries((before?.results ?? {}) as Results).filter(([name]) => isKept(name)))
  const asked = names.flatMap((name) => SUITES[name].checks.filter((check) => !values.test || check === values.test).map((check) => `${name}/${check}`))
  if (asked.length === 0) throw new Error(`no check is named ${values.test}`)
  const isDone = (name: string) => !values.again && results[name]?.outcome === "ok"
  const suites = names.flatMap((name) => {
    const own = asked.filter((one) => one.startsWith(`${name}/`))
    const left = own.filter((one) => !isDone(one)).map((one) => one.slice(name.length + 1))
    if (left.length === 0) return []
    // A walk is taken from its beginning.
    return [{ name, checks: "together" in SUITES[name] ? [...SUITES[name].checks] : left }]
  })
  for (const name of asked.filter(isDone)) console.log(lineOf(name, { outcome: "ok", why: `since ${results[name]!.at}` }))

  const [logs, pictures] = ["logs", "pictures"].map((name) => join(evidence, values.unseen ? `unseen-${name}` : name)) as [string, string]
  for (const folder of [logs, pictures]) mkdirSync(folder, { recursive: true })
  // A socket has a path of 104 letters at most, so this one is short.
  const folder = mkdtempSync(join(tmpdir(), "os-"))
  const home = join(folder, "home")
  mkdirSync(home)
  const environment = {
    ...homeVariables(home),
    TMPDIR: folder,
    PATH: `${dirname(process.execPath)}:/usr/bin:/bin:/usr/sbin:/sbin`,
    LANG: "zh_CN.UTF-8",
    CODEPUPPY_CANDIDATE_APP: prepared.app,
    CODEPUPPY_ON_SCREEN_PICTURES: pictures,
    ...(values.unseen ? { CODEPUPPY_WINDOW_UNSEEN: "1" } : { CODEPUPPY_WINDOW_ON_SCREEN: "1" }),
  }
  const looks = eyes(join(evidence, "prepared", "outside"))
  const until = Date.now() + Number(values.wait) * 60_000
  while (!values.unseen && hindrance(looks.look(join(folder, "own-hand"))) && Date.now() < until) await Bun.sleep(2_000)
  try {
    const seconds = await play({
      suites,
      programOf: (name) => prepared.programs[name]!.path,
      environment,
      folder,
      logs,
      eyes: looks,
      unseen: values.unseen,
      say: (line) => console.log(line),
      keep: (name, result) => {
        // What an earlier run saw stays when this one could not begin.
        if (result.seconds !== undefined || !results[name]) results[name] = result
        writeFileSync(file, `${JSON.stringify({ of, testsCommit: prepared.testsCommit, results }, null, 2)}\n`)
      },
    })
    const { text, code } = summary(results, asked)
    console.log(`${text}, in ${seconds} s${values.unseen ? ", on no screen: this counts for nothing" : ""}: ${file}`)
    return code
  } finally {
    // The system is not to know an application that is gone. It has nothing to forget about one it never heard of, and says so with an error.
    for (const app of new Bun.Glob("**/*.app").scanSync({ cwd: folder, onlyFiles: false })) spawnSync(REGISTER, ["-u", join(folder, app)], { stdio: "ignore" })
    rmSync(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) process.exit(await main())
