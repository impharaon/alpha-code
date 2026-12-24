// How a case that held is told from one that has another name, was left out or failed, over what the two runners printed. Both samples are
// their own words: a test program built by rustc 1.100.1, and `bun test --reporter=junit` of bun 1.4.4, each over a file with one case of
// every kind. `scripts/native-architecture/gates.fast.test.ts` runs this; `verify-cases.ts` runs the cases themselves.
import { expect, test } from "bun:test"
import { fullName, saidByBun, saidByRust, targetOf } from "./verify-cases"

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
