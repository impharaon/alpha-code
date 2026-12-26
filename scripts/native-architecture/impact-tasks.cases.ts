// Fast gate cases for `impact.ts --task <T..>` (I-42/I-43, T01/T04):
//   1. T04, T05, T15, T24 verified against `plan.md`'s two prerequisite columns (`start` vs `joint_test`) and output groups.
//   2. Multi-phase tasks (`T24`, `T22`, `T10`, `T15`) keep every phase separate with `plan.md:<line>` sources.
//   3. A row taken out of the source fails closed (red) naming the exact missing row and place.
//   4. Unknown task, stale source, unlocated consumer, and absent active-writers record fail or report exact gaps (never "no conflict" or pass).
//   5. Two tasks writing the same file/path are named as a conflict; two disjoint tasks are not held up.
//   6. `--compact` for T15 stays valid JSON within 40 lines and fast.
import { expect, test } from "bun:test"
import { cpSync, existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import architecture from "./baseline/architecture.json"
import capabilityWiring from "./baseline/capability-wiring.json"
import catalog from "./baseline/contracts.json"
import moduleStandards from "./baseline/module-standards.json"
import planTables from "./baseline/plan-tables.json"
import rustWorkspaces from "./baseline/rust-workspaces.json"
import lock from "./baseline/source.lock.json"
import {
  analyzeTask,
  buildTaskWorkspace,
  compactTask,
  formatCompactJson,
  TaskQueryError,
  type TaskInputs,
} from "./impact"
import { extractPlanTables, type PlanTablesSnapshot, validatePlanTables } from "./plan-tables"
import { readWorkspaceSources } from "./rules"
import { verifySnapshot } from "./snapshot"

const repoRoot = join(import.meta.dir, "../..")
const realWorkspaceRoot = join(repoRoot, architecture.workspace)
const baselineDir = join(import.meta.dir, "baseline")
const hasRealWorkspace = existsSync(join(realWorkspaceRoot, "Cargo.toml"))

const baseTaskInputs: TaskInputs = {
  policy: architecture,
  contracts: catalog.contracts,
  moduleStandards,
  capabilityWiring,
  rustWorkspaces,
  planTables: planTables as PlanTablesSnapshot,
  snapshot: lock.commit,
}

let cachedFiles: Map<string, string> | undefined
const realFiles = () => (cachedFiles ??= readWorkspaceSources(realWorkspaceRoot))
let cachedWs: ReturnType<typeof buildTaskWorkspace> | undefined
const realWs = () => (cachedWs ??= buildTaskWorkspace(realFiles(), baseTaskInputs, "test-head", { repoRoot }))

test.if(hasRealWorkspace)("impact --task: T04, T05, T15, T24 match plan.md's two prerequisite columns, output groups and <= 40 compact lines", () => {
  const t04 = analyzeTask(realWs(), "T04")
  expect(t04.prerequisites.start).toEqual(["T01"])
  expect(t04.prerequisites.joint_test).toEqual([])
  expect(t04.phase.batches.map(b => b.id)).toEqual(["C2"])
  expect(t04.owner.primary).toEqual(["架构负责人"])
  expect(t04.write_paths.paths.map(p => p.path)).toContain("scripts/native-architecture")
  expect(t04.applicable_gates.sample_gates.map(g => `${g.gate}:${g.role}`)).toEqual([
    "G1:direct", "G2:direct", "G3:direct", "G4:direct",
  ])
  expect(t04.applicable_gates.now_checks.gates.map(g => g.gate)).toEqual(["G5", "G7"])

  const t05 = analyzeTask(realWs(), "T05")
  expect(t05.prerequisites.start).toEqual(["T02", "T03", "T04"])
  expect(t05.prerequisites.joint_test).toEqual([])
  expect(t05.owner.primary).toEqual(["A"])
  expect(t05.write_paths.paths.map(p => p.path)).toEqual(expect.arrayContaining([
    "codepuppy-desktop/features/models",
    "codepuppy-desktop/features/settings",
    "codepuppy-desktop/apps/desktop/src/bindings/models.rs",
    "codepuppy-desktop/apps/desktop/src/bindings/settings.rs",
  ]))
  expect(t05.applicable_gates.sample_gates.map(g => g.gate)).toEqual(["G1", "G2", "G3", "G4"])

  const t15 = analyzeTask(realWs(), "T15")
  expect(t15.revision.snapshot).toBe(lock.commit)
  expect(t15.prerequisites.start).toEqual(["T05"])
  expect(t15.prerequisites.joint_test).toEqual(["T11", "T14"])
  expect(t15.prerequisites.batch_prerequisites).toEqual(["C3", "C4"])
  expect(t15.phase.batches.map(b => b.id)).toEqual(["C5"])
  expect(t15.phase.stages).toHaveLength(2)
  expect(t15.owner.primary).toEqual(["B"])
  expect(t15.owner.crates).toEqual(["codepuppy-session", "feature-conversation"])
  expect(t15.write_paths.paths.map(p => p.path)).toEqual(expect.arrayContaining([
    "codepuppy-desktop/crates/codepuppy-session",
    "codepuppy-desktop/features/conversation",
    "codepuppy-desktop/apps/desktop/src/bindings/conversation.rs",
    "codepuppy-desktop/apps/desktop/src/application/conversation.rs",
  ]))
  expect(t15.shared_files.handoffs).toContainEqual(expect.objectContaining({
    path: "codepuppy-desktop/apps/desktop/src/bindings/models.rs",
    writer: "C",
    consumer: "B",
  }))
  expect(t15.applicable_gates.sample_gates.map(g => g.role)).toEqual([
    "inherited-via-T05", "inherited-via-T05", "inherited-via-T05", "inherited-via-T05",
  ])
  expect(t15.applicable_gates.now_checks.gates.map(g => g.gate)).toEqual(["G6", "G7", "G8"])
  expect(t15.applicable_gates.later_joint_tests.wait_on).toEqual(["T11", "T14"])
  expect(t15.applicable_gates.later_joint_tests.awaited_by).toEqual(["T20(join)", "T22(start)"])
  expect(t15.applicable_gates.waits_for_candidate.gates.map(g => g.gate)).toEqual(["G10"])
  expect(t15.applicable_gates.always_hold.gates).toEqual(["G1", "G2", "G3", "G4", "G5", "G11"])
  expect(t15.evidence.ports.every(p => p.defined && p.consumerFound && p.providerFound)).toBe(true)
  expect(t15.evidence.capabilities.map(c => c.id)).toEqual(["conversation.send"])
  // Missing standalone T15 receipt, pending joint tests, candidate gate, and unchecked active writers are gaps (never a pass).
  expect(t15.gaps.map(g => g.kind)).toEqual(expect.arrayContaining([
    "active-writers-not-checked",
    "evidence-missing",
    "joint-test-pending",
    "candidate-pending",
  ]))

  const compactText = formatCompactJson({ cargoMetadata: "verified", ...compactTask(t15) })
  const compactObj = JSON.parse(compactText)
  expect(compactText.split("\n").length).toBeLessThanOrEqual(40)
  expect(compactText.length).toBeLessThanOrEqual(6000)
  // Full uncompacted report would fail the 6,000-char compact cap.
  expect(formatCompactJson({ cargoMetadata: "verified", ...t15 }).length).toBeGreaterThan(6000)
  // Compact `shared_files` and `gaps` name at most what T15 writes, summarizing outside items as counts with `fullQuery`.
  expect(compactObj.shared_files.handoffs).toEqual({ in_scope: [], outside_scope: 1 })
  expect(compactObj.shared_files.cross_bindings).toEqual({ in_scope: [], outside_scope: t15.shared_files.cross_bindings.length })
  expect(compactObj.shared_files.host_shared).toEqual({ in_scope: [], outside_scope: t15.shared_files.host_shared.length })
  expect(compactObj.gaps.other).toBeGreaterThan(0)
  expect(compactObj.gaps.in_scope.length + compactObj.gaps.other).toBe(t15.gaps.length)
  expect(compactObj.fullQuery).toEqual(["bun", "scripts/native-architecture/impact.ts", "--task", "T15"])

  const t24 = analyzeTask(realWs(), "T24")
  expect(t24.prerequisites.start).toEqual(["T05"])
  expect(t24.prerequisites.joint_test).toEqual(["T18", "T19", "T20", "T21", "T22"])
  expect(t24.owner.primary).toEqual(["产品验收负责人"])
  expect(t24.applicable_gates.waits_for_candidate.gates.map(g => g.gate)).toEqual(["G9", "G10"])
  for (const sample of [t04, t05, t24]) {
    const text = formatCompactJson({ cargoMetadata: "verified", ...compactTask(sample) })
    expect(text.split("\n").length).toBeLessThanOrEqual(40)
    expect(text.length).toBeLessThanOrEqual(6000)
  }
})

test.if(hasRealWorkspace)("impact --task: a task spanning several phases lists every batch and stage separately", () => {
  const t24 = analyzeTask(realWs(), "T24")
  expect(t24.phase.batches.map(b => b.id)).toEqual(["C5", "C6"])
  expect(t24.phase.batches.every(b => /^plan\.md:\d+$/.test(b.where))).toBe(true)

  const t22 = analyzeTask(realWs(), "T22")
  expect(t22.phase.batches.map(b => b.id)).toEqual(["C1", "C4", "C5", "C6"])

  const t10 = analyzeTask(realWs(), "T10")
  expect(t10.phase.batches.map(b => b.id)).toEqual(["C1", "C4"])
  expect(t10.phase.stages).toHaveLength(2)
})

test.if(hasRealWorkspace)("impact --task: taking a row out of plan-tables source fails closed naming the missing row", () => {
  // Removing T15 row from tasks breaks references in C5 / T20 / T22 and querying T15 fails closed.
  const withoutT15: PlanTablesSnapshot = structuredClone(planTables as PlanTablesSnapshot)
  withoutT15.tables.tasks = withoutT15.tables.tasks.filter(t => t.id !== "T15")
  expect(() => analyzeTask(realWs(), "T15", { planTables: withoutT15 })).toThrow(TaskQueryError)
  try {
    analyzeTask(realWs(), "T15", { planTables: withoutT15 })
  } catch (err) {
    expect(err).toBeInstanceOf(TaskQueryError)
    const e = err as TaskQueryError
    expect(e.code).toBe("incomplete-plan-source")
    expect(e.missing).toContain("T15")
    expect(e.where).toContain("plan.md")
  }

  // Removing a gate batch row (C5) fails closed naming C5.
  const withoutC5: PlanTablesSnapshot = structuredClone(planTables as PlanTablesSnapshot)
  withoutC5.tables.batches = withoutC5.tables.batches.filter(b => b.id !== "C5")
  expect(() => validatePlanTables(withoutC5, lock.commit)).toThrow(/batch C5/)

  // Removing a required section from raw plan markdown fails closed in extractPlanTables.
  expect(() => extractPlanTables("# empty plan\n", lock.commit, "0".repeat(64))).toThrow(TaskQueryError)
})

test.if(hasRealWorkspace)("impact --task: unknown task, stale source, unlocated consumer and missing active-writers record fail or report exact gaps", () => {
  // (a) Unknown task throws TaskQueryError with code `unknown-task` and source place.
  try {
    analyzeTask(realWs(), "T99")
    throw new Error("expected unknown task to throw")
  } catch (err) {
    expect(err).toBeInstanceOf(TaskQueryError)
    const e = err as TaskQueryError
    expect(e.code).toBe("unknown-task")
    expect(e.missing).toContain("T99")
    expect(e.where).toContain("plan.md")
  }

  // (b) Stale source (commit mismatch) throws TaskQueryError with code `stale-source`.
  const stalePlan: PlanTablesSnapshot = { ...(planTables as PlanTablesSnapshot), commit: "0".repeat(40) }
  try {
    analyzeTask(realWs(), "T15", { planTables: stalePlan })
    throw new Error("expected stale plan to throw")
  } catch (err) {
    expect(err).toBeInstanceOf(TaskQueryError)
    const e = err as TaskQueryError
    expect(e.code).toBe("stale-source")
    expect(e.missing).toContain("0".repeat(40))
    expect(e.where).toContain("plan-tables.json")
  }

  // (c) Tampered plan-tables.json in a copied baseline fails verifySnapshot.
  const copy = mkdtempSync(join(tmpdir(), "native-plan-snap-"))
  cpSync(baselineDir, copy, { recursive: true })
  writeFileSync(join(copy, "plan-tables.json"), readFileSync(join(copy, "plan-tables.json"), "utf8") + " ")
  expect(() => verifySnapshot(copy)).toThrow("Refresh the locked snapshot instead of editing plan-tables.json")

  // (d) No active dispatch/writers record -> NEVER reports "no conflict" / "disjoint".
  const unchecked = analyzeTask(realWs(), "T15")
  expect(unchecked.shared_files.active_writers.status).toBe("not-checked")
  expect(unchecked.shared_files.active_writers.missing).toContain("dispatch")
  expect(unchecked.gaps).toContainEqual(expect.objectContaining({ kind: "active-writers-not-checked" }))

  // (e) Unlocated consumer (strip all production uses of PromptTransportPort outside its trait definition) -> gap, never pass.
  const mutatedFiles = new Map(realFiles())
  for (const [file, raw] of mutatedFiles) {
    if (file.startsWith("crates/codepuppy-session/src/") || file.startsWith("apps/desktop/src/application/")) {
      if (raw.includes("PromptTransportPort") && !raw.includes("pub trait PromptTransportPort")) {
        mutatedFiles.set(file, raw.replaceAll("PromptTransportPort", "RemovedTransport"))
      } else if (raw.includes("pub trait PromptTransportPort")) {
        // Keep the trait definition itself, drop any consumer references to it inside the same file.
        mutatedFiles.set(
          file,
          raw.replace(/pub trait PromptTransportPort/, "KEEP_TRAIT_DEF")
            .replaceAll("PromptTransportPort", "RemovedTransport")
            .replace("KEEP_TRAIT_DEF", "pub trait PromptTransportPort"),
        )
      }
    }
  }
  const missingConsumerWs = buildTaskWorkspace(mutatedFiles, baseTaskInputs, "test-head", {
    repoRoot,
    repoFileExists: rel => rel !== "packages/ui-mac/src/renderer/services/engine-sync.test.ts",
  })
  const missingConsumer = analyzeTask(missingConsumerWs, "T15")
  expect(missingConsumer.evidence.ports.find(p => p.symbol === "codepuppy-session::PromptTransportPort")?.consumerFound).toBe(false)
  expect(missingConsumer.gaps).toContainEqual(expect.objectContaining({
    kind: "consumer-not-found",
    missing: "production consumer of codepuppy-session::PromptTransportPort",
  }))
  expect(missingConsumer.gaps).toContainEqual(expect.objectContaining({
    kind: "contract-test-missing",
    missing: "packages/ui-mac/src/renderer/services/engine-sync.test.ts",
  }))
})

test.if(hasRealWorkspace)("impact --task: two tasks writing the same file are named; two that do not are not held up", () => {
  // (a) Plan-derived overlap: T15 and T10 both write codepuppy-ui -> named conflict.
  const t15vsT10 = analyzeTask(realWs(), "T15", { activeTasks: ["T10"] })
  expect(t15vsT10.shared_files.active_writers.status).toBe("conflict")
  expect(t15vsT10.shared_files.active_writers.conflicts).toEqual([
    expect.objectContaining({
      task: "T10",
      paths: ["codepuppy-desktop/crates/codepuppy-ui"],
    }),
  ])
  expect(t15vsT10.gaps).toContainEqual(expect.objectContaining({ kind: "write-conflict" }))

  // (b) Plan-derived overlap: T05 and T14 both write features/models and apps/desktop/src/bindings/models.rs -> named conflict.
  const t05vsT14 = analyzeTask(realWs(), "T05", { activeTasks: ["T14"] })
  expect(t05vsT14.shared_files.active_writers.status).toBe("conflict")
  expect(t05vsT14.shared_files.active_writers.conflicts[0]!.paths).toEqual(expect.arrayContaining([
    "codepuppy-desktop/features/models",
    "codepuppy-desktop/apps/desktop/src/bindings/models.rs",
  ]))

  // (c) Explicit file-level overlap via activeDispatch: two tasks touching the same file -> named conflict.
  const sameFile = analyzeTask(realWs(), "T15", {
    activeDispatch: {
      source: "dispatch-test.json",
      active: [{ task: "T99-peer", writer: "Z", paths: ["codepuppy-desktop/apps/desktop/src/bindings/conversation.rs"] }],
    },
  })
  expect(sameFile.shared_files.active_writers.status).toBe("conflict")
  expect(sameFile.shared_files.active_writers.conflicts).toEqual([
    expect.objectContaining({
      task: "T99-peer",
      writer: "Z",
      paths: ["codepuppy-desktop/apps/desktop/src/bindings/conversation.rs"],
    }),
  ])

  // (d) Two disjoint tasks (T15 vs T17, and T15 vs T14 with I-42 handoff) -> disjoint, NOT held up.
  for (const peer of ["T17", "T14"]) {
    const disjoint = analyzeTask(realWs(), "T15", { activeTasks: [peer] })
    expect(disjoint.shared_files.active_writers.status).toBe("disjoint")
    expect(disjoint.shared_files.active_writers.checked).toEqual([peer])
    expect(disjoint.shared_files.active_writers.conflicts).toEqual([])
    expect(disjoint.gaps.some(g => g.kind === "write-conflict" || g.kind === "active-writers-not-checked")).toBe(false)
  }

  // (e) Disjoint custom dispatch file -> not held up.
  const disjointDispatch = analyzeTask(realWs(), "T15", {
    activeDispatch: {
      source: "dispatch-disjoint.json",
      active: [{ task: "T17", writer: "E", paths: ["codepuppy-desktop/crates/codepuppy-workspace/src/lib.rs"] }],
    },
  })
  expect(disjointDispatch.shared_files.active_writers.status).toBe("disjoint")
  expect(disjointDispatch.shared_files.active_writers.conflicts).toEqual([])
})
