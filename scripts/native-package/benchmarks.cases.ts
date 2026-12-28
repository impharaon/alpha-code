// What makes a T25 report no record of the matrix, one change at a time. The one place that runs it is
// `scripts/native-architecture/gates.fast.test.ts`.
import { expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { receiptOf } from "../native-architecture/records"
import { ENGINE_SPANS, INPUT_SHA256, POPULATIONS, SPANS, carriedProblems, cell, contract, percentile, ranOf, reportProblems, standing, subjectOf, summary, type Measured, type Report, type Start } from "./benchmarks"
import { CHANNELS, ENGINE_DIRECTORY, RUNTIME_MANIFEST, appBundle, bundleDigest } from "./candidate"

/** What comes with the application (`packages/ext/resources/catalog-v2/preinstall-seed.json`). */
const PREINSTALLED = ["package:computer-use", "package:core-skills", "package:dev-kit", "package:office", "package:video"]

const measured = (population: Measured["population"], value: number): Measured => ({
  population,
  preinstalled: [...PREINSTALLED],
  engine: { source: "candidate", entry: "/tmp/0/app/Code Puppy.app/Contents/Resources/runtimes/engine/sidecar.js" },
  found: { installed: { ...population }, preinstalled: [...PREINSTALLED], connectorsKnownToTheEngine: population.connectors, connectorsStarted: 0 },
  milestones: { ProcessEntry: 0, FirstFrame: value },
  durationsMs: { frame: value, interactive: value, admission: value, shutdown: value },
  loopbackObservedMs: Object.fromEntries(Object.values(SPANS).flatMap(({ as }) => as ?? []).map((name) => [name, value])),
  resources: { settled: { processCount: 1 } },
  counters: { releases: 1, manifestScans: population.plugins + population.connectors + PREINSTALLED.length },
  connections: {
    engine: { accepted: 9, requests: 6, eventStreams: 1, bridgeChecks: 2, openWhileWorking: 1 },
    gateway: { accepted: 6, requests: 6, tunnels: 0 },
  },
  zeroPerRun: Object.fromEntries(contract.zeroPerRun.map((name) => [name, 0])),
  zeroPerRunParts: Object.fromEntries(contract.zeroPerRun.map((name) => [name, { settled: 0, working: 0 }])),
})

/** The same of a candidate whose engine tells of its model steps. */
const told = (one: Measured): Measured => ({ ...one, enginePermission: { modelSteps: 3, contested: 0, stepsMs: [4, 1, 2], cacheResults: ["miss", "hit", "hit"] } })

const starts = contract.startup as Start[]
const cellsOf = (raw: Report["raw"]) =>
  POPULATIONS.flatMap((population) => starts.map((start) => cell(population, start, raw.filter((one) => one.population.plugins === population.plugins && one.population.connectors === population.connectors && one.start === start))))

/** Two packages of one commit. The first is the one of 2026-12-23; of the second build the plan keeps the first eight digits. */
const [FIRST, REBUILT] = ["b00780870487989adbab8a631bfc2edb1f4e28b0b9202e827ff0e521f3e780e9", "3086249b".padEnd(64, "0")]
const PROGRAM = "d".repeat(64)
const ENGINE = { engine: "2.6.7", buildId: "native267", sdkMode: "ts" }
const subject = {
  platform: "macOS-arm64",
  channel: "prod" as (typeof CHANNELS)[number],
  ...ENGINE,
  sourceCommit: "a".repeat(40),
  productTrees: { "codepuppy-desktop": "b".repeat(40), packages: "c".repeat(40) },
  bundleSha256: FIRST,
}

function report(): Report {
  const raw = POPULATIONS.flatMap((population) => starts.flatMap((start) => [30, 10, 20].map((value, run) => ({ population, start, run, ran: { bundleSha256: FIRST, testProgramSha256: PROGRAM, inputSha256: INPUT_SHA256, ...ENGINE }, measured: measured(population, value) }))))
  const candidate = { ...structuredClone(subject), build: "release", testProgramSha256: PROGRAM }
  return { schemaVersion: 4, machine: { platform: "macOS-arm64" }, timingGate: "Uncalibrated", minimumRuns: 3, runsPerCell: 3, spans: structuredClone(SPANS), candidate, cells: cellsOf(raw), raw }
}

/** What is said about the report after `change`. */
function spoiled(change: (of: Report) => void) {
  const one = structuredClone(report())
  change(one)
  return reportProblems(one).join("\n")
}
/** The same for a change of the runs that the cells follow, so only the runs themselves can tell. */
const consistent = (change: (raw: Report["raw"]) => void) =>
  spoiled((one) => {
    change(one.raw)
    one.cells = cellsOf(one.raw)
  })
/** The last run is one of the combined cell. */
const last = (change: (run: Measured) => void) => consistent((raw) => change(raw.at(-1)!.measured!))

test("a percentile is a value that was measured, and is not there without its samples", () => {
  expect(percentile([30, 10, 20], 50)).toBe(20)
  expect(percentile([40, 10, 20, 30], 50)).toBe(20)
  expect(summary([30, 10, 20])).toStrictEqual({ samples: [30, 10, 20], n: 3, p50: 20 })
  expect(summary([1, 2]).p50).toBe("insufficientSamples (<3)")
  const samples = Array.from({ length: 20 }, (_, index) => index + 1)
  expect(summary(samples)).toStrictEqual({ samples, n: 20, p50: 10, p95: 19 })
  expect("p95" in summary(samples.slice(1))).toBe(false)
})

test("a frame belongs to the start it was drawn in, and what did not happen is no zero", () => {
  const [cold, warm] = report().cells as [Report["cells"][number], Report["cells"][number]]
  expect([cold.durationsMs.warmFrame, warm.durationsMs.coldFrame]).toEqual(["notApplicable", "notApplicable"])
  expect(cold.durationsMs.coldFrame).toMatchObject({ n: 3, p50: 20 })
  expect(cell(POPULATIONS[0]!, "cold", [{ run: 0, failure: "ended with 1" }]).durationsMs.interactive).toBe("notApplicable")
})

test("what was seen on loopback never stands under a name of the contract", () => {
  const observed = Object.entries(SPANS).filter(([, span]) => span.source === "loopbackObserved")
  expect(observed.map(([name]) => name)).toEqual(["localBeforeModel", "firstToolAcquire", "firstTool", "repeatToolAcquire", "repeatTool"])
  const [one] = report().cells as [Report["cells"][number]]
  for (const [name, { as }] of observed) {
    expect(name in one.durationsMs).toBe(false)
    for (const other of as!) expect(one.loopbackObservedMs[other]).toMatchObject({ n: 3, p50: 20 })
  }
  expect(spoiled((all) => void (all.spans.localBeforeModel.source = "contractMilestones"))).toContain("does not say where its durations were measured")
  expect(spoiled((all) => void delete (all as Partial<Report>).spans)).toContain("does not say where its durations were measured")
})

test("what the engine measured stands apart from the desktop's lookup, and is no zero where it said nothing", () => {
  expect(report().cells.some((one) => "engineMs" in one)).toBe(false)
  const engine = (change: (runs: Measured[], of: Report) => void) => {
    const one = report()
    for (const run of one.raw) run.measured = told(run.measured!)
    one.engineSpans = structuredClone(ENGINE_SPANS)
    change(one.raw.map((run) => run.measured!), one)
    one.cells = cellsOf(one.raw)
    return { one, said: reportProblems(one).join("\n") }
  }
  const { one, said } = engine(() => {})
  expect(said).toBe("")
  expect(one.cells[0]!.engineMs!.enginePermission).toMatchObject({ all: { n: 9, p50: 2 }, hit: { n: 6, p50: 1 }, miss: { n: 3, p50: 4 }, bypass: "notApplicable" })
  expect(one.cells[0]!.durationsMs).toEqual(report().cells[0]!.durationsMs)
  expect(one.cells[0]!.durationsMs.permissionContext).toBe("notOccurred")
  expect("enginePermission" in one.cells[0]!.durationsMs).toBe(false)

  expect(engine((runs) => void delete runs.at(-1)!.enginePermission).said).toContain("100+30+20 warm, run 2: the engine told of no model step")
  expect(engine((_, all) => void delete all.engineSpans).said).toContain("the report does not say so")
  expect(engine((_, all) => void Object.assign(all, { engineSpans: { enginePermission: { source: "permissionContext" } } })).said).toContain("does not say what its engine measured")
  expect(engine((runs) => void (runs[0]!.enginePermission!.modelSteps = 4)).said).toContain("the engine measured 3 of 4 model steps")
  expect(engine((runs) => void Object.assign(runs[0]!.enginePermission!, { modelSteps: 0, stepsMs: [], cacheResults: [] })).said).toContain("the engine measured 0 of 0 model steps")
  expect(engine((runs) => void (runs[0]!.enginePermission!.contested = 1)).said).toContain("told of 1 steps in two ways")
  expect(engine((runs) => void (runs[0]!.enginePermission!.stepsMs[1] = NaN)).said).toContain("the engine said")
})

test("a complete report holds, and a cell that is not its runs is named", () => {
  expect(reportProblems(report())).toEqual([])
  expect(spoiled((one) => void one.cells.pop())).toContain("100+30+20 warm: 0 cells")
  expect(spoiled((one) => void ((one.cells[0]!.durationsMs.interactive as { p50: number }).p50 = 1))).toContain("not what its raw runs come to")
  expect(spoiled((one) => void Object.assign(one.cells[0]!.durationsMs.interactive as object, { p95: 30 }))).toContain("durationsMs.interactive is not what its samples come to")
  expect(spoiled((one) => void (one.timingGate = "Calibrated"))).toContain("nothing calibrated it")
  // Beside the cells as well: a number that no sample gave.
  expect(spoiled((one) => void Object.assign(one, { programFileMs: { ...summary([1, 2, 3]), p50: 1 } }))).toContain("report.programFileMs is not what its samples come to")
})

test("one changed detail of one run is enough, whatever the cells say", () => {
  const all = [
    last((run) => void (run.zeroPerRunParts.unusedConnections!.working = 1)),
    last((run) => void (run.zeroPerRun.unusedConnections = 1)),
    last((run) => void (run.zeroPerRun.uiSyncNetwork = null)),
  ]
  for (const said of all) expect(said).toContain("100+30+20 warm, run 2: ")
  expect(all[0]).toContain('unusedConnections is 0, of {"settled":0,"working":1}')
  expect(last((run) => void delete run.zeroPerRun.uiBlockingIO)).toContain("zeroPerRun counts")
  expect(last((run) => void (run.zeroPerRunParts.uiBlockingIO = {}))).toContain("uiBlockingIO is 0, of {}")
  expect(last((run) => void delete run.zeroPerRunParts.uiBlockingIO!.working)).toContain("2 different sets of things")

  expect(last((run) => void (run.found.connectorsKnownToTheEngine = 0))).toContain("the engine knew 0 connectors of 30")
  expect(last((run) => void (run.found.connectorsStarted = 1))).toContain("1 connectors were started")
  expect(last((run) => void (run.found.installed.providers = 19))).toContain('it had {"plugins":100,"connectors":30,"providers":19}')
  expect(last((run) => void (run.found.installed.plugins = 99))).toContain('it had {"plugins":99')
  expect(last((run) => void (run.counters.manifestScans = 0))).toContain("0 manifests were read")
  expect(last((run) => void (run.population = { ...run.population, connectors: 0 }))).toContain("it was told to have")

  expect(last((run) => void (run.connections.engine.accepted = 10))).toContain("the connections to the engine are")
  expect(last((run) => void Object.assign(run.connections.engine, { accepted: 10, eventStreams: 2 }))).toContain("the event streams are")
  expect(last((run) => void (run.connections.gateway.accepted = 7))).toContain("the connections to the gateway are")
  expect(last((run) => void delete run.durationsMs.admission)).toContain("durationsMs.admission is undefined")
  expect(last((run) => void (run.durationsMs.permissionContext = 0))).toContain("durationsMs.permissionContext is 0, and nothing took that time")
  expect(last((run) => void (run.loopbackObservedMs.sendToModelServerObservedMs = NaN))).toContain("sendToModelServerObservedMs is NaN")
})

test("each package is read once: those of the test, and by their names those that come with the application", () => {
  const said = (change: (run: Measured) => void) => last(change).replaceAll("100+30+20 warm, run 2: ", "").split("\n")
  const without = PREINSTALLED.filter((name) => name !== "package:office")
  const missing = `of ${JSON.stringify(PREINSTALLED)}, which come with the application, it had ${JSON.stringify(without)}`
  expect(said((run) => void (run.counters.manifestScans! += 1))).toEqual(["136 manifests were read of 135 packages"])
  expect(said((run) => void (run.counters.manifestScans! -= 1))).toEqual(["134 manifests were read of 135 packages"])
  expect(said((run) => {
    run.found.preinstalled = without
    run.counters.manifestScans! -= 1
  })).toEqual([missing, "134 manifests were read of 135 packages"])
  // As many as there should be, and one of them is another.
  expect(said((run) => void (run.found.preinstalled = without))).toEqual([missing])
  // What is not said counts for nothing: neither what it had, nor what comes with the application.
  expect(said((run) => void delete run.found.preinstalled)).toEqual([missing.replace(JSON.stringify(without), "undefined")])
  expect(said((run) => {
    for (const one of [run, run.found]) delete one.preinstalled
    run.counters.manifestScans! -= PREINSTALLED.length
  })).toEqual(["it does not say which packages come with the application"])
})

test("a run that is missing, doubled, failed or of no cell is named", () => {
  expect(consistent((raw) => void raw.splice(0, 1))).toContain("0 cold: 2 runs")
  expect(consistent((raw) => void (raw[0]!.run = 1))).toContain("0 cold: 2 runs")
  expect(consistent((raw) => void Object.assign(raw[0]!, { measured: undefined, failure: "ended with 1" }))).toContain("0 cold, run 0: it failed: ended with 1")
  expect(consistent((raw) => void raw.push({ ...raw[0]!, population: { plugins: 5, connectors: 0, providers: 0 } }))).toContain("1 runs belong to no cell")
  expect(spoiled((one) => void (one.runsPerCell = 20))).toContain("the report says 20")
})

test("numbers belong to the package they were measured on, and to no other of the same source", () => {
  const kept = report()
  expect(standing(kept, subject)).toEqual({ problems: [], code: "of this package" })
  // Built again from the same commit: what the source shows is still true, and is called what it is.
  expect(standing(kept, { ...subject, bundleSha256: REBUILT })).toEqual({
    problems: [`was measured on bundleSha256 ${FIRST}, and this is ${REBUILT}`],
    code: "reused: the product trees are equal",
  })
  // A squash gives the commit another name and leaves the trees.
  const squashed = standing(kept, { ...subject, sourceCommit: "e".repeat(40), bundleSha256: REBUILT })
  expect([squashed.problems.length, squashed.code]).toEqual([2, "reused: the product trees are equal"])

  const others: [object, string][] = [
    [{ platform: "windows-x64" }, "was measured on platform macOS-arm64, and this is windows-x64"],
    [{ engine: "2.2.5" }, "was measured on engine 2.6.7, and this is 2.2.5"],
    [{ engine: undefined }, "was measured on engine 2.6.7, and this is undefined"],
    [{ buildId: "native267RustAi" }, "was measured on buildId native267, and this is native267RustAi"],
    [{ sdkMode: "rust" }, "was measured on sdkMode ts, and this is rust"],
    [{ sourceCommit: "e".repeat(40) }, "was measured on sourceCommit aaaa"],
    [{ productTrees: { ...subject.productTrees, packages: "f".repeat(40) } }, "was measured on the trees "],
    [{ productTrees: undefined }, "and these are undefined"],
  ]
  for (const [change, said] of others) expect(standing(kept, { ...subject, ...change } as typeof subject).problems.join("\n")).toContain(said)
  const moved = { ...subject, bundleSha256: REBUILT, productTrees: { ...subject.productTrees, packages: "f".repeat(40) } }
  expect(standing(kept, moved).code).toBe("none: the product trees differ")
})

test("a report under another digest, platform, program or input is not what its runs ran", () => {
  const runs = (change: (run: NonNullable<Report["raw"][number]["ran"]>) => void) => spoiled((one) => one.raw.slice(0, 2).forEach((run) => change(run.ran!)))
  // The name at the top is replaced and the numbers stay: `standing` would take it for the rebuilt package.
  const relabelled = report()
  relabelled.candidate.bundleSha256 = REBUILT
  expect(standing(relabelled, { ...subject, bundleSha256: REBUILT }).problems).toEqual([])
  expect(reportProblems(relabelled)).toEqual(["30 runs were of the package b0078087…, and the report is of 3086249b…"])

  expect(runs((ran) => void (ran.bundleSha256 = REBUILT))).toBe("2 runs were of the package 3086249b…, and the report is of b0078087…")
  expect(runs((ran) => void (ran.testProgramSha256 = "e".repeat(64)))).toBe("2 runs were of the test program eeeeeeee…, and the report is of dddddddd…")
  expect(runs((ran) => void (ran.inputSha256 = "e".repeat(64)))).toStartWith("2 runs were of the input eeeeeeee…")
  // Nor does another engine or build at the top make the runs into runs of it.
  for (const [name, other, said] of [
    ["engine", "2.2.5", "the engine 2.6.7, and the report is of 2.2.5"],
    ["buildId", "native267RustAi", "the build native267, and the report is of native267RustAi"],
    ["sdkMode", "rust", "the mode ts, and the report is of rust"],
  ] as const) {
    expect(spoiled((one) => void (one.candidate[name] = other))).toBe(`30 runs were of ${said}`)
    expect(runs((ran) => void (ran[name] = other))).toStartWith("2 runs were of the ")
    expect(runs((ran) => void delete (ran as Partial<typeof ran>)[name])).toContain(" undefined, and the report is of ")
    expect(spoiled((one) => void [one.candidate, ...one.raw.map((run) => run.ran!)].forEach((all) => delete (all as Partial<typeof all>)[name]))).toContain(`30 runs were of the ${{ engine: "engine", buildId: "build", sdkMode: "mode" }[name]} undefined`)
  }
  expect(spoiled((one) => void delete one.raw[0]!.ran)).toContain("1 runs were of the package undefined")
  expect(spoiled((one) => void delete (one.candidate as Partial<Report["candidate"]>).testProgramSha256)).toContain("the digest of the test program is undefined")
  expect(spoiled((one) => void (one.machine.platform = "windows-x64"))).toBe("a package for macOS-arm64 was measured on windows-x64")
  expect(spoiled((one) => void (one.candidate.build = "debug"))).toBe("it was measured on a debug build")
  for (const unknown of [1, 5]) expect(spoiled((one) => void (one.schemaVersion = unknown))).toBe(`the report has the version ${unknown}`)
  // The engine that answered was the one inside the package.
  expect(last((run) => void (run.engine.source = "repository"))).toContain("and not a candidate's")
  for (const entry of ["/work/packages/ext/out/sidecar.js", "/tmp/0/app/Another.app/Contents/Resources/runtimes/engine/sidecar.js"])
    expect(last((run) => void (run.engine.entry = entry)), entry).toContain("and not a candidate's")
})

test("the engine that answered is that of the application its channel has", () => {
  const ranBy = (channel: (typeof CHANNELS)[number], bundle: string) => {
    const one = report()
    one.candidate.channel = channel
    for (const run of one.raw) run.measured!.engine.entry = `/tmp/0/app/${bundle}/${ENGINE_DIRECTORY}/sidecar.js`
    return reportProblems(one)
  }
  for (const channel of CHANNELS) {
    expect(ranBy(channel, appBundle(channel)), channel).toEqual([])
    for (const other of ["CodePuppyNative.app", ...CHANNELS.map(appBundle).filter((name) => name !== appBundle(channel))])
      expect(ranBy(channel, other), `${other} for ${channel}`).toHaveLength(30)
  }
  // One run is enough: here the last one was answered by an application beside the candidate.
  expect(last((run) => void (run.engine.entry = `/tmp/0/app/Code Puppy Beta.app/${ENGINE_DIRECTORY}/sidecar.js`))).toContain("and not a candidate's")
  expect(spoiled((one) => void delete (one.candidate as { channel?: string }).channel)).toContain("the report is of the channel undefined")
})

test("a desktop that looked its packages up before each send says how long that took, and the one of now does not", () => {
  const older = report()
  older.schemaVersion = 2
  older.spans.permissionContext = { source: "contractMilestones", includes: "nothing else" }
  for (const run of older.raw) run.measured!.durationsMs.permissionContext = 0.01
  older.cells = cellsOf(older.raw)
  expect(reportProblems(older)).toEqual([])
  expect(reportProblems({ ...older, schemaVersion: 3 }).join("\n")).toContain("durationsMs.permissionContext is 0.01, and nothing took that time")
  expect(reportProblems({ ...report(), schemaVersion: 2 }).join("\n")).toContain("durationsMs.permissionContext is undefined")
})

test("the kept report is whole, and its numbers are those of its own package and of no other", () => {
  const kept = JSON.parse(readFileSync(join(import.meta.dir, "../..", receiptOf("t25-benchmarks.json")), "utf8")) as Report
  expect(reportProblems(kept)).toEqual([])
  expect(standing(kept, kept.candidate)).toEqual({ problems: [], code: "of this package" })
  const rebuilt = { ...kept.candidate, bundleSha256: "0".repeat(64) }
  expect(standing(kept, rebuilt)).toEqual({ problems: [expect.stringContaining("was measured on bundleSha256")], code: "reused: the product trees are equal" })
  // Without what each run says it ran, the numbers are nobody's.
  for (const run of kept.raw) delete run.ran
  expect(reportProblems(kept).join("\n")).toContain("30 runs were of the package undefined")
})

test("a run is of the copy it was given, and its engine is the one that copy holds", () => {
  const manifest = (engine: object) => ({ path: `${ENGINE_DIRECTORY}/${RUNTIME_MANIFEST}`, bytes: Buffer.from(JSON.stringify({ schemaVersion: 2, ...engine, files: [] })) })
  const program = { path: "Contents/MacOS/Code Puppy", bytes: Buffer.from("one") }
  const files = [program, manifest(ENGINE)]
  expect(ranOf(files, PROGRAM)).toEqual({ bundleSha256: bundleDigest(files), testProgramSha256: PROGRAM, inputSha256: INPUT_SHA256, ...ENGINE })
  // One changed byte is another package, and another manifest another engine.
  const changed = [{ ...program, bytes: Buffer.from("two") }, manifest({ ...ENGINE, engine: "2.2.5" })]
  expect(ranOf(changed, PROGRAM)).toMatchObject({ bundleSha256: bundleDigest(changed), engine: "2.2.5" })
  expect(bundleDigest(changed)).not.toBe(bundleDigest(files))
  expect(() => ranOf([program], PROGRAM)).toThrow("has no runtime-manifest.json")
  // What a note beside the package says of its engine does not count.
  const { engine: _, buildId: __, sdkMode: ___, productTrees, ...noted } = subject
  expect(subjectOf({ ...noted, engine: "2.2.5" }, { ...ENGINE }, { productTrees })).toEqual(subject)
})

test("numbers are shown for a package when they are a record and its own, and every reason against it is said", () => {
  expect(carriedProblems(report(), subject)).toEqual([])
  const spoilt = report()
  spoilt.timingGate = "Calibrated"
  expect(carriedProblems(spoilt, { ...subject, engine: "2.2.5" })).toEqual([
    "T25: the timing gate is Calibrated, and nothing calibrated it",
    "T25 was measured on engine 2.6.7, and this is 2.2.5",
    "T25 has to be measured on this package. Evidence of its code is of this package",
  ])
})
