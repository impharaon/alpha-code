// How a case that held is told from one that has another name, was left out or failed, over what the two runners printed. Both samples are
// their own words: a test program built by rustc 1.100.1, and `bun test --reporter=junit` of bun 1.4.4, each over a file with one case of
// every kind. `scripts/native-architecture/gates.fast.test.ts` runs this; `verify-cases.ts` runs the cases themselves.
import { expect, test } from "bun:test"
import { redByDesign } from "../../packages/ext/src/policy/session-grant-upstream-reds.cases"
import { selectCases, endedBy, fullName, redWithoutReason, saidByBun, saidByRust, targetOf } from "./verify-cases"

const LISTED = ["holds", "inner::tests::goes_wrong", "inner::tests::has_to_panic", "inner::tests::holds", "inner::tests::left_out"]
const RUST = `
running 5 tests
test inner::tests::left_out ... ignored, needs a screen
test inner::tests::holds ... ok
test inner::tests::left_out_without_a_word ... ignored
test inner::tests::goes_wrong ... FAILED
test inner::tests::has_to_panic - should panic ... ok

failures:

---- inner::tests::goes_wrong stdout ----
test inner::tests::goes_wrong ... ok

thread 'inner::tests::goes_wrong' (47208391) panicked at sample.rs:12:77:
no


failures:
    inner::tests::goes_wrong

test result: FAILED. 2 passed; 1 failed; 2 ignored; 0 measured; 1 filtered out; finished in 0.00s
`
const BUN = `<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="bun test" tests="6" assertions="4" failures="1" skipped="2" time="0.004494">
  <testsuite name="sample.test.ts" file="sample.test.ts" tests="6" assertions="4" failures="1" skipped="2" time="0.000724" hostname="here">
    <testsuite name="a group &amp; more" file="sample.test.ts" line="2" tests="4" assertions="2" failures="1" skipped="2" time="0" hostname="here">
      <testcase name="runs &quot;quoted&quot; &lt;tags&gt;" classname="a group &amp; more" time="0.000011" file="sample.test.ts" line="3" assertions="1" />
      <testcase name="left out" classname="a group &amp; more" time="0" file="sample.test.ts" line="4" assertions="0">
        <skipped />
      </testcase>
      <testcase name="not written" classname="a group &amp; more" time="0" file="sample.test.ts" line="5" assertions="0">
        <skipped message="TODO" />
      </testcase>
      <testcase name="goes wrong" classname="a group &amp; more" time="0.00008" file="sample.test.ts" line="6" assertions="1">
        <failure type="AssertionError" message="expect(received).toBe(expected)&#10;&#10;Expected: 2&#10;Received: 1&#10;">AssertionError: expect(received).toBe(expected)&#10;&#10;Expected: 2&#10;Received: 1&#10;&#10;</failure>
      </testcase>
    </testsuite>
    <testcase name="for each %s" classname="" time="0.00001" file="sample.test.ts" line="8" assertions="1" />
    <testcase name="for each %s" classname="" time="0.000005" file="sample.test.ts" line="8" assertions="1" />
  </testsuite>
</testsuites>
`

test("a Rust case is the one of its own module, and none where it has another name", () => {
  expect(fullName(LISTED, "inner", "holds")).toBe("inner::tests::holds")
  expect(fullName(LISTED, "inner", "held")).toBeUndefined()
  expect(fullName(LISTED, "other", "holds")).toBeUndefined()
  expect(fullName(["holds", "left_out"], "", "holds")).toBe("holds")
  // Two of a name in one file: nobody knows which is meant.
  expect(fullName(LISTED, "", "holds")).toBeUndefined()
})

test("a Rust case became what its program said first, whatever a case printed", () => {
  const said = saidByRust(RUST)
  expect(said.get("inner::tests::holds")).toBe("ok")
  expect(said.get("inner::tests::has_to_panic")).toBe("ok")
  expect(said.get("inner::tests::goes_wrong")).toBe("FAILED")
  expect(said.get("inner::tests::left_out")).toBe("ignored")
  expect(said.get("inner::tests::left_out_without_a_word")).toBe("ignored")
  expect(said.get("inner::tests::held")).toBeUndefined()
  expect(said.size).toBe(5)
})

test("a TypeScript case became what the report says of all it stands for", () => {
  expect(saidByBun(BUN, 'runs "quoted" <tags>')).toBe("ok")
  expect(saidByBun(BUN, "for each %s")).toBe("ok")
  expect(saidByBun(BUN, "left out")).toBe("skipped")
  expect(saidByBun(BUN, "not written")).toBe("skipped")
  expect(saidByBun(BUN, "goes wrong")).toBe("FAILED")
  // A group stands for the cases in it, and one of them failed.
  expect(saidByBun(BUN, "a group & more")).toBe("FAILED")
  expect(saidByBun(BUN.replace('classname="a group &amp; more" time="0.00008"', 'classname="different" time="0.00008"'), "a group & more")).toBe("skipped")
  // The file it is in and what it failed with are no titles, and neither is an empty report.
  for (const [report, name] of [[BUN, "ran under this name"], [BUN, "sample.test"], [BUN, "Expected: 2"], ["", "left out"]] as const) expect(saidByBun(report, name)).toBe("never ran")
})

test("a Rust source is in the program of its own name or in that of its library", () => {
  const target = (kind: string, name: string, path: string) => ({ kind: [kind], name, src_path: `/work/${path}` })
  const metadata = { packages: [
    { name: "desktop", targets: [target("lib", "desktop", "apps/desktop/src/lib.rs"), target("bin", "Desktop", "apps/desktop/src/main.rs"), target("test", "shell", "apps/desktop/../../tests/scenarios/shell.rs")] },
    { name: "engine", targets: [target("lib", "engine", "crates/engine/src/lib.rs")] },
  ] }
  expect(targetOf(metadata, "/work", "tests/scenarios/shell.rs")).toEqual({ package: "desktop", chosen: ["--test", "shell"], module: "" })
  expect(targetOf(metadata, "/work", "apps/desktop/src/application/input.rs")).toEqual({ package: "desktop", chosen: ["--lib"], module: "application::input" })
  expect(targetOf(metadata, "/work", "crates/engine/src/sse/mod.rs")).toEqual({ package: "engine", chosen: ["--lib"], module: "sse" })
  expect(targetOf(metadata, "/work", "crates/engine/src/lib.rs")).toEqual({ package: "engine", chosen: ["--lib"], module: "" })
  expect(targetOf(metadata, "/work", "tests/scenarios/another.rs")).toBeUndefined()
})

// What `scripts/bun-test-floor.sh` prints last, of a file that ran to its end and of one whose runner a signal ended.
const ENDED = `scripts/bun-test-floor.sh: line 117: 94082 Trace/BPT trap: 5       bun test --timeout "$CODEPUPPY_TEST_TIMEOUT_MS" "$@"
── bun exit=133 · 实际通过 0 条 · 下界 1 · (packages/ext: ./src/plugin-host.test.ts)
::error::packages/ext ./src/plugin-host.test.ts —— 测试失败
`
const RED = `
 3 pass
 2 skip
 1 fail
 2 expect() calls
Ran 6 tests across 1 file. [44.00ms]
── bun exit=1 · 实际通过 3 条 · 下界 1 · (packages/core: ./sample.test.ts)
::error::packages/core ./sample.test.ts —— 测试失败
`
test("a signal that ended the runner is told from a file with a case that failed", () => {
  expect(endedBy(ENDED)).toBe("SIGTRAP")
  expect(endedBy(ENDED.replace("exit=133", "exit=139"))).toBe("SIGSEGV")
  expect(endedBy(RED)).toBeUndefined()
  // What a case printed of a runner of its own comes before.
  expect(endedBy(ENDED + RED)).toBeUndefined()
  expect(endedBy("")).toBeUndefined()
})

test("a file holds without the cases that are red by design, and with nothing else that failed", () => {
  expect(redWithoutReason(RED, BUN, ["goes wrong"])).toEqual([])
  expect(redWithoutReason(RED, BUN, ["another"])).toEqual(["goes wrong"])
  expect(redWithoutReason(` 0 pass\n 9 fail\n${RED}`, BUN, ["goes wrong"])).toEqual([])
  expect(redWithoutReason(RED.replace(" 1 fail\n", " 1 fail\n 1 error\n"), BUN, ["goes wrong"])).toEqual(["1 errors outside of a case"])
  expect(redWithoutReason(RED.replace(" 1 fail\n", " 2 fail\n"), BUN, ["goes wrong"])).toEqual(["2 failures, of which the report has 1"])
  expect(redWithoutReason("", "", ["goes wrong"])).toEqual(["nothing says why"])
})

test("the cases of OpenCode that are red by design have the decision that takes their place", () => {
  const known = redByDesign("packages/core/test/tool-shell.test.ts")
  expect(known.map(({ decision, cases }) => [decision, cases.length])).toEqual([["engine-db-records-not-honoured", 9], ["permission-session-grant", 1]])
  expect(redByDesign("packages/ext/src/plugin-host.test.ts")).toEqual([])
})

test("zero selections fail before launching the runner", () => {
  expect(()=>selectCases(["one.rs::case"],["other"])).toThrow()
  expect(selectCases(["one.rs::case"],["one"])).toEqual(["one.rs::case"])
})
