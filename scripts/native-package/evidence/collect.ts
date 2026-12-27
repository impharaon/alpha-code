// bun .../collect.ts --requirements FILE --target FILE --run FILE --out ROOT
import { readFileSync } from "node:fs"
import { parseArgs } from "node:util"
import { check, record, type Execution, type Requirement, type Target } from "./journal"

function load(path: string | undefined) {
  check(path, "provide --requirements, --target, --run and --out")
  return JSON.parse(readFileSync(path, "utf8"))
}

if (import.meta.main) {
  const file = { type: "string" } as const
  const { values } = parseArgs({ options: { requirements: file, target: file, run: file, out: file } })
  const catalog = load(values.requirements)
  const target: Target = load(values.target)
  const run: Execution = load(values.run)
  const rows: Requirement[] = catalog.requirements.filter((r: Requirement) => r.id === run.requirement)
  check(values.out && catalog.schemaVersion === 1 && rows.length === 1, "need one known requirement and an output directory")
  const result = record(values.out, catalog.project, rows[0]!, target, run)
  console.log(JSON.stringify({ stage: "diagnostic", ...result }))
  if (result.reasons.length) process.exitCode = 1
}
