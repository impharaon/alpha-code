// `verify-on-screen.ts` without a screen: when it begins, when it stops and what it says then. The programs are played by shell scripts,
// and whether somebody is there is told by the test. What it does with a clipboard is done to one of the test's own.
import { afterEach, expect, test } from "bun:test"
import { execFileSync, spawn } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { QUIET_SECONDS, SUITES, eyes, hindrance, play, summary, told, type Eyes, type Result, type State, type SuiteName } from "./verify-on-screen"

const onMac = test.if(process.platform === "darwin")
const folders: string[] = []
afterEach(() => {
  for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true })
})

const QUIET: State = { locked: false, dark: false, idle: 3_600, own: 1e9 }

/** Eyes that see `states` one after the other, the last one for good, and what the watch is told by hand. */
function seen(...states: State[]) {
  let gone: (why: string) => void = () => {}
  const watched = { begun: 0, ended: 0 }
  const looks: Eyes = {
    look: () => (states.length > 1 ? states.shift()! : states[0]!),
    watch: (_, told) => ((gone = told), watched.begun++, { end: () => void watched.ended++ }),
  }
  return { eyes: looks, watched, touch: () => gone("somebody touched the computer") }
}

/** Plays `suites` with `script` in the place of each program. */
async function played(script: string, looks: Eyes, suites: { name: SuiteName; checks: string[] }[], unseen = false) {
  const folder = mkdtempSync(join(tmpdir(), "os-"))
  folders.push(folder)
  const logs = join(folder, "logs")
  mkdirSync(logs)
  const program = join(folder, "program.sh")
  writeFileSync(program, `#!/bin/sh\n${script.replaceAll("$FOLDER", folder)}\n`, { mode: 0o755 })
  const results: Record<string, Result> = {}
  const lines: string[] = []
  const run = play({
    suites, programOf: () => program, environment: { PATH: "/usr/bin:/bin" }, folder, logs, eyes: looks, unseen,
    say: (line) => lines.push(line),
    keep: (name, result) => (results[name] = result),
  })
  return { folder, results, lines, run }
}

const [first, second] = SUITES.use.checks
const two = [{ name: "use" as const, checks: [first, second] }]
const RUNS = `echo "$1" >> "$FOLDER/started"; echo "test $1 ... ok"`

test("a run begins only on a lit screen that is not locked and that nobody has touched for a minute", async () => {
  expect(hindrance(QUIET)).toBeUndefined()
  expect(hindrance({ ...QUIET, idle: QUIET_SECONDS })).toBeUndefined()
  // What the run did itself is nobody's touch, and whatever came after it is.
  expect(hindrance({ ...QUIET, idle: 3, own: 3 })).toBeUndefined()
  expect(hindrance({ ...QUIET, idle: 3, own: 20 })).toBe("somebody touched the computer 3 seconds ago")
  const states = [
    [{ ...QUIET, locked: true }, "the screen is locked"],
    [{ ...QUIET, dark: true }, "the screen is dark"],
    [{ ...QUIET, idle: 12 }, "somebody touched the computer 12 seconds ago"],
  ] as const
  for (const [state, why] of states) {
    const { eyes, watched } = seen(state)
    const { folder, results, lines, run } = await played(RUNS, eyes, two)
    await run
    expect(existsSync(join(folder, "started")), why).toBe(false)
    expect(watched.begun, why).toBe(0)
    expect(results[`use/${first}`]).toMatchObject({ outcome: "not run", why })
    expect(lines).toEqual([first, second].map((check) => `not run  use/${check}  ${why}`))
    expect(summary(results, Object.keys(results))).toEqual({ text: "0 ok, 0 red, 2 not run of 2", code: 2 })
  }
})

test("it looks again right before each check, and begins none on a screen that was locked meanwhile", async () => {
  const { eyes, watched } = seen(QUIET, QUIET, { ...QUIET, locked: true })
  const { folder, results, run } = await played(RUNS, eyes, two)
  await run
  expect(readFileSync(join(folder, "started"), "utf8")).toBe(`${first}\n`)
  expect(results[`use/${first}`]).toMatchObject({ outcome: "ok" })
  expect(results[`use/${second}`]).toMatchObject({ outcome: "not run", why: "the screen is locked" })
  expect(watched).toEqual({ begun: 1, ended: 1 })
})

test("beside whoever works here it asks for no moment, and nothing it finds counts", async () => {
  const { eyes, watched } = seen({ ...QUIET, idle: 0 })
  const view = SUITES.views.checks[1]
  const { folder, results, run } = await played(RUNS, eyes, [{ name: "views", checks: [view] }], true)
  await run
  expect(watched.begun).toBe(0)
  expect(readFileSync(join(folder, "started"), "utf8")).toBe(`${view}\n`)
  expect(results[`views/${view}`]!.outcome).toBe("not run")
})

test("when somebody touches the computer it ends at once, with all it started, and begins nothing more", async () => {
  const { eyes, touch } = seen(QUIET)
  // It puts back what it took when it is told to end, as the helper does with the clipboard. An application the system started for it is
  // none of its own processes, and this one is in no hurry.
  const application = `use POSIX; POSIX::setsid(); $SIG{TERM} = "IGNORE"; open(F, ">", $ARGV[0]); print F $$; close(F); sleep(1) while 1`
  const script = `trap 'echo back > "$FOLDER/given-back"; exit 0' TERM
perl -e '${application}' "$FOLDER/child" &
echo "$1" >> "$FOLDER/started"
while :; do sleep 0.1; done`
  const { folder, results, run } = await played(script, eyes, two)
  while (!existsSync(join(folder, "child")) || !readFileSync(join(folder, "child"), "utf8")) await Bun.sleep(20)
  touch()
  await run
  expect(readFileSync(join(folder, "given-back"), "utf8")).toBe("back\n")
  expect(readFileSync(join(folder, "started"), "utf8")).toBe(`${first}\n`)
  const child = Number(readFileSync(join(folder, "child"), "utf8"))
  expect(() => process.kill(child, 0), "what the program started is still there").toThrow()
  for (const check of [first, second]) expect(results[`use/${check}`]).toMatchObject({ outcome: "not run", why: "somebody touched the computer" })
}, 15_000)

test("the program that watches goes on when what a check left is ended", async () => {
  const folder = mkdtempSync(join(tmpdir(), "eyes-"))
  folders.push(folder)
  const outside = join(folder, "outside.sh")
  // Like the real one it is told the folder of the run, and tells nothing while nobody is there.
  writeFileSync(outside, `#!/bin/sh\nwhile [ "$1" = watch ]; do sleep 1; done\necho '${JSON.stringify({ said: QUIET })}'\n`, { mode: 0o755 })
  const { folder: own, results, run } = await played(RUNS, eyes(outside), two)
  await run
  expect(results).toMatchObject({ [`use/${first}`]: { outcome: "ok" }, [`use/${second}`]: { outcome: "ok" } })
  expect(readFileSync(join(own, "started"), "utf8")).toBe(`${first}\n${second}\n`)
})

test("a program is told on ok only when it ended well, and a red step leaves those after it for another run", () => {
  const steps = ["login", "choose", "send"]
  const panic = "thread 'main' panicked at tests/walk.rs:7:5:\nthe chosen model did not happen\nnote: run with"
  expect(told(["a"], "test a ... ok (12 ms)", { code: 0 })).toEqual({ a: { outcome: "ok" } })
  expect(told(["a"], "test a ... ok", { code: 101 }).a!.outcome).toBe("red")
  expect(told(["a"], "", { code: 0 })).toEqual({ a: { outcome: "red", why: "the program ended with 0 and says no more" } })
  expect(told(["a"], "test a ... ignored, used without a fault, but on no screen", { code: 0 }))
    .toEqual({ a: { outcome: "not run", why: "used without a fault, but on no screen" } })
  expect(told(steps, `test login ... ok\n${panic}\ntest choose ... FAILED\ntest send ... not reached`, { code: 101 })).toEqual({
    login: { outcome: "ok" },
    choose: { outcome: "red", why: "the chosen model did not happen note: run with" },
    send: { outcome: "not run", why: "a step before it is red" },
  })
  expect(told(steps, "test login ... ok\n", { code: null, late: true })).toEqual({
    login: { outcome: "ok" },
    choose: { outcome: "red", why: "it was not over in time" },
    send: { outcome: "not run", why: "a step before it is red" },
  })
  // What failed while somebody was there may have failed for that.
  expect(told(steps, `test login ... ok\n${panic}\ntest choose ... FAILED`, { code: 101, gone: "the screen was locked" }))
    .toMatchObject({ login: { outcome: "ok" }, choose: { outcome: "not run", why: "the screen was locked" }, send: { outcome: "not run" } })
})

test("it ends well only when every check ran and passed", () => {
  const [ok, red, not]: Result[] = [{ outcome: "ok" }, { outcome: "red" }, { outcome: "not run" }]
  expect(summary({ a: ok!, b: ok! }, ["a", "b"]).code).toBe(0)
  expect(summary({ a: ok! }, ["a", "b"])).toEqual({ text: "1 ok, 0 red, 1 not run of 2", code: 2 })
  expect(summary({ a: ok!, b: not!, c: red! }, ["a", "b", "c"]).code).toBe(1)
})

test("every check it names is one of the program it names, and the walk knows no other step", () => {
  const tests = join(import.meta.dir, "../../codepuppy-desktop/tests")
  const sources = ["scenarios", "integration"].flatMap((folder) => readdirSync(join(tests, folder)).map((file) => join(tests, folder, file)))
  for (const { program, checks } of Object.values(SUITES)) {
    const source = readFileSync(sources.find((file) => file.endsWith(`/${program}.rs`))!, "utf8")
    for (const check of checks) expect(source.includes(`"${check}"`) || source.includes(`fn ${check}(`), `${program} has no ${check}`).toBe(true)
  }
  const walk = readFileSync(join(tests, "scenarios", "on_screen_packaged.rs"), "utf8")
  const steps = [...walk.matchAll(/^const [A-Z]+: &str = "(\w+)";$/gm)].map((found) => found[1]!).slice(0, SUITES.packaged.checks.length)
  expect(steps).toEqual([...SUITES.packaged.checks])
})

/** The helper beside the application, built as a run builds it. */
function helper() {
  const folder = mkdtempSync(join(tmpdir(), "os-"))
  folders.push(folder)
  const program = join(folder, "outside")
  const source = join(import.meta.dir, "../../codepuppy-desktop/tests/support/outside.m")
  execFileSync("/usr/bin/clang", ["-fobjc-arc", "-O1", "-Wall", "-Werror", "-framework", "AppKit", "-framework", "ApplicationServices", "-framework", "IOKit", "-o", program, source])
  return { folder, program }
}

onMac("whoever ends the helper gets the clipboard back whole, and what somebody else put there stays", async () => {
  const { folder, program } = helper()
  // A clipboard of this test, which no other program knows. It is read and written by another program than the helper.
  const board = `com.tide.codepuppy.on-screen-check.${crypto.randomUUID()}`
  const script = (line: string) =>
    execFileSync("/usr/bin/osascript", ["-l", "JavaScript", "-e", `ObjC.import("AppKit"); const board = $.NSPasteboard.pasteboardWithName("${board}"); ${line}`], { encoding: "utf8" }).trim()
  const put = (text: string, more = "") => script(`board.clearContents; board.setStringForType("${text}", "public.utf8-plain-text"); ${more} ""`)
  const read = (type = "public.utf8-plain-text") => script(`ObjC.unwrap(board.stringForType("${type}")) ?? "nothing"`)

  const uses = async (signal: NodeJS.Signals | undefined, meanwhile = () => {}) => {
    const runs = spawn(program, [join(folder, "own-hand")], { stdio: ["pipe", "pipe", "inherit"] })
    const lines = runs.stdout.setEncoding("utf8")[Symbol.asyncIterator]()
    const ask = async (what: object) => {
      runs.stdin.write(`${JSON.stringify({ do: "clipboard", ...what })}\n`)
      return JSON.parse((await lines.next()).value)
    }
    expect(await ask({ does: "keep", board })).toEqual({ said: "kept" })
    expect(await ask({ does: "put", type: "public.utf8-plain-text", text: "of the test" })).toEqual({ said: true })
    expect(read()).toBe("of the test")
    meanwhile()
    const ended = new Promise((done) => runs.on("exit", done))
    if (signal) runs.kill(signal)
    else runs.stdin.end()
    await ended
  }
  try {
    // Beside whoever works here it takes neither their clipboard nor their pointer.
    const asks = [{ do: "clipboard", does: "keep" }, { do: "touch", x: 0, y: 0 }, { do: "drag", from: [0, 0], to: [0, 0] }]
    const said = execFileSync(program, [join(folder, "own-hand")], { input: asks.map((ask) => `${JSON.stringify(ask)}\n`).join(""), encoding: "utf8", env: { ...process.env, CODEPUPPY_WINDOW_UNSEEN: "1" } })
    expect(said.trim().split("\n").map((line) => JSON.parse(line).said)).toEqual(["the clipboard belongs to whoever works here", ...Array(2).fill("the pointer belongs to whoever works here")])

    for (const signal of ["SIGTERM", "SIGINT", undefined] as const) {
      put("of the user", `board.setStringForType("<b>of the user</b>", "public.html");`)
      await uses(signal)
      expect([read(), read("public.html")], String(signal)).toEqual(["of the user", "<b>of the user</b>"])
    }
    await uses("SIGTERM", () => put("copied meanwhile"))
    expect(read()).toBe("copied meanwhile")
  } finally {
    script(`board.releaseGlobally; ""`)
  }
}, 60_000)

onMac("the watch says nothing while nobody is there, and ends with whoever listens", async () => {
  const { folder, program } = helper()
  const said: string[] = []
  const looks = eyes(program)
  const { locked, dark, idle, own } = looks.look(join(folder, "own-hand"))
  expect([typeof locked, typeof dark, idle >= 0, own]).toEqual(["boolean", "boolean", true, 1e9])
  const watch = looks.watch(join(folder, "own-hand"), (why) => said.push(why))
  await Bun.sleep(400)
  watch.end()
  // On a computer somebody uses, or that is locked, it says just that.
  expect(said.length).toBeLessThanOrEqual(1)
  for (const why of said) expect(["somebody touched the computer", "the screen was locked", "the screen went dark"]).toContain(why)
}, 30_000)
