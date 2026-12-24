#!/usr/bin/env bun
// Makes the candidates of this commit and proves them, all of it in one command:
//
//   bun scripts/native-package/prove-candidates.ts --out <folder outside the repository> --released <codepuppy-mac-arm64.zip>
//       [--channel prod] [--build native267|native267RustAi] [--journeys 10] [--benchmarks] [--slot <lock file>] [--records]
//
// Without `--build` it goes through both, one after the other. Each step is a script of its own that says what it proves; here is only
// their order, and what became of each. A step that fails is not tried again and does not keep the others from their turn: only what is
// left of a build is left out when there is no candidate of it. `--journeys` is how often the journey of the user is walked, and every
// time counts. With `--slot` each step waits for that file, so that other work of this computer gets in between.
//
// What the steps found lies in `<out>/evidence/<build>/`, what they printed in `<out>/logs/<build>/`. With `--records`, and only when
// everything held, the findings of the build that is shipped take the place of the ones in `docs/verification`.
import { closeSync, cpSync, existsSync, mkdirSync, openSync, readFileSync, statSync, writeFileSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { receiptOf } from "../native-architecture/records"
import { BUILDS, type BuildId } from "./builds"
import { appBundle, releaseFile, type Channel } from "./candidate"
import { repository } from "./engine-runtime"
import { EVIDENCE_FILE, SAMPLES } from "./release"
import { REPORT_FILE } from "./run-benchmarks"
import { EVIDENCE_FILE as JOURNEY_FILE } from "./verify-t22-t25"

/** The build that is shipped (ADR-061#rust). */
const SHIPPED: BuildId = "native267"
const UPGRADE_FILE = "upgrade-evidence.json"
/** Where each finding is kept in this repository. */
const placeOf = (receipt: string) => join(repository, dirname(receiptOf(receipt)))
const RECORDS = {
  ...Object.fromEntries([EVIDENCE_FILE, SAMPLES, UPGRADE_FILE].map((name) => [name, placeOf(EVIDENCE_FILE)])),
  ...Object.fromEntries([JOURNEY_FILE, REPORT_FILE].map((name) => [name, placeOf(name)])),
}

interface Step {
  build: BuildId
  step: string
  held: boolean
  seconds: number
  log: string
}

async function main() {
  const { values } = parseArgs({
    options: {
      out: { type: "string" }, released: { type: "string" }, channel: { type: "string", default: "prod" }, build: { type: "string", multiple: true },
      journeys: { type: "string", default: "1" }, benchmarks: { type: "boolean", default: false }, slot: { type: "string" }, records: { type: "boolean", default: false },
    },
  })
  if (!values.out || !values.released) throw new Error("--out names the folder to build into, and --released the archive of a released client")
  const [out, released] = [resolve(values.out), resolve(values.released)]
  if (!existsSync(released)) throw new Error(`${released} is not there`)
  const journeys = Number(values.journeys)
  if (!Number.isInteger(journeys) || journeys < 1) throw new Error("--journeys is a whole number from 1")
  // The numbers are a part of what is kept.
  const measured = values.benchmarks || values.records
  const builds = (values.build ?? Object.keys(BUILDS)) as BuildId[]
  if (values.records && !builds.includes(SHIPPED)) throw new Error(`the records are those of ${SHIPPED}`)

  const steps: Step[] = []
  for (const build of builds) {
    const [evidence, logs] = [join(out, "evidence", build), join(out, "logs", build)]
    for (const folder of [evidence, logs]) mkdirSync(folder, { recursive: true })
    // What is known of the other platforms stays beside what is found here.
    cpSync(join(placeOf(EVIDENCE_FILE), EVIDENCE_FILE), join(evidence, EVIDENCE_FILE))
    const step = async (name: string, script: string, ...args: string[]) => {
      const log = join(logs, `${name}.log`)
      const file = openSync(log, "w")
      const began = performance.now()
      const command = [process.execPath, join(import.meta.dirname, script), ...args]
      const child = Bun.spawn([...(values.slot ? ["lockf", "-k", resolve(values.slot)] : []), ...command], { cwd: repository, stdin: "ignore", stdout: file, stderr: file })
      const held = (await child.exited) === 0
      closeSync(file)
      steps.push({ build, step: name, held, seconds: Math.round((performance.now() - began) / 1000), log })
      console.error(`${build} ${name}: ${held ? "holds" : `FAILED, ${log}`}`)
      return held
    }

    if (!(await step("build", "build-candidate.ts", "--out", out, "--channel", values.channel, "--build", build))) continue
    const bundle = join(out, build, appBundle(values.channel as Channel))
    await step("verify", "verify-candidate.ts", "--bundle", bundle, "--evidence", evidence)
    await step("upgrade", "verify-upgrade.ts", "--released", released, "--bundle", bundle, "--evidence", join(evidence, UPGRADE_FILE))
    const numbers = measured && (await step("benchmarks", "run-benchmarks.ts", "--bundle", bundle, "--evidence", evidence)) ? ["--benchmarks", join(evidence, REPORT_FILE)] : []
    for (let journey = 1; journey <= journeys; journey++) await step(`journey-${journey}`, "verify-t22-t25.ts", "--bundle", bundle, "--evidence", evidence, ...numbers)
  }

  const sizes = builds.filter((build) => steps.some((one) => one.build === build && one.step === "build" && one.held)).map((build) => {
    const { bundleBytes, desktopBytes, files, sourceCommit, modified } = JSON.parse(readFileSync(join(out, build, "candidate.json"), "utf8"))
    const packed = (extension: "zip" | "dmg") => statSync(join(out, build, "release", releaseFile(extension))).size
    return { build, sourceCommit, modified, bundleBytes, desktopBytes, files, zipBytes: packed("zip"), dmgBytes: packed("dmg") }
  })
  writeFileSync(join(out, "evidence/summary.json"), `${JSON.stringify({ candidates: sizes, steps }, null, 2)}\n`)
  console.table(sizes)
  console.table(steps.map(({ log: _, ...one }) => one))
  const failed = steps.filter((one) => !one.held)
  if (failed.length > 0) throw new Error(`${failed.length} of ${steps.length} steps failed:\n${failed.map((one) => `${one.build} ${one.step}: ${one.log}`).join("\n")}`)
  if (!values.records) return
  for (const [name, folder] of Object.entries(RECORDS)) cpSync(join(out, "evidence", SHIPPED, name), join(folder, name), { recursive: true })
  console.log(`the records in docs/verification are those of ${SHIPPED} at ${sizes.find((one) => one.build === SHIPPED)!.sourceCommit}`)
}

if (import.meta.main) await main()
