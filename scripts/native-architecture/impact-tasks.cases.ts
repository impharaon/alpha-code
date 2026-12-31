// Fast gate cases for `impact.ts --task <T..>` (I-42/I-43, T01/T04):
//   1. T04, T05, T15, T24 verified against `plan.md`'s two prerequisite columns (`start` vs `joint_test`) and output groups.
//   2. Convergence roles separate implementation, prerequisite to start, joint acceptance, and evidence reuse (with `plan.md:<line>`).
//   3. Multi-phase tasks (`T24`, `T22`, `T10`, `T15`) keep every phase separate with `plan.md:<line>` sources.
//   4. Taking a row out of the source fails closed (red) naming the exact missing row and place.
//   5. Dispatch records compare record-against-record symmetrically (both directions of the real T15/T16 sending.rs fixture,
//      two writers of one task, valid handoffs, derived-scope fallback, malformed/missing/unknown/stale rejections);
//      `--active-tasks` without `--dispatch` returns `static-only` with gap, never `disjoint`.
//   6. `--compact` keeps every relevant handoff (`path`, `writer_now`, `writer_next`, one line each) within 40 lines and 6,000 chars.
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
  type ActiveDispatchRecord,
  analyzeTask,
  buildTaskWorkspace,
  compactTask,
  formatCompactJson,
  TaskQueryError,
  type TaskInputs,
} from "./impact"
import { classifyConvergenceTasks, extractPlanTables, type PlanTablesSnapshot, validatePlanTables } from "./plan-tables"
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
  // G12 is about the evidence itself: `check.ts` runs it for every task, and the query was silent about it.
  expect(t15.applicable_gates.always_hold.gates).toEqual(["G1", "G2", "G3", "G4", "G5", "G11", "G12"])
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
  // Compact `shared_files.handoffs` keeps every handoff where T15 is giver/taker/consumer (one line each);
  // `cross_bindings`, `host_shared` and `gaps` keep only T15's scope and summarize the rest as counts + `fullQuery`.
  expect(compactObj.shared_files.handoffs).toEqual([
    {
      path: "codepuppy-desktop/apps/desktop/src/bindings/models.rs",
      writer_now: "C",
      writer_next: "B",
      where: "plan.md:134",
    },
  ])
  expect(compactText).toContain(`      {"path":"codepuppy-desktop/apps/desktop/src/bindings/models.rs","writer_now":"C","writer_next":"B","where":"plan.md:134"}`)
  expect(compactObj.shared_files.cross_bindings).toEqual({ in_scope: [], outside_scope: t15.shared_files.cross_bindings.length })
  expect(compactObj.shared_files.host_shared).toEqual({ in_scope: [], outside_scope: t15.shared_files.host_shared.length })
  expect(compactObj.gaps.other).toBeGreaterThan(0)
  expect(compactObj.gaps.in_scope.length + compactObj.gaps.other).toBe(t15.gaps.length)
  expect(compactObj.fullQuery).toEqual(["bun", "scripts/native-architecture/impact.ts", "--task", "T15"])

  // Giver (T14, owner C) also keeps the `bindings/models.rs` C -> B handoff in `--compact`.
  const t14Compact = compactTask(analyzeTask(realWs(), "T14"))
  expect(t14Compact.shared_files.handoffs).toEqual([
    {
      path: "codepuppy-desktop/apps/desktop/src/bindings/models.rs",
      writer_now: "C",
      writer_next: "B",
      where: "plan.md:134",
    },
  ])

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

test.if(hasRealWorkspace)("impact --task (A3): convergence table distinguishes implementation, prerequisite, joint acceptance and evidence reuse", () => {
  const byRole = (tid: string) => analyzeTask(realWs(), tid).task.convergence

  // T22: I-41 & I-46 (joint), I-45 (reuse).
  expect(byRole("T22")).toEqual([
    { id: "I-41", role: "joint", where: "plan.md:136" },
    { id: "I-45", role: "reuse", where: "plan.md:138" },
    { id: "I-46", role: "joint", where: "plan.md:139" },
  ])

  // T24: I-41, I-43, I-44, I-45, I-46 (all joint).
  expect(byRole("T24").map(c => `${c.id}:${c.role}`).sort()).toEqual([
    "I-41:joint",
    "I-43:joint",
    "I-44:joint",
    "I-45:joint",
    "I-46:joint",
  ])

  // T25: I-44, I-45 (joint).
  expect(byRole("T25")).toEqual([
    { id: "I-44", role: "joint", where: "plan.md:137" },
    { id: "I-45", role: "joint", where: "plan.md:138" },
  ])

  // T05: prerequisite where plan says "T05 后" / "按 T05、T08 开工", NEVER implementation work.
  expect(byRole("T05")).toEqual([
    { id: "I-42", role: "prerequisite", where: "plan.md:134" },
    { id: "I-44", role: "prerequisite", where: "plan.md:137" },
    { id: "I-45", role: "prerequisite", where: "plan.md:138" },
  ])
  expect(byRole("T05").some(c => c.role === "implementation")).toBe(false)

  // A bare task number mentioned in prose (e.g. "对照 T04、T05、T15、T24 的双列依赖") is neither work nor a dependency.
  expect(classifyConvergenceTasks("T05 只验原退出条件。", "对照 T04、T05、T15、T24 的双列依赖与适用证据。")).toEqual({
    implementation: [],
    prerequisite: [],
    joint: [],
    reuse: [],
  })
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

test.if(hasRealWorkspace)("impact --task (A1/A2/A5): dispatch records compare symmetrically, --active-tasks is static-only, and handoffs/two-writers/errors are exact", () => {
  // Real audit fixture: T15 (message-identity) and T16 (policy-rest) both hold `application/conversation/sending.rs`.
  const auditFixture: ActiveDispatchRecord = {
    source: "audit-fixture.json",
    active: [
      { task: "T15", writer: "message-identity", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"] },
      { task: "T16", writer: "policy-rest", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"] },
    ],
  }

  // (a) Without a dispatch record (`--active-tasks`), status MUST be `static-only` with gap, NEVER `disjoint`.
  const staticOnlyT16 = analyzeTask(realWs(), "T15", { activeTasks: ["T16"] })
  expect(staticOnlyT16.shared_files.active_writers.status).toBe("static-only")
  expect(staticOnlyT16.shared_files.active_writers.conflicts).toEqual([])
  expect(staticOnlyT16.shared_files.active_writers.missing).toContain("--dispatch")
  expect(staticOnlyT16.gaps).toContainEqual(expect.objectContaining({ kind: "active-writers-not-checked" }))

  // Restored T05/T14 static overlap counterexample over features/models and bindings/models.rs under `static-only`.
  const staticOverlapT14 = analyzeTask(realWs(), "T05", { activeTasks: ["T14"] })
  expect(staticOverlapT14.shared_files.active_writers.status).toBe("static-only")
  expect(staticOverlapT14.shared_files.active_writers.conflicts).toEqual([
    expect.objectContaining({
      task: "T14",
      paths: expect.arrayContaining([
        "codepuppy-desktop/features/models",
        "codepuppy-desktop/apps/desktop/src/bindings/models.rs",
      ]),
    }),
  ])
  expect(staticOverlapT14.gaps).toContainEqual(expect.objectContaining({ kind: "active-writers-not-checked" }))
  expect(staticOverlapT14.gaps).toContainEqual(expect.objectContaining({ kind: "write-conflict" }))

  // Static overlap via `--active-tasks` still reports `static-only` WITH the overlaps found AND the gap named.
  const staticOverlapT10 = analyzeTask(realWs(), "T15", { activeTasks: ["T10"] })
  expect(staticOverlapT10.shared_files.active_writers.status).toBe("static-only")
  expect(staticOverlapT10.shared_files.active_writers.conflicts).toEqual([
    expect.objectContaining({ task: "T10", paths: ["codepuppy-desktop/crates/codepuppy-ui"] }),
  ])
  expect(staticOverlapT10.gaps).toContainEqual(expect.objectContaining({ kind: "active-writers-not-checked" }))
  expect(staticOverlapT10.gaps).toContainEqual(expect.objectContaining({ kind: "write-conflict" }))

  // (b) Both directions of the real audit fixture MUST report `conflict` on `sending.rs`.
  const dirT15 = analyzeTask(realWs(), "T15", { activeDispatch: auditFixture })
  expect(dirT15.shared_files.active_writers.status).toBe("conflict")
  expect(dirT15.shared_files.active_writers.conflicts).toEqual([
    expect.objectContaining({
      task: "T16",
      writer: "policy-rest",
      against_writer: "message-identity",
      paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"],
      path_source: "dispatch-record",
    }),
  ])
  expect(dirT15.gaps).toContainEqual(expect.objectContaining({ kind: "write-conflict" }))

  const dirT16 = analyzeTask(realWs(), "T16", { activeDispatch: auditFixture })
  expect(dirT16.shared_files.active_writers.status).toBe("conflict")
  expect(dirT16.shared_files.active_writers.conflicts).toEqual([
    expect.objectContaining({
      task: "T15",
      writer: "message-identity",
      against_writer: "policy-rest",
      paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"],
      path_source: "dispatch-record",
    }),
  ])
  expect(dirT16.gaps).toContainEqual(expect.objectContaining({ kind: "write-conflict" }))

  // (c) Valid handoff (from, to, revision) clears the conflict in BOTH directions and appears in compact handoffs.
  const handedFixture: ActiveDispatchRecord = {
    ...auditFixture,
    handoffs: [
      {
        path: "codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs",
        from: "policy-rest",
        to: "message-identity",
        revision: "test-head",
      },
    ],
  }
  for (const tid of ["T15", "T16"]) {
    const handed = analyzeTask(realWs(), tid, { activeDispatch: handedFixture })
    expect(handed.shared_files.active_writers.status).toBe("disjoint")
    expect(handed.shared_files.active_writers.conflicts).toEqual([])
    expect(handed.shared_files.active_writers.handoffs_applied).toEqual([
      expect.objectContaining({
        path: "codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs",
        from: "policy-rest",
        to: "message-identity",
        revision: "test-head",
      }),
    ])
    const compact = compactTask(handed)
    expect(compact.shared_files.handoffs).toContainEqual(expect.objectContaining({
      path: "codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs",
      writer_now: "policy-rest",
      writer_next: "message-identity",
      revision: "test-head",
    }))
  }

  // (d) One task with TWO writers sharing a file is compared like any others -> conflict naming both writers & branches.
  const sameTaskConflict = analyzeTask(realWs(), "T15", {
    activeDispatch: {
      source: "same-task.json",
      revision: "test-head",
      active: [
        { task: "T15", writer: "lane-a", branch: "feat/a", revision: "test-head", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"] },
        { task: "T15", writer: "lane-b", branch: "feat/b", revision: "test-head", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"] },
      ],
    },
  })
  expect(sameTaskConflict.shared_files.active_writers.status).toBe("conflict")
  expect(sameTaskConflict.shared_files.active_writers.conflicts).toEqual([
    expect.objectContaining({
      task: "T15",
      writer: "lane-b",
      branch: "feat/b",
      against_writer: "lane-a",
      against_branch: "feat/a",
      paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"],
    }),
  ])

  // (e) Disjoint writers in a dispatch record -> `disjoint` with no conflict or unchecked gap.
  const disjointDispatch = analyzeTask(realWs(), "T15", {
    activeDispatch: {
      source: "dispatch-disjoint.json",
      revision: "test-head",
      active: [
        { task: "T15", writer: "message-identity", branch: "feat/t15", revision: "test-head", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"] },
        { task: "T17", writer: "file-commit", branch: "feat/t17", revision: "test-head", paths: ["codepuppy-desktop/crates/codepuppy-workspace/src/lib.rs"] },
      ],
    },
  })
  expect(disjointDispatch.shared_files.active_writers.status).toBe("disjoint")
  expect(disjointDispatch.shared_files.active_writers.conflicts).toEqual([])
  expect(disjointDispatch.gaps.some(g => g.kind === "write-conflict" || g.kind === "active-writers-not-checked")).toBe(false)

  // (f) Record without `paths` fills in from plan-derived scope and says so explicitly in `derived_fallbacks`.
  const fallbackFill = analyzeTask(realWs(), "T15", {
    activeDispatch: {
      source: "fallback-paths.json",
      active: [
        { task: "T15", writer: "message-identity" },
        { task: "T10", writer: "settings-system", paths: ["codepuppy-desktop/crates/codepuppy-ui/src/lib.rs"] },
      ],
    },
  })
  expect(fallbackFill.shared_files.active_writers.status).toBe("conflict")
  expect(fallbackFill.shared_files.active_writers.derived_fallbacks?.[0]).toContain("T15(message-identity)")
  expect(fallbackFill.shared_files.active_writers.conflicts[0]!.path_source).toBe("derived-fallback")

  // (g) Malformed dispatch, unknown task in dispatch, and stale revision of a record all fail closed with exact error codes.
  const expectErr = (fn: () => unknown, code: TaskQueryError["code"]) => {
    try {
      fn()
      throw new Error(`expected TaskQueryError(${code})`)
    } catch (err) {
      expect(err).toBeInstanceOf(TaskQueryError)
      expect((err as TaskQueryError).code).toBe(code)
    }
  }
  expectErr(() => analyzeTask(realWs(), "T15", { activeDispatch: { active: null as unknown as ActiveDispatchRecord["active"] } }), "malformed-dispatch")
  expectErr(() => analyzeTask(realWs(), "T15", {
    activeDispatch: {
      active: [{ task: "T15", writer: "a", paths: ["x"] }],
      handoffs: [{ path: "x", from: "a", to: "b", revision: "" }],
    },
  }), "malformed-dispatch")
  expectErr(() => analyzeTask(realWs(), "T15", {
    activeDispatch: { active: [{ task: "T99", writer: "ghost", paths: ["codepuppy-desktop/apps/desktop/src/bindings/conversation.rs"] }] },
  }), "unknown-task")
  expectErr(() => analyzeTask(realWs(), "T15", {
    activeDispatch: {
      source: "stale.json",
      revision: "0000000000",
      active: [{ task: "T15", writer: "message-identity", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"] }],
    },
  }), "stale-source")
  expectErr(() => analyzeTask(realWs(), "T15", {
    activeDispatch: {
      source: "stale-entry.json",
      active: [{ task: "T15", writer: "message-identity", revision: "1111111111", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"] }],
    },
  }), "stale-source")

  // (h) Codex A counterexamples: stale handoff revision counts as none; single-file handoff never lifts whole-dir overlap;
  //     task-ID handoff never widens across multiple writers; missing task record -> not-checked (never disjoint);
  //     relative `./` path normalizes; duplicate identical writer record merges; 4 full-SHA handoffs stay <= 6,000 chars.
  const fullRev = "49e37ad911000000000000000000000000000000"
  const revWs = buildTaskWorkspace(realFiles(), baseTaskInputs, fullRev, { repoRoot })
  const sendPath = "codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"
  const convDir = "codepuppy-desktop/apps/desktop/src/application/conversation"

  // Stale handoff revision counts as none -> both directions remain conflict.
  const staleHandoff: ActiveDispatchRecord = {
    source: "stale-handoff.json",
    active: [
      { task: "T15", writer: "message-identity", revision: fullRev, paths: [sendPath] },
      { task: "T16", writer: "policy-rest", revision: fullRev, paths: [sendPath] },
    ],
    handoffs: [{ path: sendPath, from: "message-identity", to: "policy-rest", revision: "917a9fd839" }],
  }
  for (const tid of ["T15", "T16"]) {
    expect(analyzeTask(revWs, tid, { activeDispatch: staleHandoff }).shared_files.active_writers.status).toBe("conflict")
  }

  // Single-file handoff does NOT lift whole-directory overlap.
  const partialDirHandoff: ActiveDispatchRecord = {
    source: "dir-handoff.json",
    active: [
      { task: "T15", writer: "message-identity", revision: fullRev, paths: [convDir] },
      { task: "T16", writer: "policy-rest", revision: fullRev, paths: [convDir] },
    ],
    handoffs: [{ path: sendPath, from: "message-identity", to: "policy-rest", revision: fullRev }],
  }
  for (const tid of ["T15", "T16"]) {
    expect(analyzeTask(revWs, tid, { activeDispatch: partialDirHandoff }).shared_files.active_writers.status).toBe("conflict")
  }

  // Task-ID handoff with two writers on T15 lifts neither; writer-specific handoff lifts only the handed pair.
  const threeWritersBase: ActiveDispatchRecord["active"] = [
    { task: "T15", writer: "message-identity", revision: fullRev, paths: [sendPath] },
    { task: "T15", writer: "session-drafts", revision: fullRev, paths: [sendPath] },
    { task: "T16", writer: "policy-rest", revision: fullRev, paths: [sendPath] },
  ]
  expect(analyzeTask(revWs, "T16", {
    activeDispatch: { active: threeWritersBase, handoffs: [{ path: sendPath, from: "T15", to: "T16", revision: fullRev }] },
  }).shared_files.active_writers.status).toBe("conflict")
  const namedPair = analyzeTask(revWs, "T16", {
    activeDispatch: { active: threeWritersBase, handoffs: [{ path: sendPath, from: "message-identity", to: "policy-rest", revision: fullRev }] },
  })
  expect(namedPair.shared_files.active_writers.status).toBe("conflict")
  expect(namedPair.shared_files.active_writers.conflicts.map(c => c.writer)).toEqual(["session-drafts"])

  // Missing queried task record (or empty active[]) -> not-checked with gap, NEVER disjoint.
  for (const rec of [{ active: [{ task: "T15", writer: "message-identity", paths: [sendPath] }] }, { active: [] }] as ActiveDispatchRecord[]) {
    const missingSelf = analyzeTask(revWs, "T16", { activeDispatch: rec })
    expect(missingSelf.shared_files.active_writers.status).toBe("not-checked")
    expect(missingSelf.gaps).toContainEqual(expect.objectContaining({ kind: "active-writers-not-checked" }))
  }

  // Relative `./` path normalizes once at record read -> conflict in both directions.
  const dotPathDispatch: ActiveDispatchRecord = {
    active: [
      { task: "T15", writer: "message-identity", paths: [sendPath] },
      { task: "T16", writer: "policy-rest", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/./sending.rs"] },
    ],
  }
  for (const tid of ["T15", "T16"]) {
    expect(analyzeTask(revWs, tid, { activeDispatch: dotPathDispatch }).shared_files.active_writers.status).toBe("conflict")
  }

  // Duplicate identical writer record merges into one writer (no self-conflict).
  const dupSelf = analyzeTask(revWs, "T15", {
    activeDispatch: {
      active: [
        { task: "T15", writer: "message-identity", revision: fullRev, paths: [sendPath] },
        { task: "T15", writer: "message-identity", revision: fullRev, paths: [sendPath] },
      ],
    },
  })
  expect(dupSelf.shared_files.active_writers.status).toBe("disjoint")

  // 4 full-SHA handoffs stay <= 6,000 chars AND <= 40 lines by real formatted length, each handoff printed once.
  const fourPaths = ["sending.rs", "composer.rs", "inspect.rs", "unsent.rs"].map(f => `${convDir}/${f}`)
  const fourResult = analyzeTask(revWs, "T15", {
    activeDispatch: {
      revision: fullRev,
      active: [
        { task: "T15", writer: "message-identity", revision: fullRev, paths: fourPaths },
        { task: "T16", writer: "policy-rest", revision: fullRev, paths: fourPaths },
      ],
      handoffs: fourPaths.map(path => ({ path, from: "message-identity", to: "policy-rest", revision: fullRev })),
    },
  })
  const fourCompact = compactTask(fourResult)
  expect("handoffs_applied" in fourCompact.shared_files.active_writers).toBe(false)
  for (const p of fourPaths) expect(fourCompact.shared_files.handoffs).toContainEqual(expect.objectContaining({ path: p }))
  const fourText = formatCompactJson({ cargoMetadata: "verified", ...fourCompact })
  expect(fourText.length).toBeLessThanOrEqual(6000)
  expect(fourText.split("\n").length).toBeLessThanOrEqual(40)
})
