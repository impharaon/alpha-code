// Fast gate cases for `impact.ts --port` (T01/T04, U-38 track 3):
//   1. Three real-codebase samples: `CredentialSealer`, `Ports::persist_policy`, `Ports::record_decision_state`.
//   2. Distinguishing real use, journal-only, no use, and test-only wiring, with no double counting across layers.
//   3. Tri-state separation (`known`, `unknown`, `proven-wrong`) where boxed closures and macros stay `unknown`
//      with file:line (never "no consumer", never "allowed") and observed calls never grant permission.
//   4. Five counterexamples: test-only consumer, port nobody calls, second final writer, wrong registration, unknown path.
//   5. `--compact` output stays valid JSON within 40 lines per port.
import { expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { join } from "node:path"
import architecture from "./baseline/architecture.json"
import capabilityWiring from "./baseline/capability-wiring.json"
import catalog from "./baseline/contracts.json"
import moduleStandards from "./baseline/module-standards.json"
import lock from "./baseline/source.lock.json"
import {
  analyzePort,
  buildWorkspaceModel,
  compactPort,
  formatCompactJson,
  type ImpactInputs,
} from "./impact"
import { readWorkspaceSources } from "./rules"

type Tree = Map<string, string>

const repoRoot = join(import.meta.dir, "../..")
const realWorkspaceRoot = join(repoRoot, architecture.workspace)
const hasRealWorkspace = existsSync(join(realWorkspaceRoot, "Cargo.toml"))

const baseInputs: ImpactInputs = {
  policy: architecture,
  contracts: catalog.contracts,
  moduleStandards,
  capabilityWiring,
  snapshot: lock.commit,
}

let cachedRealTree: Tree | undefined
const realTree = () => (cachedRealTree ??= readWorkspaceSources(realWorkspaceRoot))
let cachedRealModel: ReturnType<typeof buildWorkspaceModel> | undefined
const baseRealModel = () => (cachedRealModel ??= buildWorkspaceModel(realTree(), baseInputs, "test-head"))
const withInputs = (inputs: ImpactInputs) => ({ ...baseRealModel(), inputs })

// An expected place is read from the source by its text, never from the tool: a line that another change moved keeps its
// case, while a wrong file, a wrong line, a lost text or a second one does not.
const linesOf = (file: string, text: string) =>
  (realTree().get(file) ?? "").split("\n").flatMap((line, index) => (line.includes(text) ? [index + 1] : []))
function placeOf(file: string, text: string): { file: string; line: number } {
  const lines = linesOf(file, text)
  if (lines.length !== 1) throw new Error(`impact-ports.cases: ${file} holds this text ${lines.length} times, not once: ${text}`)
  return { file, line: lines[0]! }
}

function cloneTree(tree: Tree): Tree {
  return new Map(tree)
}

function editFile(tree: Tree, file: string, before: string, after: string): Tree {
  const next = cloneTree(tree)
  const raw = next.get(file)
  if (!raw || !raw.includes(before)) throw new Error(`impact-ports.cases: missing target in ${file}: ${before}`)
  next.set(file, raw.replace(before, after))
  return next
}

function appendFile(tree: Tree, file: string, extra: string): Tree {
  const next = cloneTree(tree)
  next.set(file, (next.get(file) ?? "") + "\n" + extra + "\n")
  return next
}

function compactReport(result: ReturnType<typeof analyzePort>) {
  const text = formatCompactJson({ cargoMetadata: "verified", ...compactPort(result) })
  const parsed = JSON.parse(text)
  return { text, lines: text.split("\n"), parsed }
}

test.if(hasRealWorkspace)("impact --port sample 1: CredentialSealer truth (account defines, platform implements, storage for account and packages + wallet partition use, connectors do not)", () => {
  const impact = analyzePort(baseRealModel(), "codepuppy-account::CredentialSealer")

  expect(impact.definition).toMatchObject({
    package: "codepuppy-account",
    kind: "trait",
    definesMember: true,
    at: placeOf("crates/codepuppy-account/src/sealing.rs", "pub trait CredentialSealer: Send + Sync {"),
    methods: ["seal", "open", "open_many"],
  })
  expect(impact.revision).toEqual({ snapshot: lock.commit, workspace: "test-head" })

  // Production implementers: PlatformCredentialSealer [real] in platform, UnavailableSealer [no-op] in account.
  expect(impact.implementers).toEqual(expect.arrayContaining([
    expect.objectContaining({
      package: "codepuppy-platform",
      type: "PlatformCredentialSealer",
      role: "provider",
      mode: "real",
      at: placeOf("crates/codepuppy-platform/src/credentials.rs", "impl CredentialSealer for PlatformCredentialSealer {"),
    }),
    expect.objectContaining({
      package: "codepuppy-account",
      type: "UnavailableSealer",
      role: "definer",
      mode: "no-op",
      at: placeOf("crates/codepuppy-account/src/sealing.rs", "impl CredentialSealer for UnavailableSealer {"),
    }),
  ]))

  // Real production consumers: storage (account_store, packages_db) AND platform (wallet partition), NOT account and NOT connectors.
  const consumers = impact.consumer.observed.map(item => item.package).sort()
  expect(consumers).toEqual(["codepuppy-platform", "codepuppy-storage"])
  expect(impact.consumer.observed.find(item => item.package === "codepuppy-storage")?.at).toEqual([
    placeOf("crates/codepuppy-storage/src/account_store.rs", "self.sealer.seal("),
    placeOf("crates/codepuppy-storage/src/account_store.rs", "self.sealer.open("),
    placeOf("crates/codepuppy-storage/src/packages_db.rs", "self.sealer.seal("),
    placeOf("crates/codepuppy-storage/src/packages_db.rs", "sealer.open_many(&"),
  ])
  expect(impact.consumer.observed.find(item => item.package === "codepuppy-platform")?.at).toEqual([
    placeOf("crates/codepuppy-platform/src/web_surface/partitioned.rs", "sealer.open(&sealed)"),
    placeOf("crates/codepuppy-platform/src/web_surface/partitioned.rs", "self.sealer_for(handle, partition)?.seal("),
  ])
  expect(consumers).not.toContain("codepuppy-account")
  expect(consumers).not.toContain("codepuppy-extensions")

  // Wiring separates real production wiring (built AND handed on), dev/fallback UnavailableSealer, and test-only impls.
  // The account and the packages each have a sealer of their own, and every partition of the wallet has one.
  expect(impact.wiring).toContainEqual(expect.objectContaining({
    mode: "real",
    handedOn: true,
    package: "codepuppy-desktop",
    implType: "PlatformCredentialSealer",
    at: placeOf("apps/desktop/src/composition/production.rs", "Ok(Arc::new(PlatformCredentialSealer::new(Arc::new(keys), label, Arc::clone(&seams.secrets))))"),
  }))
  expect(impact.wiring).toContainEqual(expect.objectContaining({
    mode: "real",
    handedOn: true,
    package: "codepuppy-desktop",
    implType: "PlatformCredentialSealer",
    at: placeOf("apps/desktop/src/composition/production.rs", "let sealer = PlatformCredentialSealer::new(Arc::new(keys), label, Arc::clone(&seams.secrets))"),
  }))
  expect(impact.wiring).toContainEqual(expect.objectContaining({
    mode: "real",
    handedOn: true,
    package: "codepuppy-platform",
    implType: "PlatformCredentialSealer",
    at: placeOf("crates/codepuppy-platform/src/web_surface/partitioned.rs", "PlatformCredentialSealer::new(store, label, Arc::new(OsSecretSource))"),
  }))
  expect(impact.wiring).toContainEqual(expect.objectContaining({
    mode: "dev-or-fallback",
    package: "codepuppy-desktop",
    implType: "UnavailableSealer",
  }))
  expect(impact.wiring.some(w => w.mode === "test-only")).toBe(true)

  // Runtime MasterKeyStore dispatch & untracked OS/FS I/O are reported as unknown with file:line, never fabricated prose.
  expect(impact.finalWriters.kind).toBe("unknown")
  expect(impact.finalWriters.compared).toEqual({ file: true, sqlite: "not-compared" })
  expect(impact.finalWriters.targets).toContainEqual(expect.objectContaining({
    package: "codepuppy-platform",
    binding: "declared",
    at: placeOf("crates/codepuppy-platform/src/credentials.rs", "std::fs::hard_link(&staging, &target)"),
  }))
  expect(JSON.stringify(impact.finalWriters)).not.toContain("in-memory in wallet partition")
  expect(impact.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "runtime-dispatch",
    at: placeOf("crates/codepuppy-platform/src/credentials.rs", "self.store.load_or_create_key(&self.label, self.source.as_ref())"),
  }))
  expect(impact.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "untracked-io",
    at: placeOf("crates/codepuppy-platform/src/credentials.rs", "std::fs::hard_link(&staging, &target)"),
  }))

  // With ddb958e1d445, CredentialSealer declares definedBy=account, consumers=[storage, platform], consumerUses=[account_store, packages_db, web_surface/partitioned].
  expect(impact.allowed.registeredDefiner).toBe("codepuppy-account")
  expect(impact.allowed.registeredConsumers).toEqual(["codepuppy-storage", "codepuppy-platform"])
  expect(impact.verdict.provenWrong).toEqual([])
  expect(impact.verdict.status).toBe("unknown")
  // Corrupting consumers/consumerUses (e.g. legacy consumer=codepuppy-account or dropping packages_db) immediately turns proven-wrong.
  const staleRegInputs: ImpactInputs = {
    ...baseInputs,
    moduleStandards: {
      ...baseInputs.moduleStandards,
      portTargets: baseInputs.moduleStandards.portTargets.map(item =>
        item.symbol === "CredentialSealer" ? { symbol: "CredentialSealer", consumer: "codepuppy-account", provider: "codepuppy-platform" } : item,
      ) as typeof baseInputs.moduleStandards.portTargets,
    },
  }
  const staleReg = analyzePort(withInputs(staleRegInputs), "codepuppy-account::CredentialSealer")
  expect(staleReg.verdict.status).toBe("proven-wrong")
  expect(staleReg.verdict.provenWrong.map(w => w.kind).sort()).toEqual([
    "consumer-not-observed",
    "consumer-not-targeted",
    "consumer-not-targeted",
  ])
  const missingUseInputs: ImpactInputs = {
    ...baseInputs,
    moduleStandards: {
      ...baseInputs.moduleStandards,
      portTargets: baseInputs.moduleStandards.portTargets.map(item =>
        item.symbol === "CredentialSealer"
          ? { ...item, consumerUses: { "codepuppy-storage": ["account_store"], "codepuppy-platform": ["web_surface/partitioned"] } }
          : item,
      ) as typeof baseInputs.moduleStandards.portTargets,
    },
  }
  const missingUse = analyzePort(withInputs(missingUseInputs), "codepuppy-account::CredentialSealer")
  expect(missingUse.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "consumer-use-not-targeted" }))
  // Unknowns are not doubled into `difference`.
  expect(impact.difference.some(d => d.kind === "path-unknown")).toBe(false)

  // Compact view stays <= 40 lines AND <= 6,000 chars, restores contracts, and full report fails the char cap.
  const compact = compactReport(impact)
  expect(compact.lines.length).toBeLessThanOrEqual(40)
  expect(compact.text.length).toBeLessThanOrEqual(6000)
  expect(compact.parsed.contracts).toEqual(impact.contracts.map(c => c.name))
  expect(formatCompactJson({ cargoMetadata: "verified", ...impact }).length).toBeGreaterThan(6000)
})

test.if(hasRealWorkspace)("impact --port sample 2: Ports::persist_policy truth (permissions -> DeskPorts -> egress.remember | stores.save_rules)", () => {
  const impact = analyzePort(baseRealModel(), "codepuppy-permissions::Ports::persist_policy")

  expect(impact.definition).toMatchObject({
    package: "codepuppy-permissions",
    kind: "trait",
    definesMember: true,
    at: placeOf("crates/codepuppy-permissions/src/lib.rs", "pub trait Ports: Send + Sync {"),
    methods: ["persist_policy"],
  })
  expect(impact.usage).toBe("real")
  expect(impact.consumer.observed.map(c => c.package)).toEqual(["codepuppy-permissions"])
  expect(impact.consumer.observed[0]!.at).toEqual([placeOf("crates/codepuppy-permissions/src/lib.rs", "ports.persist_policy(scope, fingerprint)")])

  // Three host impls told apart: DeskPorts [real], JournalOnly [journal-only], NoPorts [no-op].
  expect(impact.implementers.map(i => `${i.type}:${i.mode}`).sort()).toEqual([
    "DeskPorts:real",
    "JournalOnly:journal-only",
    "NoPorts:no-op",
  ])

  const desk = impact.delegation.find(d => d.type === "DeskPorts")!
  expect(desk.forMethod).toBe("delegates")
  expect(desk.hops.map(h => h.to)).toEqual(expect.arrayContaining([
    "codepuppy_desktop::application::approval_desk::EgressDesk::remember",
    "codepuppy_desktop::application::approval_desk::EgressDesk::save_sites",
    "codepuppy_storage::domain_stores::PolicyJsonStores::save_rules",
    "codepuppy_storage::domain_stores::PolicyJsonStores::commit_rules",
    "codepuppy_storage::domain_stores::PolicyJsonStores::commit",
  ]))
  expect(desk.guards.map(g => g.outcome).sort()).toEqual(["no-write", "refuses"])
  expect(impact.delegation.find(d => d.type === "NoPorts")?.forMethod).toBe("refuses")
  expect(impact.delegation.find(d => d.type === "JournalOnly")?.forMethod).toBe("refuses")

  // Two persisted documents read through DocumentFile::commit -> write_durable, plus EngineToolPolicySave::save_tool_policy
  // (engine RPC via closure at approvals.rs:54) honestly flagged as opaque-delegation unknown.
  expect(impact.finalWriters.kind).toBe("unknown")
  expect(impact.finalWriters.compared).toEqual({ file: true, sqlite: "not-compared" })
  expect(impact.finalWriters.conflicts).toEqual([])
  expect(impact.finalWriters.targets.map(w => ({
    package: w.package,
    type: w.type,
    method: w.method,
    binding: w.binding,
    path: w.path,
    owner: w.owner,
    at: w.at,
  })).sort((a, b) => (a.path ?? "").localeCompare(b.path ?? ""))).toEqual([
    { package: "codepuppy-storage", type: "DocumentFile", method: "commit", binding: "direct", path: "state/egress/sites.json", owner: "codepuppy-permissions", at: placeOf("crates/codepuppy-storage/src/domain_stores.rs", "write_durable(&self.path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())") },
    { package: "codepuppy-storage", type: "DocumentFile", method: "commit", binding: "direct", path: "state/policy/capability-rules.json", owner: "codepuppy-permissions", at: placeOf("crates/codepuppy-storage/src/domain_stores.rs", "write_durable(&self.path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())") },
  ])
  expect(impact.provider.delegated.map(p => `${p.package}::${p.type}`)).toContain("codepuppy-storage::PolicyJsonStores")
  expect(impact.verdict.status).toBe("unknown")
  // Remembering an address also names the open fences and tells the engine that hears: both leave through a port and a
  // callback the query does not follow, and it says so with their places.
  expect(impact.verdict.unknown).toEqual([
    expect.objectContaining({
      kind: "opaque-delegation",
      at: placeOf("apps/desktop/src/application/approval_desk.rs", "proxy_identity(proxy.current_fence())"),
    }),
    expect.objectContaining({
      kind: "boxed-closure",
      at: placeOf("apps/desktop/src/application/approval_desk.rs", "tell(notice);"),
    }),
    expect.objectContaining({
      kind: "opaque-delegation",
      at: placeOf("apps/desktop/src/application/approvals.rs", ".map(|engine| engine.save_tool_rule(demand, directory, of, record))"),
    }),
  ])
  expect(impact.verdict.provenWrong).toEqual([])
  const compact = compactReport(impact)
  expect(compact.lines.length).toBeLessThanOrEqual(40)
  expect(compact.text.length).toBeLessThanOrEqual(6000)
  expect(compact.parsed.contracts).toEqual(impact.contracts.map(c => c.name))
  expect(formatCompactJson({ cargoMetadata: "verified", ...impact }).length).toBeGreaterThan(6000)
})

test.if(hasRealWorkspace)("impact --port sample 3: Ports::record_decision_state truth (host -> JournalState -> ApprovalDecisionJournalStore, no double count)", () => {
  const impact = analyzePort(baseRealModel(), "codepuppy-permissions::Ports::record_decision_state")

  expect(impact.usage).toBe("real")
  expect(impact.allowed.registeredImplementedBy).toBe("codepuppy-desktop")
  expect(impact.consumer.observed.map(c => c.package)).toEqual(["codepuppy-permissions"])
  const libCalls = linesOf("crates/codepuppy-permissions/src/lib.rs", ".record_decision_state(")
  const fenceCalls = linesOf("crates/codepuppy-permissions/src/directory_fence.rs", ".record_decision_state(")
  expect(libCalls).toHaveLength(7)
  expect(fenceCalls.length).toBeGreaterThan(0)
  expect(impact.consumer.observed[0]!.at).toEqual([
    ...fenceCalls.map(line => ({ file: "crates/codepuppy-permissions/src/directory_fence.rs", line })),
    ...libCalls.map(line => ({ file: "crates/codepuppy-permissions/src/lib.rs", line })),
  ])

  // Real, journal-only, no-op, and test-only wiring are all told apart.
  const wiringModes = new Set(impact.wiring.map(w => w.mode))
  expect(wiringModes).toEqual(new Set(["real", "journal-only", "no-op", "test-only"]))

  // DeskPorts and JournalOnly both delegate through JournalState::record -> ApprovalDecisionJournalStore (record & clear).
  for (const name of ["DeskPorts", "JournalOnly"]) {
    const entry = impact.delegation.find(d => d.type === name)!
    expect(entry.forMethod).toBe("delegates")
    expect(entry.hops.map(h => h.to)).toEqual(expect.arrayContaining([
      "codepuppy_desktop::application::approval_desk::JournalState::record",
      "codepuppy_storage::approval_journal::ApprovalDecisionJournalStore::record",
      "codepuppy_storage::approval_journal::ApprovalDecisionJournalStore::clear",
      "codepuppy_storage::approval_journal::ApprovalDecisionJournalStore::change",
    ]))
    expect(entry.guards.some(g => g.outcome === "in-memory-fallback")).toBe(true)
  }
  expect(impact.delegation.find(d => d.type === "NoPorts")?.forMethod).toBe("refuses")

  // Final writer is deduplicated to ONE storage writer while keeping EVERY source branch (both record -> change AND clear -> change).
  expect(impact.finalWriters.kind).toBe("writes")
  expect(impact.finalWriters.compared).toEqual({ file: true, sqlite: "not-compared" })
  expect(impact.finalWriters.conflicts).toEqual([])
  expect(impact.finalWriters.targets).toHaveLength(1)
  expect(impact.finalWriters.targets[0]).toMatchObject({
    package: "codepuppy-storage",
    type: "ApprovalDecisionJournalStore",
    binding: "direct",
    path: "state/fence/decisions.json",
  })
  expect(impact.finalWriters.targets[0]!.via.sort()).toEqual([
    "DeskPorts::record_decision_state -> JournalState::record -> ApprovalDecisionJournalStore::clear -> ApprovalDecisionJournalStore::change",
    "DeskPorts::record_decision_state -> JournalState::record -> ApprovalDecisionJournalStore::record -> ApprovalDecisionJournalStore::change",
    "JournalOnly::record_decision_state -> JournalState::record -> ApprovalDecisionJournalStore::clear -> ApprovalDecisionJournalStore::change",
    "JournalOnly::record_decision_state -> JournalState::record -> ApprovalDecisionJournalStore::record -> ApprovalDecisionJournalStore::change",
  ])
  expect(impact.verdict.status).toBe("known")
  expect(impact.verdict.unknown).toEqual([])
  expect(impact.verdict.provenWrong).toEqual([])
  const compact = compactReport(impact)
  expect(compact.lines.length).toBeLessThanOrEqual(40)
  expect(compact.text.length).toBeLessThanOrEqual(6000)
  expect(compact.parsed.contracts).toEqual(impact.contracts.map(c => c.name))
  expect(formatCompactJson({ cargoMetadata: "verified", ...impact }).length).toBeGreaterThan(6000)
})

test.if(hasRealWorkspace)("impact --port counterexample 1: a consumer that exists only in a test asserts calls+line and separates type-only naming", () => {
  const engineFile = "crates/codepuppy-engine/src/lib.rs"
  const baseLines = (realTree().get(engineFile) ?? "").split("\n").length
  const withTestOnly = appendFile(
    realTree(),
    engineFile,
    `#[cfg(test)]
mod port_test_only_consumer {
    use codepuppy_permissions::Ports;
    fn only_in_test(ports: &dyn Ports, scope: &codepuppy_contracts::entities::ApprovalScope, fp: &codepuppy_contracts::entities::PermissionFingerprint) {
        let _ = ports.persist_policy(scope, fp);
    }
}`,
  )
  const expectedCallLine = baseLines + 5
  const impact = analyzePort(buildWorkspaceModel(withTestOnly, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(impact.consumer.observed.map(c => c.package)).toEqual(["codepuppy-permissions"])
  const engineEntry = impact.consumer.testOnly.find(c => c.package === "codepuppy-engine")
  expect(engineEntry?.kinds).toContain("calls")
  expect(engineEntry?.at).toContainEqual({ file: engineFile, line: expectedCallLine })
  expect(impact.testUses).toContainEqual(expect.objectContaining({ file: engineFile, line: expectedCallLine, kind: "calls" }))
  expect(impact.verdict.provenWrong.some(w => w.kind === "consumer-not-targeted")).toBe(false)

  // Control: test code that ONLY names `&dyn Ports` without calling persist_policy must NOT report kind `calls`.
  const typeOnly = appendFile(
    realTree(),
    engineFile,
    `#[cfg(test)]
mod port_test_type_only {
    use codepuppy_permissions::Ports;
    fn names_only(_ports: &dyn Ports) {}
}`,
  )
  const impactTypeOnly = analyzePort(buildWorkspaceModel(typeOnly, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  const typeOnlyEntry = impactTypeOnly.consumer.testOnly.find(c => c.package === "codepuppy-engine")
  expect(typeOnlyEntry?.kinds).toEqual(["names"])
  expect(typeOnlyEntry?.kinds).not.toContain("calls")

  // Removing the sole production call leaves ONLY test consumers -> must report test-only / no-production-consumer.
  const noProdCall = editFile(
    withTestOnly,
    "crates/codepuppy-permissions/src/lib.rs",
    "match ports.persist_policy(scope, fingerprint) {",
    "match Ok(()) {",
  )
  const impactNoProd = analyzePort(buildWorkspaceModel(noProdCall, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(impactNoProd.consumer.observed).toEqual([])
  expect(impactNoProd.usage).toBe("test-only")
  expect(impactNoProd.verdict.status).toBe("proven-wrong")
  expect(impactNoProd.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "no-production-consumer" }))
})

test.if(hasRealWorkspace)("impact --port counterexample 2: a port nobody calls is flagged as no-production-consumer and none", () => {
  let tree = appendFile(
    realTree(),
    "crates/codepuppy-permissions/src/lib.rs",
    `pub trait UnusedAuditPort: Send + Sync {
    fn record_unused(&self) -> Result<(), ()>;
}`,
  )
  tree = appendFile(
    tree,
    "crates/codepuppy-storage/src/lib.rs",
    `pub struct UnusedAuditStore;
impl codepuppy_permissions::UnusedAuditPort for UnusedAuditStore {
    fn record_unused(&self) -> Result<(), ()> {
        Ok(())
    }
}`,
  )
  const inputs: ImpactInputs = {
    ...baseInputs,
    moduleStandards: {
      ...baseInputs.moduleStandards,
      portTargets: [
        ...baseInputs.moduleStandards.portTargets,
        { symbol: "UnusedAuditPort", consumer: "codepuppy-permissions", provider: "codepuppy-storage" },
      ],
    },
  }
  const impact = analyzePort(buildWorkspaceModel(tree, inputs), "codepuppy-permissions::UnusedAuditPort")
  expect(impact.consumer.observed).toEqual([])
  expect(impact.usage).toBe("none")
  expect(impact.finalWriters.kind).toBe("none")
  expect(impact.verdict.status).toBe("proven-wrong")
  expect(impact.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "no-production-consumer" }))
})

test.if(hasRealWorkspace)("impact --port counterexample 3: a second final writer or wrong partition is caught as proven-wrong", () => {
  // (a) A second final writer in codepuppy-storage writing directly to LayoutKey::PolicyCapabilityRules.
  const secondWriterTree = appendFile(
    realTree(),
    "crates/codepuppy-storage/src/policy_repository.rs",
    `pub struct ShadowPolicyWriter {
    path: std::path::PathBuf,
    hardening: std::sync::Arc<dyn crate::io::WriteHardening>,
}
impl ShadowPolicyWriter {
    pub fn new(layout: &codepuppy_contracts::layout::ResolvedDataLayout, hardening: std::sync::Arc<dyn crate::io::WriteHardening>) -> Self {
        Self { path: layout.path(codepuppy_contracts::layout::LayoutKey::PolicyCapabilityRules).to_path_buf(), hardening }
    }
    pub fn write_shadow(&self, bytes: &[u8]) -> Result<(), codepuppy_contracts::primitives::MutationFailure<codepuppy_contracts::storage::StorageFailure>> {
        crate::io::write_durable(&self.path, bytes, codepuppy_contracts::storage::Confidentiality::OwnerOnly, self.hardening.as_ref())
    }
}`,
  )
  const conflict = analyzePort(buildWorkspaceModel(secondWriterTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(conflict.verdict.status).toBe("proven-wrong")
  expect(conflict.finalWriters.conflicts).toHaveLength(1)
  expect(conflict.finalWriters.conflicts[0]!.target).toBe("state/policy/capability-rules.json")
  expect(conflict.finalWriters.conflicts[0]!.writers.map(w => w.type).sort()).toEqual([
    "PolicyJsonStores",
    "ShadowPolicyWriter",
  ])
  expect(conflict.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "second-final-writer" }))

  // (b) DeskPorts writing to a partition owned by another domain (LayoutKey::Settings -> codepuppy-settings).
  const wrongPartitionTree = editFile(
    realTree(),
    "apps/desktop/src/application/approval_desk.rs",
    "self.stores.save_rules(&partitions, &rules)",
    "codepuppy_storage::write_durable(self.stores.path(PolicyDocument::CapabilityRules), b\"{}\", codepuppy_contracts::storage::Confidentiality::OwnerOnly, &crate::composition::PlatformWriteHardening)\n            .and_then(|_| codepuppy_storage::write_durable(&std::path::PathBuf::from(codepuppy_storage::relative_path(codepuppy_contracts::layout::LayoutKey::Settings)), b\"{}\", codepuppy_contracts::storage::Confidentiality::OwnerOnly, &crate::composition::PlatformWriteHardening))",
  )
  const wrongPart = analyzePort(buildWorkspaceModel(wrongPartitionTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(wrongPart.verdict.status).toBe("proven-wrong")
  expect(wrongPart.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "writer-not-owned" }))

  // (c) Second final writer through a 1-step workspace wrapper (`DocumentFile::commit` on `ExtensionRuntimeSnapshotStore`).
  const wrapperConflictTree = editFile(
    realTree(),
    "crates/codepuppy-storage/src/domain_stores.rs",
    "layout.path(LayoutKey::RuntimeSnapshot)",
    "layout.path(LayoutKey::PolicyCapabilityRules)",
  )
  const wrapperConflict = analyzePort(buildWorkspaceModel(wrapperConflictTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(wrapperConflict.verdict.status).toBe("proven-wrong")
  expect(wrapperConflict.finalWriters.compared).toEqual({ file: true, sqlite: "not-compared" })
  expect(wrapperConflict.finalWriters.conflicts).toHaveLength(1)
  expect(wrapperConflict.finalWriters.conflicts[0]!.target).toBe("state/policy/capability-rules.json")
  expect(wrapperConflict.finalWriters.conflicts[0]!.writers.map(w => w.type).sort()).toEqual([
    "ExtensionRuntimeSnapshotStore",
    "PolicyJsonStores",
  ])
  expect(wrapperConflict.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "second-final-writer" }))
})

test.if(hasRealWorkspace)("impact --port counterexample 4: wrong registration is proven-wrong and observed calls never become permission", () => {
  // (a) Wrong provider in module-standards.json (claims codepuppy-platform instead of codepuppy-storage).
  const wrongProviderInputs: ImpactInputs = {
    ...baseInputs,
    moduleStandards: {
      ...baseInputs.moduleStandards,
      portTargets: baseInputs.moduleStandards.portTargets.map(item =>
        item.symbol === "Ports::record_decision_state" && item.consumer === "codepuppy-permissions"
          ? { ...item, provider: "codepuppy-platform" }
          : item,
      ) as typeof baseInputs.moduleStandards.portTargets,
    },
  }
  const wrongProvider = analyzePort(withInputs(wrongProviderInputs), "codepuppy-permissions::Ports::record_decision_state")
  expect(wrongProvider.verdict.status).toBe("proven-wrong")
  expect(wrongProvider.verdict.provenWrong.map(w => w.kind).sort()).toEqual([
    "provider-not-observed",
    "provider-not-targeted",
  ])

  // (b) Wrong consumer in module-standards.json (claims codepuppy-models for settings port).
  const wrongConsumerInputs: ImpactInputs = {
    ...baseInputs,
    moduleStandards: {
      ...baseInputs.moduleStandards,
      portTargets: baseInputs.moduleStandards.portTargets.map(item =>
        item.symbol === "Ports::commit_document" && item.consumer === "codepuppy-settings"
          ? { ...item, consumer: "codepuppy-models" }
          : item,
      ),
    },
  }
  const wrongConsumer = analyzePort(withInputs(wrongConsumerInputs), "codepuppy-settings::Ports::commit_document")
  expect(wrongConsumer.verdict.status).toBe("proven-wrong")
  expect(wrongConsumer.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "wrong-registration" }))

  // (c) An unauthorized caller added in codepuppy-engine never becomes allowed in `allowed.registeredConsumer`.
  const extraCallerTree = appendFile(
    realTree(),
    "crates/codepuppy-engine/src/lib.rs",
    `pub fn sneak_persist(ports: &dyn codepuppy_permissions::Ports, scope: &codepuppy_contracts::entities::ApprovalScope, fp: &codepuppy_contracts::entities::PermissionFingerprint) {
    let _ = ports.persist_policy(scope, fp);
}`,
  )
  const extraCaller = analyzePort(buildWorkspaceModel(extraCallerTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(extraCaller.consumer.observed.map(c => c.package).sort()).toEqual(["codepuppy-engine", "codepuppy-permissions"])
  expect(extraCaller.allowed.registeredConsumer).toBe("codepuppy-permissions")
  expect(extraCaller.verdict.status).toBe("proven-wrong")
  expect(extraCaller.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "consumer-not-targeted" }))
})

test.if(hasRealWorkspace)("impact --port counterexample 5a: boxed closure paths stay unknown with file:line, never no-consumer and never allowed", () => {
  // (a) Boxed closure on consumer side: replacing the direct call with a Box<dyn Fn(&dyn Ports)> call.
  const boxedConsumerTree = editFile(
    realTree(),
    "crates/codepuppy-permissions/src/lib.rs",
    "match ports.persist_policy(scope, fingerprint) {",
    "let dispatch: Box<dyn Fn(&dyn Ports)> = Box::new(|_| {}); dispatch(ports); match Ok(()) {",
  )
  const boxedConsumer = analyzePort(buildWorkspaceModel(boxedConsumerTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(boxedConsumer.verdict.status).toBe("unknown")
  expect(boxedConsumer.usage).toBe("unknown")
  expect(boxedConsumer.verdict.provenWrong).toEqual([])
  expect(boxedConsumer.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "boxed-closure",
    scope: "consumer",
    package: "codepuppy-permissions",
    at: placeOf("crates/codepuppy-permissions/src/lib.rs", "ports.persist_policy(scope, fingerprint)"),
  }))

  // (b) Boxed closure on delegation side inside DeskPorts::persist_policy.
  const boxedDelegationTree = editFile(
    realTree(),
    "apps/desktop/src/application/approval_desk.rs",
    "self.stores.save_rules(&partitions, &rules)",
    "{ let writer: Box<dyn Fn()> = Box::new(|| {}); writer(); Ok(()) }",
  )
  const boxedDelegation = analyzePort(buildWorkspaceModel(boxedDelegationTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(boxedDelegation.verdict.status).toBe("unknown")
  expect(boxedDelegation.finalWriters.kind).toBe("unknown")
  expect(boxedDelegation.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "boxed-closure",
    scope: "delegation",
    package: "codepuppy-desktop",
    at: placeOf("apps/desktop/src/application/approval_desk.rs", "self.stores.save_rules(&partitions, &rules)"),
  }))

  // (c) Boxed closure in an unregistered crate (codepuppy-engine) stays unknown and never becomes allowed.
  const unregisteredUnknownTree = appendFile(
    realTree(),
    "crates/codepuppy-engine/src/lib.rs",
    `pub fn opaque_forward(ports: &dyn codepuppy_permissions::Ports, f: Box<dyn Fn(&dyn codepuppy_permissions::Ports)>) {
    f(ports);
}`,
  )
  const unregisteredUnknown = analyzePort(buildWorkspaceModel(unregisteredUnknownTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(unregisteredUnknown.verdict.status).toBe("unknown")
  expect(unregisteredUnknown.allowed.registeredConsumer).toBe("codepuppy-permissions")
  expect(unregisteredUnknown.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "boxed-closure",
    scope: "consumer",
    package: "codepuppy-engine",
    at: expect.objectContaining({ file: "crates/codepuppy-engine/src/lib.rs" }),
  }))
})

test.if(hasRealWorkspace)("impact --port counterexample 5b: macro paths stay unknown with file:line, never no-consumer and never allowed", () => {
  // (a) Macro on consumer side: replacing direct call with a workspace macro_rules! call.
  const macroConsumerTree = appendFile(
    editFile(
      realTree(),
      "crates/codepuppy-permissions/src/lib.rs",
      "match ports.persist_policy(scope, fingerprint) {",
      "match invoke_persist!(ports, scope, fingerprint) {",
    ),
    "crates/codepuppy-permissions/src/lib.rs",
    `macro_rules! invoke_persist {
    ($p:expr, $s:expr, $f:expr) => { $p.persist_policy($s, $f) };
}`,
  )
  const macroConsumer = analyzePort(buildWorkspaceModel(macroConsumerTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(macroConsumer.verdict.status).toBe("unknown")
  expect(macroConsumer.usage).toBe("unknown")
  expect(macroConsumer.verdict.provenWrong).toEqual([])
  expect(macroConsumer.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "macro",
    scope: "consumer",
    package: "codepuppy-permissions",
    at: placeOf("crates/codepuppy-permissions/src/lib.rs", "ports.persist_policy(scope, fingerprint)"),
  }))

  // (b) Macro on delegation side inside DeskPorts::record_decision_state.
  const macroDelegationTree = appendFile(
    editFile(
      realTree(),
      "apps/desktop/src/application/approval_desk.rs",
      "journal.record(request, state, self.decision.as_ref())",
      "journal_macro!(journal, request, state)",
    ),
    "apps/desktop/src/application/approval_desk.rs",
    `macro_rules! journal_macro {
    ($j:expr, $r:expr, $s:expr) => { $j.record($r, $s, None) };
}`,
  )
  const macroDelegation = analyzePort(buildWorkspaceModel(macroDelegationTree, baseInputs), "codepuppy-permissions::Ports::record_decision_state")
  expect(macroDelegation.verdict.status).toBe("unknown")
  expect(macroDelegation.finalWriters.kind).toBe("unknown")
  expect(macroDelegation.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "macro",
    scope: "delegation",
    package: "codepuppy-desktop",
    at: placeOf("apps/desktop/src/application/approval_desk.rs", "journal.record(request, state, self.decision.as_ref())"),
  }))
})

test.if(hasRealWorkspace)("impact --port counterexample 5c: std/harmless macro (`dbg!`) wrapping a port call stays unknown with file:line", () => {
  const dbgMacroTree = editFile(
    realTree(),
    "crates/codepuppy-permissions/src/lib.rs",
    "match ports.persist_policy(scope, fingerprint) {",
    "match dbg!(ports.persist_policy(scope, fingerprint)) {",
  )
  const dbgMacro = analyzePort(buildWorkspaceModel(dbgMacroTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(dbgMacro.verdict.status).toBe("unknown")
  expect(dbgMacro.usage).toBe("unknown")
  expect(dbgMacro.verdict.provenWrong).toEqual([])
  expect(dbgMacro.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "macro",
    scope: "consumer",
    at: placeOf("crates/codepuppy-permissions/src/lib.rs", "ports.persist_policy(scope, fingerprint)"),
  }))
})

test.if(hasRealWorkspace)("impact --port counterexample 6a: boxed and named method values stay unknown with file:line", () => {
  for (const binding of [
    "let f = Box::new(<dyn Ports>::persist_policy); match f(ports, scope, fingerprint) {",
    "let f = Ports::persist_policy; match f(ports, scope, fingerprint) {",
  ]) {
    const tree = editFile(
      realTree(),
      "crates/codepuppy-permissions/src/lib.rs",
      "match ports.persist_policy(scope, fingerprint) {",
      binding,
    )
    const res = analyzePort(buildWorkspaceModel(tree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
    expect(res.verdict.status).toBe("unknown")
    expect(res.usage).toBe("unknown")
    expect(res.verdict.provenWrong).toEqual([])
    expect(res.verdict.unknown).toContainEqual(expect.objectContaining({
      kind: "boxed-closure",
      scope: "consumer",
      at: placeOf("crates/codepuppy-permissions/src/lib.rs", "ports.persist_policy(scope, fingerprint)"),
    }))
  }
})

test.if(hasRealWorkspace)("impact --port counterexample 6b: unlisted file/external writes (`fs::rename`, `try_send`) stay unknown with file:line", () => {
  const renameTree = editFile(
    realTree(),
    "apps/desktop/src/application/approval_desk.rs",
    "self.stores.save_rules(&partitions, &rules)",
    "std::fs::rename(\"rules.tmp\", self.stores.path(PolicyDocument::CapabilityRules)).map_err(|_| MutationFailure::definite(StorageFailure::Other))",
  )
  const renameRes = analyzePort(buildWorkspaceModel(renameTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(renameRes.verdict.status).toBe("unknown")
  expect(renameRes.finalWriters.kind).toBe("unknown")
  expect(renameRes.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "untracked-io",
    at: placeOf("apps/desktop/src/application/approval_desk.rs", "self.stores.save_rules(&partitions, &rules)"),
  }))
  const logPort = analyzePort(baseRealModel(), "codepuppy-platform::LogPort::write")
  expect(logPort.finalWriters.kind).toBe("unknown")
  expect(logPort.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "opaque-delegation",
    at: placeOf("crates/codepuppy-platform/src/system/log_files.rs", "if let Err(TrySendError::Full(Order::Line { .. })) = orders.try_send(order)"),
  }))
})

test.if(hasRealWorkspace)("impact --port counterexample 6c: final writer follows actual DocumentFile::commit body and receiver document", () => {
  const noopCommit = analyzePort(buildWorkspaceModel(
    editFile(realTree(), "crates/codepuppy-storage/src/domain_stores.rs", "write_durable(&self.path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())", "Ok(())"),
    baseInputs,
  ), "codepuppy-permissions::Ports::persist_policy")
  expect(noopCommit.finalWriters.targets).toEqual([])
  expect(noopCommit.finalWriters.kind).toBe("unknown")
  expect(noopCommit.finalWriters.targets).toEqual([])

  const wrongDoc = analyzePort(buildWorkspaceModel(
    editFile(realTree(), "crates/codepuppy-storage/src/domain_stores.rs", "self.file(document).commit(bytes)", "self.file(PolicyDocument::EgressSites).commit(bytes)"),
    baseInputs,
  ), "codepuppy-permissions::Ports::persist_policy")
  expect(wrongDoc.finalWriters.targets.map(t => t.path)).toEqual(["state/egress/sites.json"])
})

test.if(hasRealWorkspace)("impact --port counterexample 6d: built-not-handed-on and test-only-wired ports never report real use", () => {
  const notHanded = analyzePort(buildWorkspaceModel(
    editFile(
      realTree(),
      "apps/desktop/src/application/approval_desk.rs",
      "self.service.handle(PermissionsCommand::FenceAdvanced(fence.clone()), &ports, clock).ok();",
      "self.service.handle(PermissionsCommand::FenceAdvanced(fence.clone()), &NoPorts, clock).ok();",
    ),
    baseInputs,
  ), "codepuppy-permissions::Ports::record_decision_state")
  expect(notHanded.wiring.some(w => w.mode === "journal-only")).toBe(false)
  expect(notHanded.wiring).toContainEqual(expect.objectContaining({
    mode: "built-not-handed-on",
    handedOn: false,
    implType: "JournalOnly",
    at: placeOf("apps/desktop/src/application/approval_desk.rs", "let ports = JournalOnly { journal: Arc::clone(&self.journal) };"),
  }))
  expect(notHanded.finalWriters.targets[0]!.via.some(v => v.startsWith("JournalOnly"))).toBe(false)

  const noAccountSealer = editFile(
    realTree(),
    "apps/desktop/src/composition/production.rs",
    "Ok(Arc::new(PlatformCredentialSealer::new(Arc::new(keys), label, Arc::clone(&seams.secrets))))",
    "Err(CompositionError::InvalidStorageRoot(std::path::PathBuf::new()))",
  )
  const noPackageSealer = editFile(
    noAccountSealer,
    "apps/desktop/src/composition/production.rs",
    `let sealer = PlatformCredentialSealer::new(Arc::new(keys), label, Arc::clone(&seams.secrets))
        .with_purpose("package-secrets");
    Ok(Arc::new(sealer))`,
    "Err(CompositionError::InvalidStorageRoot(std::path::PathBuf::new()))",
  )
  const noProdSealer = editFile(
    noPackageSealer,
    "crates/codepuppy-platform/src/web_surface/partitioned.rs",
    `Ok(PlatformCredentialSealer::new(store, label, Arc::new(OsSecretSource)).with_purpose("wallet-session"))`,
    "Err(SealError::Unavailable)",
  )
  // One real sealer left is a real use, whichever it is.
  expect(analyzePort(buildWorkspaceModel(noPackageSealer, baseInputs), "codepuppy-account::CredentialSealer").usage).toBe("real")
  const testWiredOnly = analyzePort(buildWorkspaceModel(noProdSealer, baseInputs), "codepuppy-account::CredentialSealer")
  expect(testWiredOnly.usage).toBe("wired-in-tests-only")
  expect(testWiredOnly.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "wired-in-tests-only" }))
})
