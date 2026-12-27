#!/usr/bin/env bun
// Makes the candidates of this commit and proves them, all of it in one command:
//
//   bun scripts/native-package/prove-candidates.ts --out <folder outside the repository> --released <codepuppy-mac-arm64.zip>
//       [--channel prod] [--build native267|native267RustAi] [--journeys 10] [--benchmarks] [--slot <lock file>]… [--records]
//
// Without `--build` it goes through both, one after the other. Each step is a script of its own that says what it proves; here is only
// their order, and what became of each. A step that fails is not tried again and does not keep the others from their turn: only what is
// left of a build is left out when there is no candidate of it. `--journeys` is how often the journey of the user is walked, and every
// time counts. With `--slot` each step waits for that file, so that other work of this computer gets in between. With one for each build
// they go beside each other: each has folders of its own, but the numbers are then those of a computer with more to do.
//
// What the steps found lies in `<out>/runs/<runId>/evidence/<build>/`, what they printed in `<out>/runs/<runId>/logs/<build>/`. With `--records`, and only when
// everything held, the findings of the build that is shipped take the place of the ones in `docs/verification`. That takes three steps
// more for this build: its numbers, what `bun install` leaves out (`scripts/native-prepare.sh`, Electron among it), and the cases the T24
// list rests on, some of which need that. T24 has to count every entry on what was found. The readiness
// report and the pages there are written from it as well: `readiness.ts` says what. What the report concludes stays with whoever wrote
// it. The sources stay as they are until the command is done, for a record of a run on others proves nothing.
import { randomUUID } from "node:crypto"
import { put } from "./evidence/journal"
import { execFileSync } from "node:child_process"
import { closeSync, cpSync, existsSync, mkdirSync, openSync, readFileSync, statSync, writeFileSync } from "node:fs"
import { dirname, join, relative, resolve } from "node:path"
import { parseArgs } from "node:util"
import { receiptOf } from "../native-architecture/records"
import { CASES, READINESS, T24_MANIFEST, T24_MUTATIONS, numbersOf, verifyT24Parity } from "../native-architecture/verify-t24-parity"
import { cellName } from "./benchmarks"
import { BUILDS, SHIPPED, type BuildId } from "./builds"
import { appBundle, releaseFile, type Channel } from "./candidate"
import { repository } from "./engine-runtime"
import { DECISIONS_NOTE, capabilitiesText, criteriaText, decisionsOf, decisionsText, journeyText, parityText, table } from "./readiness"
import { EVIDENCE_FILE, SAMPLES, UPGRADE_FILE } from "./release"
import { REPORT_FILE } from "./run-benchmarks"
import { CASES_FILE } from "./verify-cases"
import { EVIDENCE_FILE as SERVICES_FILE } from "./verify-services"
import { EVIDENCE_FILE as JOURNEY_FILE } from "./verify-t22-t25"

/** Where each finding is kept in this repository. */
const placeOf = (receipt: string) => join(repository, dirname(receiptOf(receipt)))
const RECORDS = {
  ...Object.fromEntries([EVIDENCE_FILE, SAMPLES, UPGRADE_FILE, SERVICES_FILE].map((name) => [name, placeOf(EVIDENCE_FILE)])),
  ...Object.fromEntries([JOURNEY_FILE, REPORT_FILE].map((name) => [name, placeOf(name)])),
  [CASES_FILE]: join(repository, dirname(CASES)),
}

/** The candidates of one commit and what became of each step, as the record keeps them. */
const SUMMARY_FILE = "candidates.json"
interface Summary {
  candidates: { build: string; bundleBytes: number; desktopBytes: number; files: number; zipBytes: number; dmgBytes: number }[]
  steps: { build: string; step: string; held: boolean; seconds: number }[]
}

const megabytes = (bytes: number) => `${(bytes / 1e6).toFixed(1)} MB`
/** The candidates side by side: how large they are, and how long each step took. */
export function candidatesTable({ candidates, steps }: Summary) {
  const names = [...new Set(steps.map((one) => one.step.replace(/-\d+$/, "")))]
  const took = (build: string, name: string) => {
    const own = steps.filter((one) => one.build === build && one.step.replace(/-\d+$/, "") === name)
    if (own.length === 0) return "—"
    const seconds = own.map((one) => one.seconds)
    const range = Math.min(...seconds) === Math.max(...seconds) ? `${seconds[0]}` : `${Math.min(...seconds)}–${Math.max(...seconds)}`
    return `${own.filter((one) => one.held).length}/${own.length} 通过，${range} 秒`
  }
  return table(["", ...candidates.map((one) => `\`${one.build}\``)], [
    ["应用", ...candidates.map((one) => `${megabytes(one.bundleBytes)}，${one.files} 个文件`)],
    ["其中桌面程序", ...candidates.map((one) => megabytes(one.desktopBytes))],
    ["zip / dmg", ...candidates.map((one) => `${megabytes(one.zipBytes)} / ${megabytes(one.dmgBytes)}`)],
    ...names.map((name) => [`\`${name}\``, ...candidates.map((one) => took(one.build, name))]),
  ])
}
/** The medians in milliseconds: the milestones the desktop notes itself, then what the servers and the command of the test saw. */
export function numbersTables(cells: ReturnType<typeof numbersOf>["cells"]) {
  const of = (part: "p50Ms" | "loopbackObservedP50Ms", names: Record<string, string>) =>
    table(["插件", "启动", ...Object.values(names)], cells.map((cell) => [
      cellName(cell.population).replace(/\+(\d+)\+(\d+)$/, " + $1 连接器 + $2 供应商"), cell.start === "cold" ? "冷" : "热",
      ...Object.keys(names).map((name) => (typeof cell[part][name] === "string" ? "—" : cell[part][name]!)),
    ]))
  return [
    of("p50Ms", { coldFrame: "冷首帧", warmFrame: "热首帧", interactive: "可输入", admission: "受理", permissionContext: "权限上下文" }),
    of("loopbackObservedP50Ms", {
      sendToModelServerObservedMs: "按下发送 → 模型服务器读到请求",
      firstModelRequestToToolProcessObservedMs: "首次：模型请求 → 命令起跑", firstToolProcessToNextModelObservedMs: "首次：命令起跑 → 下一次模型请求",
      repeatModelRequestToToolProcessObservedMs: "再次：模型请求 → 命令起跑", repeatToolProcessToNextModelObservedMs: "再次：命令起跑 → 下一次模型请求",
    }),
  ]
}
/** `page` with `text` between the two comments that name `block`. */
export function filled(page: string, block: string, text: string) {
  const [from, to] = [`<!-- ${block}: prove-candidates.ts --records -->`, `<!-- /${block} -->`]
  const [before, rest] = page.split(from)
  const after = rest?.split(to)[1]
  if (after === undefined) throw new Error(`the page has no place for ${block}`)
  return `${before}${from}\n\n${text}\n\n${to}${after}`
}

/**
 * Puts what was found in the place of the records, and what the readiness report and the two pages repeat of it into those. Nothing is
 * replaced before T24 counts every entry on what was found: a record it does not count is none to keep.
 */
export function keepRecords(evidence: string, summary: Summary) {
  const found = (name: string) => JSON.parse(readFileSync(join(evidence, name), "utf8"))
  const [matrix, journey, { cases, byDesign, repeated }] = [found(REPORT_FILE), found(JOURNEY_FILE), found(CASES_FILE)]
  const readiness = join(repository, READINESS)
  const report = JSON.parse(readFileSync(readiness, "utf8"))
  const { sourceCommit, productTrees, changedInputs, bundleSha256, platform, version, channel, buildId, sdkMode, engine, node } = matrix.candidate
  report.candidate = { sourceCommit, productTrees, changedInputs, bundleSha256, platform, version, channel, buildId, sdkMode, engine, node }
  const { timingGate, candidateTargetsMs, spans } = matrix
  const numbers = numbersOf(matrix)
  report.benchmarks = { ...report.benchmarks, timingGate, candidateTargetsMs, spans, ...numbers }

  /** A record as it is found, everything else as it lies here. */
  const read = (file: string) => {
    if (file === READINESS) return report
    const path = join(repository, file)
    const own = Object.entries(RECORDS).map(([name, folder]) => ({ name, at: relative(folder, path) })).find(({ name, at }) => at === name || at.startsWith(`${name}/`))
    return own ? found(own.at) : JSON.parse(readFileSync(path, "utf8"))
  }
  const { errors, summary: counted } = verifyT24Parity(undefined, report.candidate, { read, here: productTrees })
  if (errors.length > 0 || counted.candidate.unproven > 0)
    throw new Error(`the records are left as they were, for T24 does not count ${counted.candidate.unproven} of ${counted.candidate.entries} entries on what was found:\n${errors.join("\n")}`)

  for (const [name, folder] of Object.entries(RECORDS)) cpSync(join(evidence, name), join(folder, name), { recursive: true })
  writeFileSync(join(placeOf(EVIDENCE_FILE), SUMMARY_FILE), `${JSON.stringify(summary, null, 2)}\n`)
  const page = join(placeOf(EVIDENCE_FILE), "README.md")
  writeFileSync(page, filled(readFileSync(page, "utf8"), "candidates", candidatesTable(summary)))
  report.date = new Date(journey.checkedAt).toLocaleDateString("sv")
  report.platforms[platform].journeyReopen = journey.reopen
  report.authorities = decisionsOf(T24_MANIFEST, cases)
  report.authorityLevelsNote = DECISIONS_NOTE
  writeFileSync(readiness, `${JSON.stringify(report, null, 1)}\n`)
  const [milestones, observed] = numbersTables(numbers.cells)
  const blocks = {
    journey: journeyText(journey), milestones: milestones!, observed: observed!, parity: parityText(T24_MANIFEST, T24_MUTATIONS.length),
    criteria: criteriaText(report.acceptance), capabilities: capabilitiesText(report.capabilities), decisions: decisionsText(report.authorities, cases, { byDesign, repeated }),
  }
  const measured = join(dirname(readiness), "README.md")
  writeFileSync(measured, Object.entries(blocks).reduce((text, [block, inside]) => filled(text, block, inside), readFileSync(measured, "utf8")))
}

interface Step {
  build: BuildId
  step: string
  held: boolean
  seconds: number
  log: string
}

export function elapsed(log: string, now: number) {
  const began = log.match(/^began (\d+)$/m)?.[1]
  return began ? Math.round(now / 1000 - Number(began)) : undefined
}

export function selectedBuilds(names: string[]) {
  if (!names.length || new Set(names).size !== names.length || names.some(b => !Object.hasOwn(BUILDS,b)))
    throw new Error("empty, repeated or unknown build")
  return names as BuildId[]
}

export function journeyFolder(evidence: string, ordinal: number) {
  return join(evidence, `journey-${ordinal}`)
}

async function main() {
  const { values } = parseArgs({
    options: {
      out: { type: "string" }, released: { type: "string" }, channel: { type: "string", default: "prod" }, build: { type: "string", multiple: true },
      journeys: { type: "string", default: "1" }, benchmarks: { type: "boolean", default: false }, slot: { type: "string", multiple: true }, records: { type: "boolean", default: false },
    },
  })
  if (!values.out || !values.released) throw new Error("--out names the folder to build into, and --released the archive of a released client")
  const [out, released] = [resolve(values.out), resolve(values.released)]
  if (!existsSync(released)) throw new Error(`${released} is not there`)
  const journeys = Number(values.journeys)
  if (!Number.isInteger(journeys) || journeys < 1) throw new Error("--journeys is a whole number from 1")
  // The numbers of the build that is shipped are a part of what is kept.
  const measured = (build: BuildId) => values.benchmarks || (values.records && build === SHIPPED)
  const builds = selectedBuilds(values.build ?? Object.keys(BUILDS))
  const runId = randomUUID()
  const archive = join(out, "runs", runId)
  mkdirSync(archive, {recursive:true})
  console.log("Diagnostic evidence:", archive)
  if (values.records && !builds.includes(SHIPPED)) throw new Error(`the records are those of ${SHIPPED}`)

  /** Every step of `build`, one after the other, each behind `slot`. */
  const prove = async (build: BuildId, slot?: string) => {
    const steps: Step[] = []
    const [evidence, logs] = [join(archive, "evidence", build), join(archive, "logs", build)]
    for (const folder of [evidence, logs]) mkdirSync(folder, { recursive: true })
    // What is known of the other platforms stays beside what is found here.
    cpSync(join(placeOf(EVIDENCE_FILE), EVIDENCE_FILE), join(evidence, EVIDENCE_FILE))
    const run = async (name: string, ...asked: string[]) => {
      const log = join(logs, `${name}.log`)
      const file = openSync(log, "w")
      // The time spent waiting for the slot is none of the step's, so the log begins with when its turn came.
      const command = ["/bin/sh", "-c", `echo "began $(date +%s)"; exec "$@"`, "sh", ...asked]
      const child = Bun.spawn([...(slot ? ["lockf", "-k", resolve(slot)] : []), ...command], { cwd: repository, stdin: "ignore", stdout: file, stderr: file })
      const exit = await child.exited
      closeSync(file)
      const seconds = elapsed(readFileSync(log,"utf8"), Date.now())
      const held = exit === 0 && seconds !== undefined
      steps.push({ build, step: name, held, seconds: seconds ?? 0, log })
      console.error(`${build} ${name}: ${held ? "holds" : `FAILED, ${log}`}`)
      return held
    }
    const step = (name: string, script: string, ...args: string[]) => run(name, process.execPath, join(import.meta.dirname, script), ...args)

    if (!(await step("build", "build-candidate.ts", "--out", out, "--channel", values.channel, "--build", build))) return steps
    const bundle = join(out, build, appBundle(values.channel as Channel))
    await step("verify", "verify-candidate.ts", "--bundle", bundle, "--evidence", evidence)
    await step("services", "verify-services.ts", "--bundle", bundle, "--evidence", evidence)
    await step("upgrade", "verify-upgrade.ts", "--released", released, "--bundle", bundle, "--evidence", join(evidence, UPGRADE_FILE))
    if (values.records && build === SHIPPED) {
      // What other checkouts have is copied from the main one, as `bin/setup` does it.
      const main = dirname(execFileSync("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], { cwd: repository, encoding: "utf8" }).trim())
      await run("prepare", "bash", join(repository, "scripts/native-prepare.sh"), repository, main)
      await step("cases", "verify-cases.ts", "--bundle", bundle, "--evidence", evidence)
    }
    const numbers = measured(build) && (await step("benchmarks", "run-benchmarks.ts", "--bundle", bundle, "--evidence", evidence)) ? ["--benchmarks", join(evidence, REPORT_FILE)] : []
    for (let journey = 1; journey <= journeys; journey++) {
      const folder = journeyFolder(evidence, journey)
      if (await step(`journey-${journey}`, "verify-t22-t25.ts", "--bundle", bundle, "--evidence", folder, ...numbers)) {
        const file = join(folder, JOURNEY_FILE)
        const fact = JSON.parse(readFileSync(file, "utf8"))
        if (fact.status !== "passed") throw new Error("journey lacks a successful complete record")
        if (journey === journeys) cpSync(file, join(evidence, JOURNEY_FILE), {errorOnExist:true, force:false})
      }
    }
    return steps
  }
  const steps: Step[] = []
  const slots = values.slot ?? []
  if (slots.length > 1) steps.push(...(await Promise.all(builds.map((build, at) => prove(build, slots[at % slots.length])))).flat())
  else for (const build of builds) steps.push(...(await prove(build, slots[0])))

  const sizes = builds.filter((build) => steps.some((one) => one.build === build && one.step === "build" && one.held)).map((build) => {
    const { bundleBytes, desktopBytes, files, sourceCommit, modified, bundleSha256 } = JSON.parse(readFileSync(join(out, build, "candidate.json"), "utf8"))
    const packed = (extension: "zip" | "dmg") => statSync(join(out, build, "release", releaseFile(extension))).size
    return { build, sourceCommit, modified, bundleSha256, bundleBytes, desktopBytes, files, zipBytes: packed("zip"), dmgBytes: packed("dmg") }
  })
  // The logs lie on this computer only.
  const summary = { candidates: sizes, steps: steps.map(({ log: _, ...one }) => one) }
  put(join(archive, "evidence", SUMMARY_FILE), { ...summary, runId, stage:"diagnostic" })
  console.table(summary.candidates)
  console.table(summary.steps)
  const failed = steps.filter((one) => !one.held)
  if (failed.length > 0) throw new Error(`${failed.length} of ${steps.length} steps failed:\n${failed.map((one) => `${one.build} ${one.step}: ${one.log}`).join("\n")}`)
  if (!values.records) return
  keepRecords(join(archive, "evidence", SHIPPED), summary)
  console.log(`the records in docs/verification are those of ${SHIPPED} at ${sizes.find((one) => one.build === SHIPPED)!.sourceCommit}`)
}

if (import.meta.main) await main()
