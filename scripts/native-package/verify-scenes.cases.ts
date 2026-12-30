// Counterexamples for the four diagnosis faults of `verify-scenes.ts`:
// 1. An ignored test followed by a passing test must not inherit the next line's `ok`.
// 2. An empty test selection must record `invalid` before unpacking, building or starting anything.
// 3. An `installs` program exiting non-zero (e.g. 101) after printing `ok` must record exitCode, signal and stderr and never pass.
// 4. Running two suites one after the other into the same evidence folder must keep both suite receipts intact and referenced by summary.
import { afterEach, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { EVIDENCE_FILE, OUTSIDE, SUMMARY_FILE, diagnoseScenes, testsOf, verdict } from "./verify-scenes"

const scratchFolders: string[] = []
afterEach(() => {
  for (const dir of scratchFolders.splice(0)) rmSync(dir, { recursive: true, force: true })
})

function tempDir(prefix: string) {
  const dir = mkdtempSync(join(tmpdir(), prefix))
  scratchFolders.push(dir)
  return dir
}

function writeProgram(dir: string, name: string, body: string) {
  const file = join(dir, name)
  writeFileSync(file, `#!/bin/sh\n${body}\n`, { mode: 0o755 })
  return file
}

test("an ignored scene before a passing scene ends at the next test line as skipped or environment-blocked", () => {
  const out = [
    "running 3 tests",
    "test scene_a ... ignored",
    "test scene_blocked ... ignored, pyenv is not installed on this machine",
    "test scene_b ... ok",
    "",
    "test result: ok. 1 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.00s",
  ].join("\n")

  expect(verdict("scene_a", out)).toEqual({ status: "skipped" })
  expect(verdict("scene_blocked", out)).toEqual({
    status: "environment-blocked",
    reason: "pyenv is not installed on this machine",
  })
  expect(verdict("scene_b", out)).toEqual({ status: "passed" })
})

test("a selection that finds no test records invalid before anything is unpacked or started", async () => {
  const evidence = tempDir("scenes-empty-")
  let started = 0
  const result = await diagnoseScenes({
    evidence,
    only: "recovery",
    test: "scene_that_does_not_exist",
    machine: { platform: "darwin" },
    candidate: { channel: "dev" },
    testsOfProgram: () => ["existing_scene"],
    prepareApp: async () => {
      started += 1
      return { folder: evidence, app: join(evidence, "Fake.app"), cleanup: () => {} }
    },
    buildProgram: async () => {
      started += 1
      return "/usr/bin/true"
    },
    watchSuite: false,
  })

  expect(started).toBe(0)
  expect(result.status).toBe("invalid")
  const receipt = JSON.parse(readFileSync(join(evidence, result.receipts[0]!.receipt), "utf8"))
  expect(receipt.status).toBe("invalid")
  expect(receipt.expectedChecks).toBe(0)
})

test("an installs program that prints ok and ends with 101 records exitCode, signal and stderr and never passes", async () => {
  const dir = tempDir("scenes-exit101-")
  const evidence = join(dir, "evidence")
  const program = writeProgram(
    dir,
    "fake-installs.sh",
    [
      'printf "test sample_install ... ok\\n"',
      'printf "thread sample_install panicked after printing ok\\n" >&2',
      "exit 101",
    ].join("\n"),
  )
  const logs: string[] = []
  const result = await diagnoseScenes({
    evidence,
    only: "installs",
    machine: { platform: "darwin" },
    candidate: { channel: "dev" },
    testsOfProgram: () => ["sample_install"],
    prepareApp: async () => ({ folder: dir, app: join(dir, "Fake.app"), cleanup: () => {} }),
    buildProgram: async () => program,
    watchSuite: false,
    say: (line) => logs.push(line),
  })

  expect(result.status).toBe("failed")
  const receipt = JSON.parse(readFileSync(join(evidence, result.receipts[0]!.receipt), "utf8"))
  expect(receipt.status).toBe("failed")
  expect(receipt.exitCode).toBe(101)
  expect(receipt.signal).toBeNull()
  expect(receipt.stderr).toContain("thread sample_install panicked after printing ok")
  expect(logs.some((line) => line.includes("diagnosis completed"))).toBe(true)
  expect(logs.some((line) => line.includes("scene diagnosis: failed"))).toBe(true)
})

test("two suites run one after the other keep both receipts unchanged and leave legacy receipts untouched", async () => {
  const dir = tempDir("scenes-two-suites-")
  const evidence = join(dir, "evidence")
  const recoveryBin = writeProgram(
    dir,
    "fake-recovery.sh",
    'printf "running 1 test\\ntest recovery_scene ... ok\\n\\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\\n"',
  )
  const installsBin = writeProgram(
    dir,
    "fake-installs.sh",
    'printf "running 1 test\\ntest install_scene ... ok\\n\\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\\n"',
  )
  const legacyFile = join(evidence, EVIDENCE_FILE)
  const legacyContent = '{"legacy":true}\n'
  mkdirSync(evidence, { recursive: true })
  writeFileSync(legacyFile, legacyContent)

  const first = await diagnoseScenes({
    evidence,
    only: "recovery",
    machine: { platform: "darwin" },
    candidate: { channel: "dev" },
    testsOfProgram: (name) => (name === "packaged_recovery" ? ["recovery_scene"] : ["install_scene"]),
    prepareApp: async () => ({ folder: dir, app: join(dir, "Fake.app"), cleanup: () => {} }),
    buildProgram: async (suite) => (suite === "recovery" ? recoveryBin : installsBin),
    watchSuite: false,
  })
  const firstReceiptPath = join(evidence, first.receipts[0]!.receipt)
  expect(existsSync(firstReceiptPath)).toBe(true)
  const firstReceiptBytes = readFileSync(firstReceiptPath, "utf8")

  const second = await diagnoseScenes({
    evidence,
    only: "installs",
    machine: { platform: "darwin" },
    candidate: { channel: "dev" },
    testsOfProgram: (name) => (name === "packaged_recovery" ? ["recovery_scene"] : ["install_scene"]),
    prepareApp: async () => ({ folder: dir, app: join(dir, "Fake.app"), cleanup: () => {} }),
    buildProgram: async (suite) => (suite === "recovery" ? recoveryBin : installsBin),
    watchSuite: false,
  })
  const secondReceiptPath = join(evidence, second.receipts[0]!.receipt)

  expect(secondReceiptPath).not.toBe(firstReceiptPath)
  expect(existsSync(firstReceiptPath)).toBe(true)
  expect(existsSync(secondReceiptPath)).toBe(true)
  expect(readFileSync(firstReceiptPath, "utf8")).toBe(firstReceiptBytes)
  expect(JSON.parse(firstReceiptBytes).suite).toBe("recovery")
  expect(JSON.parse(readFileSync(secondReceiptPath, "utf8")).suite).toBe("installs")
  expect(readFileSync(legacyFile, "utf8")).toBe(legacyContent)

  const summary = JSON.parse(readFileSync(join(evidence, SUMMARY_FILE), "utf8"))
  const allReceipts = summary.runs.flatMap((run: { receipts: Array<{ receipt: string }> }) => run.receipts.map((r) => r.receipt))
  expect(allReceipts).toEqual([first.receipts[0]!.receipt, second.receipts[0]!.receipt])
})

test("one selected test can only prove its diagnosis and needs the real runner summary", async () => {
  const dir = tempDir("selected-scene-")
  const log: string[] = []
  const run = (trailer: string) => diagnoseScenes({
    evidence: join(dir,"evidence"), only:"installs", test:"selected",
    testsOfProgram: () => ["selected","unselected"], watchSuite:false,
    machine:{platform:"darwin"}, candidate:{channel:"dev"},
    prepareApp: async () => ({ folder:dir, app:join(dir,"Fake.app"), cleanup:()=>{} }),
    buildProgram: async () => writeProgram(dir,"run.sh", "echo 'running 1 test'\necho 'test selected ... ok'\n" + trailer),
    say: line => log.push(line)
  })
  const pass = await run("echo 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out'")
  expect(pass.status).toBe("passed")
  expect(log.join("\n")).not.toContain("(accepted)")
  const bad = await run("")
  expect(bad.status).not.toBe("passed")
})

// Red before: the summary was asked for only where every scene had passed. This run was `partial`, and its one pass counted.
test("a run that was cut is no result, also where one of its scenes was left out", async () => {
  const dir = tempDir("cut-run-")
  const says = ["running 2 tests", "test left_out ... ignored, pyenv is not installed on this machine", "test played ... ok"]
  const play = (...lines: string[]) => diagnoseScenes({
    evidence: join(dir, "evidence"), only: "installs", testsOfProgram: () => ["left_out", "played"], watchSuite: false,
    machine: { platform: "darwin" }, candidate: { channel: "dev" },
    prepareApp: async () => ({ folder: dir, app: join(dir, "Fake.app"), cleanup: () => {} }),
    buildProgram: async () => writeProgram(dir, "cut.sh", lines.map((line) => `echo '${line}'`).join("\n")),
    say: () => {},
  })
  expect((await play(...says)).status).toBe("invalid")
  expect((await play(...says, "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out")).status).toBe("partial")
})

test("a scene that asks somebody outside is played only when it is told whom, and hears it then", async () => {
  const dir = tempDir("scenes-outside-")
  const evidence = join(dir, "evidence")
  const [[outside, variable]] = Object.entries(OUTSIDE) as [[string, string]]
  expect(testsOf("packaged_models")).toContain(outside)
  let built = 0
  const play = async (given: Record<string, string>, test?: string) => {
    const says = [
      'echo "asked: $*" >&2',
      `echo "told: $${variable}" >&2`,
      'echo "running 1 test"',
      `echo "test ${test ?? "own_scene"} ... ok"`,
      'echo; echo "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out"',
    ]
    const summary = await diagnoseScenes({
      evidence,
      only: "models",
      test,
      given,
      machine: { platform: "darwin" },
      candidate: { channel: "dev" },
      testsOfProgram: () => ["own_scene", outside],
      prepareApp: async () => ({ folder: dir, app: join(dir, "Fake.app"), cleanup: () => {} }),
      buildProgram: async () => {
        built += 1
        return writeProgram(dir, "fake-models.sh", says.join("\n"))
      },
      watchSuite: false,
      say: () => {},
    })
    return JSON.parse(readFileSync(join(evidence, summary.receipts[0]!.receipt), "utf8"))
  }

  const ordinary = await play({})
  expect([ordinary.status, ordinary.expectedChecks, ordinary.stderr.includes(outside)]).toEqual(["passed", 1, false])
  const untold = await play({}, outside)
  expect([untold.status, built]).toEqual(["invalid", 1])
  expect(untold.problems).toEqual([`${outside} asks somebody outside of this computer, and ${variable} does not say whom`])
  const told = await play({ [variable]: "the relays" }, outside)
  expect([told.status, told.stderr.includes("told: the relays")]).toEqual(["passed", true])
})
