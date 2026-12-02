// R-07 dedicated packaging entry (pure leaf: bun:test + the scripts executor only; no core / util / src/main import).
// The gate's work runs at module load, outside bun's per-test timeout; each step then becomes one reported test, so a
// skip is listed as skipped with its reason and any failed step fails the gate.
import { test } from "bun:test"
import { join } from "node:path"
import { runPackagingGate, type PackagingGateMode } from "../scripts/packaging-gate"

export async function reportPackagingGate(mode: PackagingGateMode) {
  const results = await runPackagingGate({ mode, packageDir: join(import.meta.dir, "..") })
  for (const result of results) {
    if (result.status === "skipped") {
      test.skip(`${mode} ${result.step} (skipped: ${result.reason})`, () => {})
      continue
    }
    test(`${mode} ${result.step}${result.artifact ? ` → ${result.artifact}` : ""}`, () => {
      if (result.status === "failed") throw new Error(`${result.step} failed${result.code ? ` [${result.code}]` : ""}: ${result.detail}`)
    })
  }
}
