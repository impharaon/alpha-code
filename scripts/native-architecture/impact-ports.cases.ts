// Fast gate cases for `impact.ts --port` (T01/T04, U-38 track 3):
//   1. Three real-codebase samples (`CredentialSealer`, `Ports::persist_policy`, `Ports::record_decision_state`),
//      with every expected location and mutation found through the Rust syntax tree rather than line text.
//   2. Distinguishing real use, journal-only, no use, built-not-handed-on, and test-only wiring, with no double counting.
//   3. Tri-state separation (`known`, `unknown`, `proven-wrong`) where closures, macros, method values, and unlisted writes
//      stay `unknown` with file:line (never "no consumer", never "allowed") and observed calls never grant permission.
//   4. Shape counterexamples run on a self-contained workspace mutated via syntax-tree selectors so incidental line breaks,
//      local renames, or argument reordering in product code cannot break them; plus two explicit proofs on real
//      `approval_desk.rs` (local rename + line break + arg reorder stays green; removing real writer turns red).
//   5. `--compact` output stays valid JSON within 40 lines and 6,000 characters per port.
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
import { findMatchingClose, lexRust, readWorkspaceSources, type RustToken, stripCfgTestTokens } from "./rules"
import { type Expr, readBody } from "./rust-expr"
import { findImpls, implHeader, lineOf, parseItems, type RustItem } from "./rust-items"

type Tree = Map<string, string>
type FnSelector = { file: string; selfType?: string; implTrait?: string; fnName?: string }
type CallSelector = FnSelector & { callee: string; index?: number }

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

function cloneTree(tree: Tree): Tree {
  return new Map(tree)
}

function appendFile(tree: Tree, file: string, extra: string): Tree {
  const next = cloneTree(tree)
  next.set(file, (next.get(file) ?? "") + "\n" + extra + "\n")
  return next
}

function parseProdFile(tree: Tree, file: string, keepTests = false) {
  const raw = tree.get(file)
  if (raw === undefined) throw new Error(`impact-ports.cases: missing file ${file}`)
  const lexed = lexRust(raw, file)
  const tokens = keepTests ? lexed : stripCfgTestTokens(lexed, file)
  const byOffset = new Map<number, number>()
  tokens.forEach((tok, idx) => {
    if (tok.offset !== undefined) byOffset.set(tok.offset, idx)
  })
  return { raw, tokens, byOffset }
}

function traitPlace(tree: Tree, file: string, traitName: string): { file: string; line: number } {
  const { raw, tokens } = parseProdFile(tree, file)
  const hits: RustItem[] = []
  const scan = (from: number, to: number) => {
    for (const item of parseItems(tokens, file, from, to)) {
      if (item.kind === "trait" && item.name === traitName) hits.push(item)
      else if (item.kind === "mod" && item.body) scan(item.body[0] + 1, item.body[1])
    }
  }
  scan(0, tokens.length)
  if (hits.length !== 1) throw new Error(`impact-ports.cases: expected 1 trait ${traitName} in ${file}, got ${hits.length}`)
  return { file, line: lineOf(raw, tokens[hits[0]!.head]!.offset!) }
}

function implPlace(tree: Tree, file: string, traitName: string, selfTypeName: string): { file: string; line: number } {
  const { raw, tokens } = parseProdFile(tree, file)
  const hits = findImpls(tokens, file).filter(item => {
    const h = implHeader(tokens, item)
    return h.trait?.at(-1) === traitName && h.selfType.at(-1) === selfTypeName
  })
  if (hits.length !== 1) throw new Error(`impact-ports.cases: expected 1 impl ${traitName} for ${selfTypeName} in ${file}, got ${hits.length}`)
  return { file, line: lineOf(raw, tokens[hits[0]!.head]!.offset!) }
}

function collectFns(tokens: RustToken[], file: string, sel: Omit<FnSelector, "file">): RustItem[] {
  if (sel.selfType || sel.implTrait) {
    const out: RustItem[] = []
    for (const imp of findImpls(tokens, file)) {
      const h = implHeader(tokens, imp)
      if (sel.selfType && h.selfType.at(-1) !== sel.selfType) continue
      if (sel.implTrait && h.trait?.at(-1) !== sel.implTrait) continue
      for (const item of parseItems(tokens, file, imp.body![0] + 1, imp.body![1])) {
        if (item.kind === "fn" && (!sel.fnName || item.name === sel.fnName)) out.push(item)
      }
    }
    return out
  }
  const out: RustItem[] = []
  const seen = new Set<number>()
  const scanRange = (from: number, to: number) => {
    for (const item of parseItems(tokens, file, from, to)) {
      if (item.kind === "fn" && (!sel.fnName || item.name === sel.fnName) && !seen.has(item.head)) {
        seen.add(item.head)
        out.push(item)
      } else if (item.kind === "mod" && item.body) scanRange(item.body[0] + 1, item.body[1])
    }
  }
  scanRange(0, tokens.length)
  for (const imp of findImpls(tokens, file)) {
    for (const item of parseItems(tokens, file, imp.body![0] + 1, imp.body![1])) {
      if (item.kind === "fn" && (!sel.fnName || item.name === sel.fnName) && !seen.has(item.head)) {
        seen.add(item.head)
        out.push(item)
      }
    }
  }
  return out
}

function walkExpr(expr: Expr, visit: (node: Expr) => void): void {
  visit(expr)
  switch (expr.kind) {
    case "block":
      for (const st of expr.statements) {
        if (st.kind === "let") {
          if (st.value) walkExpr(st.value, visit)
          if (st.otherwise) walkExpr(st.otherwise, visit)
        } else if (st.kind === "expr") walkExpr(st.value, visit)
      }
      if (expr.tail) walkExpr(expr.tail, visit)
      return
    case "if":
      walkExpr(expr.condition, visit)
      walkExpr(expr.then, visit)
      if (expr.otherwise) walkExpr(expr.otherwise, visit)
      return
    case "match":
      walkExpr(expr.scrutinee, visit)
      for (const arm of expr.arms) {
        if (arm.guard) walkExpr(arm.guard, visit)
        walkExpr(arm.body, visit)
      }
      return
    case "call":
      walkExpr(expr.callee, visit)
      expr.args.forEach(a => walkExpr(a, visit))
      return
    case "method":
      walkExpr(expr.receiver, visit)
      expr.args.forEach(a => walkExpr(a, visit))
      return
    case "struct":
      expr.fields.forEach(f => walkExpr(f.value, visit))
      if (expr.base) walkExpr(expr.base, visit)
      return
    case "tuple":
    case "array":
      expr.items.forEach(i => walkExpr(i, visit))
      return
    case "loop":
      expr.parts.forEach(p => walkExpr(p, visit))
      walkExpr(expr.body, visit)
      return
    case "assign":
      walkExpr(expr.target, visit)
      walkExpr(expr.value, visit)
      return
    case "return":
      if (expr.value) walkExpr(expr.value, visit)
      return
    case "try":
    case "lend":
    case "test":
      walkExpr(expr.value, visit)
      return
    case "field":
      walkExpr(expr.receiver, visit)
      return
    case "closure":
      walkExpr(expr.body, visit)
      return
    case "opaque":
      expr.parts.forEach(p => walkExpr(p, visit))
      return
  }
}

function exprByteSpan(tokens: RustToken[], byOffset: Map<number, number>, expr: Expr, file: string): [number, number] {
  const skipAngles = (idx: number) => {
    if (tokens[idx]?.value !== "<") return idx
    let depth = 0
    for (let i = idx; i < tokens.length; i += 1) {
      if (tokens[i]!.value === "<") depth += 1
      else if (tokens[i]!.value === ">" && tokens[i - 1]?.value !== "-" && --depth === 0) return i
    }
    return idx
  }
  const startIdx = (node: Expr): number => {
    if (node.kind === "method" || node.kind === "field") return startIdx(node.receiver)
    if (node.kind === "call") return startIdx(node.callee)
    if (node.kind === "try") return startIdx(node.value)
    if (node.kind === "assign") return startIdx(node.target)
    if (node.kind === "opaque" && node.parts.length > 0) {
      return Math.min(byOffset.get(node.offset)!, ...node.parts.map(startIdx))
    }
    const idx = byOffset.get(node.offset)
    if (idx === undefined) throw new Error(`impact-ports.cases: missing token at offset ${node.offset} in ${file}`)
    return idx
  }
  const endIdx = (node: Expr): number => {
    if (node.kind === "path") {
      let i = byOffset.get(node.offset)!
      if (tokens[i]?.value === "<") {
        i = skipAngles(i) + 1
        if (tokens[i]?.value === "::") i += 1
      }
      if (tokens[i]?.value === "::") i += 1
      while (tokens[i + 1]?.value === "::") {
        i += 2
        if (tokens[i]?.value === "<") i = skipAngles(i)
      }
      return i
    }
    if (node.kind === "field") {
      let i = byOffset.get(node.offset)!
      while (tokens[i + 1]?.kind === "punct" && /^\d/.test(tokens[i + 1]!.value) && tokens[i + 1]!.offset === tokens[i]!.offset! + 1) i += 1
      return i
    }
    if (node.kind === "method") {
      let i = byOffset.get(node.offset)!
      if (tokens[i + 1]?.value === "::" && tokens[i + 2]?.value === "<") i = skipAngles(i + 2)
      let open = i + 1
      while (open < tokens.length && tokens[open]!.value !== "(") open += 1
      return findMatchingClose(tokens, open, "(", ")", file)
    }
    if (node.kind === "call") {
      let open = endIdx(node.callee) + 1
      while (open < tokens.length && tokens[open]!.value !== "(") open += 1
      return findMatchingClose(tokens, open, "(", ")", file)
    }
    if (node.kind === "struct") {
      let open = byOffset.get(node.offset)!
      while (open < tokens.length && tokens[open]!.value !== "{") open += 1
      return findMatchingClose(tokens, open, "{", "}", file)
    }
    if (node.kind === "lend") return endIdx(node.value)
    return byOffset.get(node.offset)!
  }
  const sTok = tokens[startIdx(expr)]!
  const eTok = tokens[endIdx(expr)]!
  return [sTok.offset!, eTok.offset! + eTok.text.length]
}

function findCalls(tree: Tree, sel: CallSelector, keepTests = false) {
  const { raw, tokens, byOffset } = parseProdFile(tree, sel.file, keepTests)
  const hits: Array<{ at: { file: string; line: number }; expr: Expr; span: [number, number] }> = []
  for (const fn of collectFns(tokens, sel.file, sel)) {
    if (!fn.body) continue
    const body = readBody(tokens, fn.body[0], fn.body[1])
    walkExpr(body, node => {
      const match =
        (node.kind === "method" && node.name === sel.callee) ||
        (node.kind === "call" &&
          node.callee.kind === "path" &&
          (node.callee.segments.at(-1) === sel.callee || node.callee.segments.join("::") === sel.callee)) ||
        (node.kind === "struct" && (node.segments.at(-1) === sel.callee || node.segments.join("::") === sel.callee))
      if (match) {
        hits.push({
          at: { file: sel.file, line: lineOf(raw, node.offset) },
          expr: node,
          span: exprByteSpan(tokens, byOffset, node, sel.file),
        })
      }
    })
  }
  return hits.sort((a, b) => a.expr.offset - b.expr.offset)
}

function pickCall(tree: Tree, sel: CallSelector, keepTests = false) {
  const hits = findCalls(tree, sel, keepTests)
  if (sel.index !== undefined) {
    const picked = hits[sel.index]
    if (!picked) throw new Error(`impact-ports.cases: missing call #${sel.index} for ${JSON.stringify(sel)} (found ${hits.length})`)
    return picked
  }
  if (hits.length !== 1) throw new Error(`impact-ports.cases: expected 1 call for ${JSON.stringify(sel)}, got ${hits.length}`)
  return hits[0]!
}

const callPlace = (tree: Tree, sel: CallSelector, keepTests = false) => pickCall(tree, sel, keepTests).at

function replaceCall(tree: Tree, sel: CallSelector, replacement: string): Tree {
  const raw = tree.get(sel.file)!
  const hit = pickCall(tree, sel)
  const next = cloneTree(tree)
  next.set(sel.file, raw.slice(0, hit.span[0]) + replacement + raw.slice(hit.span[1]))
  return next
}

/** Renames local bindings inside a function (never touching `.field` or `::segment`) via token offsets. */
function renameLocalsInFn(tree: Tree, sel: FnSelector, renames: Record<string, string>): Tree {
  const { raw, tokens } = parseProdFile(tree, sel.file)
  const fns = collectFns(tokens, sel.file, sel)
  if (fns.length !== 1) throw new Error(`impact-ports.cases: expected 1 fn for ${JSON.stringify(sel)}, got ${fns.length}`)
  const fn = fns[0]!
  const replacements: Array<{ from: number; to: number; text: string }> = []
  for (let i = fn.head + 2; i < fn.end; i += 1) {
    const tok = tokens[i]!
    if (tok.kind !== "ident" || !(tok.value in renames)) continue
    if (tokens[i - 1]?.value === "." || tokens[i - 1]?.value === "::" || tokens[i + 1]?.value === "::") continue
    // Skip struct literal field names `Field { name: value }` when preceded by `{` or `,` and followed by `:`.
    if ((tokens[i - 1]?.value === "{" || tokens[i - 1]?.value === ",") && tokens[i + 1]?.value === ":") {
      replacements.push({ from: tok.offset!, to: tok.offset! + tok.text.length, text: `${tok.value}: ${renames[tok.value]!}` })
      continue
    }
    replacements.push({ from: tok.offset!, to: tok.offset! + tok.text.length, text: renames[tok.value]! })
  }
  let out = raw
  for (const r of replacements.sort((a, b) => b.from - a.from)) {
    out = out.slice(0, r.from) + r.text + out.slice(r.to)
  }
  const next = cloneTree(tree)
  next.set(sel.file, out)
  return next
}

/** Small self-contained multi-crate workspace mirroring `baseInputs` layers and port registrations for shape counterexamples. */
function shapeWorkspace(): Tree {
  return new Map<string, string>([
    [
      "Cargo.toml",
      `[workspace]
members = [
  "crates/codepuppy-contracts",
  "crates/codepuppy-permissions",
  "crates/codepuppy-storage",
  "crates/codepuppy-engine",
  "apps/desktop",
]

[workspace.dependencies]
codepuppy-contracts = { path = "crates/codepuppy-contracts" }
codepuppy-permissions = { path = "crates/codepuppy-permissions" }
codepuppy-storage = { path = "crates/codepuppy-storage" }
codepuppy-engine = { path = "crates/codepuppy-engine" }
`,
    ],
    [
      "crates/codepuppy-contracts/Cargo.toml",
      `[package]
name = "codepuppy-contracts"
version = "0.1.0"
edition = "2024"
`,
    ],
    [
      "crates/codepuppy-contracts/src/lib.rs",
      `pub mod entities {
    #[derive(Clone)] pub struct ApprovalScope;
    #[derive(Clone)] pub struct PermissionFingerprint;
    #[derive(Clone)] pub struct ApprovalRequestId;
}
pub mod layout {
    #[derive(Clone, Copy)]
    pub enum LayoutKey {
        PolicyCapabilityRules,
        EgressSites,
        FenceDecisions,
        RuntimeSnapshot,
        Settings,
    }
    pub struct ResolvedDataLayout;
    impl ResolvedDataLayout {
        pub fn path(&self, _key: LayoutKey) -> &std::path::Path {
            std::path::Path::new("")
        }
    }
}
pub mod primitives {
    pub enum MutationFailure<E> { Definite(E) }
    impl<E> MutationFailure<E> {
        pub fn definite(error: E) -> Self { Self::Definite(error) }
    }
}
pub mod storage {
    pub enum Confidentiality { OwnerOnly }
    pub enum StorageFailure { Other }
    pub trait WriteHardening: Send + Sync {}
}
`,
    ],
    [
      "crates/codepuppy-permissions/Cargo.toml",
      `[package]
name = "codepuppy-permissions"
version = "0.1.0"
edition = "2024"

[dependencies]
codepuppy-contracts = { workspace = true }
`,
    ],
    [
      "crates/codepuppy-permissions/src/lib.rs",
      `use codepuppy_contracts::entities::{ApprovalRequestId, ApprovalScope, PermissionFingerprint};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::StorageFailure;

#[derive(Clone)]
pub enum DecisionState {
    Cleared,
    Settled,
}

pub trait Ports: Send + Sync {
    fn persist_policy(&self, scope: &ApprovalScope, fingerprint: &PermissionFingerprint) -> Result<(), StorageFailure>;
    fn record_decision_state(&self, request: &ApprovalRequestId, state: &DecisionState) -> Result<(), MutationFailure<StorageFailure>>;
}

pub struct PermissionsService;
impl PermissionsService {
    pub fn decide(
        &self,
        ports: &dyn Ports,
        scope: &ApprovalScope,
        fingerprint: &PermissionFingerprint,
        request: &ApprovalRequestId,
        state: &DecisionState,
    ) -> Result<(), StorageFailure> {
        let _ = ports.record_decision_state(request, state);
        match ports.persist_policy(scope, fingerprint) {
            Ok(()) => Ok(()),
            Err(err) => Err(err),
        }
    }

    pub fn advance(&self, ports: &dyn Ports, request: &ApprovalRequestId, state: &DecisionState) {
        let _ = ports.record_decision_state(request, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct StubPorts;
    impl Ports for StubPorts {
        fn persist_policy(&self, _: &ApprovalScope, _: &PermissionFingerprint) -> Result<(), StorageFailure> { Ok(()) }
        fn record_decision_state(&self, _: &ApprovalRequestId, _: &DecisionState) -> Result<(), MutationFailure<StorageFailure>> { Ok(()) }
    }
    #[test]
    fn exercises_stub() {
        let svc = PermissionsService;
        svc.advance(&StubPorts, &ApprovalRequestId, &DecisionState::Cleared);
    }
}
`,
    ],
    [
      "crates/codepuppy-storage/Cargo.toml",
      `[package]
name = "codepuppy-storage"
version = "0.1.0"
edition = "2024"

[dependencies]
codepuppy-contracts = { workspace = true }
`,
    ],
    [
      "crates/codepuppy-storage/src/lib.rs",
      `pub mod domain_stores;
pub mod io;
pub mod layout;

pub use domain_stores::{ApprovalDecisionJournalStore, DocumentFile, ExtensionRuntimeSnapshotStore, PolicyDocument, PolicyJsonStores};
pub use io::write_durable;
pub use layout::relative_path;
`,
    ],
    [
      "crates/codepuppy-storage/src/io.rs",
      `use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, StorageFailure, WriteHardening};

pub fn write_durable(
    _path: &std::path::Path,
    _bytes: &[u8],
    _confidentiality: Confidentiality,
    _hardening: &dyn WriteHardening,
) -> Result<(), MutationFailure<StorageFailure>> {
    Ok(())
}
`,
    ],
    [
      "crates/codepuppy-storage/src/layout.rs",
      `use codepuppy_contracts::layout::LayoutKey;

pub fn relative_path(key: LayoutKey) -> &'static str {
    match key {
        LayoutKey::PolicyCapabilityRules => "state/policy/capability-rules.json",
        LayoutKey::EgressSites => "state/egress/sites.json",
        LayoutKey::FenceDecisions => "state/fence/decisions.json",
        LayoutKey::RuntimeSnapshot => "state/extensions/runtime-snapshot.json",
        LayoutKey::Settings => "settings.json",
    }
}
`,
    ],
    [
      "crates/codepuppy-storage/src/domain_stores.rs",
      `use std::path::PathBuf;
use std::sync::Arc;
use codepuppy_contracts::entities::ApprovalRequestId;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, StorageFailure, WriteHardening};
use crate::io::write_durable;

#[derive(Clone, Copy)]
pub enum PolicyDocument {
    CapabilityRules,
    EgressSites,
}

impl PolicyDocument {
    pub const fn layout_key(self) -> LayoutKey {
        match self {
            PolicyDocument::CapabilityRules => LayoutKey::PolicyCapabilityRules,
            PolicyDocument::EgressSites => LayoutKey::EgressSites,
        }
    }
}

pub struct DocumentFile {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl DocumentFile {
    pub fn new(path: PathBuf, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path, hardening }
    }

    pub fn commit(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        write_durable(&self.path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }
}

pub struct PolicyJsonStores {
    capability_rules: DocumentFile,
    egress_sites: DocumentFile,
}

impl PolicyJsonStores {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self {
            capability_rules: DocumentFile::new(layout.path(LayoutKey::PolicyCapabilityRules).to_path_buf(), Arc::clone(&hardening)),
            egress_sites: DocumentFile::new(layout.path(LayoutKey::EgressSites).to_path_buf(), hardening),
        }
    }

    pub fn path(&self, document: PolicyDocument) -> &std::path::Path {
        &self.file(document).path
    }

    fn file(&self, document: PolicyDocument) -> &DocumentFile {
        match document {
            PolicyDocument::CapabilityRules => &self.capability_rules,
            PolicyDocument::EgressSites => &self.egress_sites,
        }
    }

    pub fn commit(&self, document: PolicyDocument, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.file(document).commit(bytes)
    }

    pub fn save_added_rules(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.commit(PolicyDocument::CapabilityRules, bytes)
    }

    pub fn save_sites(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.commit(PolicyDocument::EgressSites, bytes)
    }
}

pub struct ExtensionRuntimeSnapshotStore {
    doc: DocumentFile,
}

impl ExtensionRuntimeSnapshotStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { doc: DocumentFile::new(layout.path(LayoutKey::RuntimeSnapshot).to_path_buf(), hardening) }
    }

    pub fn save(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.doc.commit(bytes)
    }
}

#[derive(Clone)]
pub struct ApprovalDecisionJournalStore {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl ApprovalDecisionJournalStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path: layout.path(LayoutKey::FenceDecisions).to_path_buf(), hardening }
    }

    pub fn record(&self, _request: &ApprovalRequestId) -> Result<(), MutationFailure<StorageFailure>> {
        write_durable(&self.path, b"{}", Confidentiality::OwnerOnly, self.hardening.as_ref())
    }
}
`,
    ],
    [
      "crates/codepuppy-engine/Cargo.toml",
      `[package]
name = "codepuppy-engine"
version = "0.1.0"
edition = "2024"

[dependencies]
codepuppy-contracts = { workspace = true }
codepuppy-permissions = { workspace = true }
`,
    ],
    [
      "crates/codepuppy-engine/src/lib.rs",
      `pub struct EngineMarker;
`,
    ],
    [
      "apps/desktop/Cargo.toml",
      `[package]
name = "codepuppy-desktop"
version = "0.1.0"
edition = "2024"

[dependencies]
codepuppy-contracts = { workspace = true }
codepuppy-permissions = { workspace = true }
codepuppy-storage = { workspace = true }
codepuppy-engine = { workspace = true }
`,
    ],
    [
      "apps/desktop/src/lib.rs",
      `use codepuppy_contracts::entities::{ApprovalRequestId, ApprovalScope, PermissionFingerprint};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{StorageFailure, WriteHardening};
use codepuppy_permissions::{DecisionState, PermissionsService, Ports};
use codepuppy_storage::{ApprovalDecisionJournalStore, PolicyDocument, PolicyJsonStores};

pub struct HostWriteHardening;
impl WriteHardening for HostWriteHardening {}

pub struct DeskPorts<'a> {
    pub stores: &'a PolicyJsonStores,
    pub journal: &'a ApprovalDecisionJournalStore,
    pub save_egress: bool,
}

impl Ports for DeskPorts<'_> {
    fn persist_policy(&self, _scope: &ApprovalScope, _fingerprint: &PermissionFingerprint) -> Result<(), StorageFailure> {
        if self.save_egress {
            self.stores.save_sites(b"{}").map_err(|_| StorageFailure::Other)
        } else {
            self.stores.save_added_rules(b"{}").map_err(|_| StorageFailure::Other)
        }
    }

    fn record_decision_state(&self, request: &ApprovalRequestId, _state: &DecisionState) -> Result<(), MutationFailure<StorageFailure>> {
        self.journal.record(request)
    }
}

pub struct JournalOnly<'a>(pub Option<&'a ApprovalDecisionJournalStore>);

impl Ports for JournalOnly<'_> {
    fn persist_policy(&self, _: &ApprovalScope, _: &PermissionFingerprint) -> Result<(), StorageFailure> {
        Err(StorageFailure::Other)
    }

    fn record_decision_state(&self, request: &ApprovalRequestId, _state: &DecisionState) -> Result<(), MutationFailure<StorageFailure>> {
        let Some(journal) = self.0 else {
            return Err(MutationFailure::definite(StorageFailure::Other));
        };
        journal.record(request)
    }
}

pub struct HostDesk {
    service: PermissionsService,
    stores: PolicyJsonStores,
    journal: ApprovalDecisionJournalStore,
}

impl HostDesk {
    pub fn decide(&self, scope: &ApprovalScope, fingerprint: &PermissionFingerprint, req: &ApprovalRequestId) -> Result<(), StorageFailure> {
        let ports = DeskPorts { stores: &self.stores, journal: &self.journal, save_egress: false };
        self.service.decide(&ports, scope, fingerprint, req, &DecisionState::Settled)
    }

    pub fn advance(&self, req: &ApprovalRequestId) {
        self.service.advance(&JournalOnly(Some(&self.journal)), req, &DecisionState::Cleared);
    }

    pub fn ask_without_journal(&self, req: &ApprovalRequestId) {
        self.service.advance(&JournalOnly(None), req, &DecisionState::Cleared);
    }
}
`,
    ],
  ])
}

function compactReport(result: ReturnType<typeof analyzePort>) {
  const text = formatCompactJson({ cargoMetadata: "verified", ...compactPort(result) })
  const parsed = JSON.parse(text)
  return { text, lines: text.split("\n"), parsed }
}

test.if(hasRealWorkspace)("impact --port sample 1: CredentialSealer truth (account defines, platform implements, storage for account and packages + wallet partition use, connectors do not)", () => {
  const tree = realTree()
  const impact = analyzePort(baseRealModel(), "codepuppy-account::CredentialSealer")

  expect(impact.definition).toMatchObject({
    package: "codepuppy-account",
    kind: "trait",
    definesMember: true,
    at: traitPlace(tree, "crates/codepuppy-account/src/sealing.rs", "CredentialSealer"),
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
      at: implPlace(tree, "crates/codepuppy-platform/src/credentials.rs", "CredentialSealer", "PlatformCredentialSealer"),
    }),
    expect.objectContaining({
      package: "codepuppy-account",
      type: "UnavailableSealer",
      role: "definer",
      mode: "no-op",
      at: implPlace(tree, "crates/codepuppy-account/src/sealing.rs", "CredentialSealer", "UnavailableSealer"),
    }),
  ]))

  // Real production consumers: storage (account_store, packages_db) AND platform (wallet partition), NOT account and NOT connectors.
  const consumers = impact.consumer.observed.map(item => item.package).sort()
  expect(consumers).toEqual(["codepuppy-platform", "codepuppy-storage"])
  expect(impact.consumer.observed.find(item => item.package === "codepuppy-storage")?.at).toEqual([
    callPlace(tree, { file: "crates/codepuppy-storage/src/account_store.rs", callee: "seal" }),
    callPlace(tree, { file: "crates/codepuppy-storage/src/account_store.rs", callee: "open" }),
    callPlace(tree, { file: "crates/codepuppy-storage/src/packages_db.rs", callee: "seal" }),
    callPlace(tree, { file: "crates/codepuppy-storage/src/packages_db.rs", callee: "open_many" }),
  ])
  expect(impact.consumer.observed.find(item => item.package === "codepuppy-platform")?.at).toEqual([
    callPlace(tree, { file: "crates/codepuppy-platform/src/web_surface/partitioned.rs", fnName: "session_cookie", callee: "open" }),
    callPlace(tree, { file: "crates/codepuppy-platform/src/web_surface/partitioned.rs", fnName: "sealed", callee: "seal" }),
  ])
  expect(consumers).not.toContain("codepuppy-account")
  expect(consumers).not.toContain("codepuppy-extensions")

  // Wiring separates real production wiring (built AND handed on), dev/fallback UnavailableSealer, and test-only impls.
  expect(impact.wiring).toContainEqual(expect.objectContaining({
    mode: "real",
    handedOn: true,
    package: "codepuppy-desktop",
    implType: "PlatformCredentialSealer",
    at: callPlace(tree, { file: "apps/desktop/src/composition/production.rs", fnName: "credential_sealer", callee: "PlatformCredentialSealer::new" }),
  }))
  expect(impact.wiring).toContainEqual(expect.objectContaining({
    mode: "real",
    handedOn: true,
    package: "codepuppy-desktop",
    implType: "PlatformCredentialSealer",
    at: callPlace(tree, { file: "apps/desktop/src/composition/production.rs", fnName: "package_credential_sealer", callee: "PlatformCredentialSealer::new" }),
  }))
  expect(impact.wiring).toContainEqual(expect.objectContaining({
    mode: "real",
    handedOn: true,
    package: "codepuppy-platform",
    implType: "PlatformCredentialSealer",
    at: callPlace(tree, { file: "crates/codepuppy-platform/src/web_surface/partitioned.rs", callee: "PlatformCredentialSealer::new" }),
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
    at: callPlace(tree, { file: "crates/codepuppy-platform/src/credentials.rs", callee: "hard_link" }),
  }))
  expect(JSON.stringify(impact.finalWriters)).not.toContain("in-memory in wallet partition")
  expect(impact.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "runtime-dispatch",
    at: callPlace(tree, { file: "crates/codepuppy-platform/src/credentials.rs", callee: "load_or_create_key" }),
  }))
  expect(impact.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "untracked-io",
    at: callPlace(tree, { file: "crates/codepuppy-platform/src/credentials.rs", callee: "hard_link" }),
  }))

  expect(impact.allowed.registeredDefiner).toBe("codepuppy-account")
  expect(impact.allowed.registeredConsumers).toEqual(["codepuppy-storage", "codepuppy-platform"])
  expect(impact.verdict.provenWrong).toEqual([])
  expect(impact.verdict.status).toBe("unknown")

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
  expect(impact.difference.some(d => d.kind === "path-unknown")).toBe(false)

  const compact = compactReport(impact)
  expect(compact.lines.length).toBeLessThanOrEqual(40)
  expect(compact.text.length).toBeLessThanOrEqual(6000)
  expect(compact.parsed.contracts).toEqual(impact.contracts.map(c => c.name))
  expect(formatCompactJson({ cargoMetadata: "verified", ...impact }).length).toBeGreaterThan(6000)
})

test.if(hasRealWorkspace)("impact --port sample 2: Ports::persist_policy truth (permissions -> DeskPorts -> egress.remember_added | stores.save_added_rules)", () => {
  const tree = realTree()
  const impact = analyzePort(baseRealModel(), "codepuppy-permissions::Ports::persist_policy")

  expect(impact.definition).toMatchObject({
    package: "codepuppy-permissions",
    kind: "trait",
    definesMember: true,
    at: traitPlace(tree, "crates/codepuppy-permissions/src/lib.rs", "Ports"),
    methods: ["persist_policy"],
  })
  expect(impact.usage).toBe("real")
  expect(impact.consumer.observed.map(c => c.package)).toEqual(["codepuppy-permissions"])
  expect(impact.consumer.observed[0]!.at).toEqual([
    callPlace(tree, { file: "crates/codepuppy-permissions/src/lib.rs", callee: "persist_policy" }),
  ])

  // One host impl (`DeskPorts`), also where the desk only asks. Implementations that keep a journal alone or nothing at all
  // are told apart in the self-contained workspace (counterexample 6e).
  expect(impact.implementers.map(i => `${i.type}:${i.mode}`)).toEqual(["DeskPorts:real"])
  expect(new Set(impact.wiring.map(w => w.mode))).toEqual(new Set(["real", "test-only"]))

  const desk = impact.delegation.find(d => d.type === "DeskPorts")!
  expect(desk.forMethod).toBe("delegates")
  expect(desk.hops.map(h => h.to)).toEqual(expect.arrayContaining([
    "codepuppy_desktop::application::approval_desk::EgressDesk::remember_added",
    "codepuppy_desktop::application::approval_desk::EgressDesk::save_sites",
    "codepuppy_storage::domain_stores::PolicyJsonStores::save_added_rules",
    "codepuppy_storage::domain_stores::PolicyJsonStores::commit_rules",
    "codepuppy_storage::domain_stores::PolicyJsonStores::commit",
  ]))
  expect(desk.guards.map(g => g.outcome).sort()).toEqual(["no-write", "refuses"])

  const commitWriteAt = callPlace(tree, {
    file: "crates/codepuppy-storage/src/domain_stores.rs",
    selfType: "DocumentFile",
    fnName: "commit",
    callee: "write_durable",
  })
  expect(impact.finalWriters.kind).toBe("unknown")
  expect(impact.finalWriters.compared).toEqual({ file: true, sqlite: "not-compared" })
  expect(impact.finalWriters.conflicts).toEqual([])
  expect(
    impact.finalWriters.targets
      .map(w => ({
        package: w.package,
        type: w.type,
        method: w.method,
        binding: w.binding,
        path: w.path,
        owner: w.owner,
        at: w.at,
      }))
      .sort((a, b) => (a.path ?? "").localeCompare(b.path ?? "")),
  ).toEqual([
    { package: "codepuppy-storage", type: "DocumentFile", method: "commit", binding: "direct", path: "state/egress/sites.json", owner: "codepuppy-permissions", at: commitWriteAt },
    { package: "codepuppy-storage", type: "DocumentFile", method: "commit", binding: "direct", path: "state/policy/capability-rules.json", owner: "codepuppy-permissions", at: commitWriteAt },
  ])
  expect(impact.provider.delegated.map(p => `${p.package}::${p.type}`)).toEqual(["codepuppy-storage::PolicyJsonStores"])
  expect(impact.verdict.status).toBe("unknown")
  expect(impact.verdict.unknown).toEqual([
    expect.objectContaining({
      kind: "opaque-delegation",
      at: callPlace(tree, { file: "apps/desktop/src/application/approval_desk.rs", selfType: "DeskEgress", fnName: "open_fences", callee: "current_fence" }),
    }),
    expect.objectContaining({
      kind: "boxed-closure",
      at: callPlace(tree, { file: "apps/desktop/src/application/approval_desk.rs", selfType: "DeskEgress", fnName: "deliver", callee: "tell" }),
    }),
    // The rule of a tool is written by the permissions domain through the `ToolRules` of the engine.
    expect.objectContaining({
      kind: "opaque-delegation",
      at: callPlace(tree, { file: "apps/desktop/src/application/approval_desk.rs", selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "ToolRuleChange::write" }),
      detail: expect.stringContaining("through the ToolRules it is handed"),
    }),
  ])
  expect(impact.verdict.provenWrong).toEqual([])

  const compact = compactReport(impact)
  expect(compact.lines.length).toBeLessThanOrEqual(40)
  expect(compact.text.length).toBeLessThanOrEqual(6000)
  expect(compact.parsed.contracts).toEqual(impact.contracts.map(c => c.name))
  expect(formatCompactJson({ cargoMetadata: "verified", ...impact }).length).toBeGreaterThan(6000)
})

test.if(hasRealWorkspace)("impact --port sample 3: Ports::record_decision_state truth (host -> ApprovalDecisionJournalStore, no double count)", () => {
  const tree = realTree()
  const impact = analyzePort(baseRealModel(), "codepuppy-permissions::Ports::record_decision_state")

  expect(impact.usage).toBe("real")
  expect(impact.allowed.registeredImplementedBy).toBe("codepuppy-desktop")
  expect(impact.consumer.observed.map(c => c.package)).toEqual(["codepuppy-permissions"])
  // Every call in the crate, whichever file it is in: a press is followed in `press.rs`, for folders as for all else.
  const calls = [...tree.keys()].filter(file => /^crates\/codepuppy-permissions\/src\/(?!.*\btests\b)/.test(file)).sort()
    .flatMap(file => findCalls(tree, { file, callee: "record_decision_state" }).map(hit => hit.at))
  expect(Object.fromEntries(Map.groupBy(calls, at => at.file.split("/").at(-1)!).entries().map(([file, at]) => [file, at.length]))).toEqual({ "lib.rs": 3, "press.rs": 4 })
  expect(impact.consumer.observed[0]!.at).toEqual(calls)

  expect(new Set(impact.wiring.map(w => w.mode))).toEqual(new Set(["real", "test-only"]))

  // DeskPorts delegates to ApprovalDecisionJournalStore (record & clear), where there is one.
  expect(impact.delegation.map(d => `${d.type}:${d.forMethod}`)).toEqual(["DeskPorts:delegates"])
  expect(impact.delegation[0]!.hops.map(h => h.to)).toEqual(expect.arrayContaining([
    "codepuppy_storage::approval_journal::ApprovalDecisionJournalStore::record_decision_state",
    "codepuppy_storage::approval_journal::ApprovalDecisionJournalStore::record",
    "codepuppy_storage::approval_journal::ApprovalDecisionJournalStore::clear",
    "codepuppy_storage::approval_journal::ApprovalDecisionJournalStore::change",
  ]))
  expect(impact.delegation[0]!.guards.map(g => g.outcome)).toEqual(["in-memory-fallback"])
  expect(impact.provider.delegated.map(p => `${p.package}::${p.type}`)).toEqual(["codepuppy-storage::ApprovalDecisionJournalStore"])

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
    "DeskPorts::record_decision_state -> ApprovalDecisionJournalStore::record_decision_state -> ApprovalDecisionJournalStore::clear -> ApprovalDecisionJournalStore::change",
    "DeskPorts::record_decision_state -> ApprovalDecisionJournalStore::record_decision_state -> ApprovalDecisionJournalStore::record -> ApprovalDecisionJournalStore::change",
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

test("impact --port counterexample 1: a consumer that exists only in a test asserts calls+line and separates type-only naming", () => {
  const base = shapeWorkspace()
  const engineFile = "crates/codepuppy-engine/src/lib.rs"
  const withTestOnly = appendFile(
    base,
    engineFile,
    `#[cfg(test)]
mod port_test_only_consumer {
    use codepuppy_permissions::Ports;
    fn only_in_test(ports: &dyn Ports, scope: &codepuppy_contracts::entities::ApprovalScope, fp: &codepuppy_contracts::entities::PermissionFingerprint) {
        let _ = ports.persist_policy(scope, fp);
    }
}`,
  )
  const expectedCallAt = callPlace(withTestOnly, { file: engineFile, fnName: "only_in_test", callee: "persist_policy" }, true)
  const impact = analyzePort(buildWorkspaceModel(withTestOnly, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(impact.consumer.observed.map(c => c.package)).toEqual(["codepuppy-permissions"])
  const engineEntry = impact.consumer.testOnly.find(c => c.package === "codepuppy-engine")
  expect(engineEntry?.kinds).toContain("calls")
  expect(engineEntry?.at).toContainEqual(expectedCallAt)
  expect(impact.testUses).toContainEqual(expect.objectContaining({ ...expectedCallAt, kind: "calls" }))
  expect(impact.verdict.provenWrong.some(w => w.kind === "consumer-not-targeted")).toBe(false)

  // Control: test code that ONLY names `&dyn Ports` without calling persist_policy must NOT report kind `calls`.
  const typeOnly = appendFile(
    base,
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

  // Removing the sole production call via AST leaves ONLY test consumers -> must report test-only / no-production-consumer.
  const noProdCall = replaceCall(
    withTestOnly,
    { file: "crates/codepuppy-permissions/src/lib.rs", selfType: "PermissionsService", fnName: "decide", callee: "persist_policy" },
    "Ok(())",
  )
  const impactNoProd = analyzePort(buildWorkspaceModel(noProdCall, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(impactNoProd.consumer.observed).toEqual([])
  expect(impactNoProd.usage).toBe("test-only")
  expect(impactNoProd.verdict.status).toBe("proven-wrong")
  expect(impactNoProd.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "no-production-consumer" }))
})

test("impact --port counterexample 2: a port nobody calls is flagged as no-production-consumer and none", () => {
  let tree = appendFile(
    shapeWorkspace(),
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

test("impact --port counterexample 3: a second final writer or wrong partition is caught as proven-wrong", () => {
  const base = shapeWorkspace()
  // (a) A second final writer in codepuppy-storage writing directly to LayoutKey::PolicyCapabilityRules.
  const secondWriterTree = appendFile(
    base,
    "crates/codepuppy-storage/src/domain_stores.rs",
    `pub struct ShadowPolicyWriter {
    path: std::path::PathBuf,
    hardening: std::sync::Arc<dyn codepuppy_contracts::storage::WriteHardening>,
}
impl ShadowPolicyWriter {
    pub fn new(layout: &codepuppy_contracts::layout::ResolvedDataLayout, hardening: std::sync::Arc<dyn codepuppy_contracts::storage::WriteHardening>) -> Self {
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

  // (b) DeskPorts writing to a partition owned by another domain (LayoutKey::Settings -> codepuppy-settings), located via AST.
  const wrongPartitionTree = replaceCall(
    base,
    { file: "apps/desktop/src/lib.rs", selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "save_added_rules" },
    `codepuppy_storage::write_durable(self.stores.path(PolicyDocument::CapabilityRules), b"{}", codepuppy_contracts::storage::Confidentiality::OwnerOnly, &HostWriteHardening)
            .and_then(|_| codepuppy_storage::write_durable(&std::path::PathBuf::from(codepuppy_storage::relative_path(codepuppy_contracts::layout::LayoutKey::Settings)), b"{}", codepuppy_contracts::storage::Confidentiality::OwnerOnly, &HostWriteHardening))`,
  )
  const wrongPart = analyzePort(buildWorkspaceModel(wrongPartitionTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(wrongPart.verdict.status).toBe("proven-wrong")
  expect(wrongPart.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "writer-not-owned" }))

  // (c) Second final writer through a 1-step workspace wrapper (`DocumentFile::commit` on `ExtensionRuntimeSnapshotStore`), mutated via AST.
  const wrapperConflictTree = replaceCall(
    base,
    { file: "crates/codepuppy-storage/src/domain_stores.rs", selfType: "ExtensionRuntimeSnapshotStore", fnName: "new", callee: "path" },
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
    shapeWorkspace(),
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

test("impact --port counterexample 5a: boxed closure paths stay unknown with file:line, never no-consumer and never allowed", () => {
  const base = shapeWorkspace()
  // (a) Boxed closure on consumer side: replacing the direct call via AST with a Box<dyn Fn(&dyn Ports)> call.
  const boxedConsumerTree = replaceCall(
    base,
    { file: "crates/codepuppy-permissions/src/lib.rs", selfType: "PermissionsService", fnName: "decide", callee: "persist_policy" },
    "{ let dispatch: Box<dyn Fn(&dyn Ports)> = Box::new(|_| {}); dispatch(ports); Ok(()) }",
  )
  const boxedConsumer = analyzePort(buildWorkspaceModel(boxedConsumerTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(boxedConsumer.verdict.status).toBe("unknown")
  expect(boxedConsumer.usage).toBe("unknown")
  expect(boxedConsumer.verdict.provenWrong).toEqual([])
  expect(boxedConsumer.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "boxed-closure",
    scope: "consumer",
    package: "codepuppy-permissions",
    at: callPlace(boxedConsumerTree, { file: "crates/codepuppy-permissions/src/lib.rs", selfType: "PermissionsService", fnName: "decide", callee: "dispatch" }),
  }))

  // (b) Boxed closure on delegation side inside DeskPorts::persist_policy, mutated via AST.
  const boxedDelegationTree = replaceCall(
    base,
    { file: "apps/desktop/src/lib.rs", selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "save_added_rules" },
    "{ let writer: Box<dyn Fn()> = Box::new(|| {}); writer(); Ok::<(), MutationFailure<StorageFailure>>(()) }",
  )
  const boxedDelegation = analyzePort(buildWorkspaceModel(boxedDelegationTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(boxedDelegation.verdict.status).toBe("unknown")
  expect(boxedDelegation.finalWriters.kind).toBe("unknown")
  expect(boxedDelegation.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "boxed-closure",
    scope: "delegation",
    package: "codepuppy-desktop",
    at: callPlace(boxedDelegationTree, { file: "apps/desktop/src/lib.rs", selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "writer" }),
  }))

  // (c) Boxed closure in an unregistered crate (codepuppy-engine) stays unknown and never becomes allowed.
  const unregisteredUnknownTree = appendFile(
    base,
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
    at: callPlace(unregisteredUnknownTree, { file: "crates/codepuppy-engine/src/lib.rs", fnName: "opaque_forward", callee: "f" }),
  }))
})

test("impact --port counterexample 5b: macro paths stay unknown with file:line, never no-consumer and never allowed", () => {
  const base = shapeWorkspace()
  // (a) Macro on consumer side: replacing direct call via AST with a workspace macro_rules! call.
  const consumerAt = callPlace(base, { file: "crates/codepuppy-permissions/src/lib.rs", selfType: "PermissionsService", fnName: "decide", callee: "persist_policy" })
  const macroConsumerTree = appendFile(
    replaceCall(
      base,
      { file: "crates/codepuppy-permissions/src/lib.rs", selfType: "PermissionsService", fnName: "decide", callee: "persist_policy" },
      "invoke_persist!(ports, scope, fingerprint)",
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
    at: consumerAt,
  }))

  // (b) Macro on delegation side inside DeskPorts::record_decision_state, mutated via AST.
  const delegationAt = callPlace(base, { file: "apps/desktop/src/lib.rs", selfType: "DeskPorts", implTrait: "Ports", fnName: "record_decision_state", callee: "record" })
  const macroDelegationTree = appendFile(
    replaceCall(
      base,
      { file: "apps/desktop/src/lib.rs", selfType: "DeskPorts", implTrait: "Ports", fnName: "record_decision_state", callee: "record" },
      "journal_macro!(self.journal, request)",
    ),
    "apps/desktop/src/lib.rs",
    `macro_rules! journal_macro {
    ($j:expr, $r:expr) => { $j.record($r) };
}`,
  )
  const macroDelegation = analyzePort(buildWorkspaceModel(macroDelegationTree, baseInputs), "codepuppy-permissions::Ports::record_decision_state")
  expect(macroDelegation.verdict.status).toBe("unknown")
  expect(macroDelegation.finalWriters.kind).toBe("unknown")
  expect(macroDelegation.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "macro",
    scope: "delegation",
    package: "codepuppy-desktop",
    at: delegationAt,
  }))
})

test("impact --port counterexample 5c: std/harmless macro (`dbg!`) wrapping a port call stays unknown with file:line", () => {
  const base = shapeWorkspace()
  const consumerAt = callPlace(base, { file: "crates/codepuppy-permissions/src/lib.rs", selfType: "PermissionsService", fnName: "decide", callee: "persist_policy" })
  const dbgMacroTree = replaceCall(
    base,
    { file: "crates/codepuppy-permissions/src/lib.rs", selfType: "PermissionsService", fnName: "decide", callee: "persist_policy" },
    "dbg!(ports.persist_policy(scope, fingerprint))",
  )
  const dbgMacro = analyzePort(buildWorkspaceModel(dbgMacroTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(dbgMacro.verdict.status).toBe("unknown")
  expect(dbgMacro.usage).toBe("unknown")
  expect(dbgMacro.verdict.provenWrong).toEqual([])
  expect(dbgMacro.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "macro",
    scope: "consumer",
    at: consumerAt,
  }))
})

test("impact --port counterexample 6a: boxed and named method values stay unknown with file:line", () => {
  const base = shapeWorkspace()
  const consumerAt = callPlace(base, { file: "crates/codepuppy-permissions/src/lib.rs", selfType: "PermissionsService", fnName: "decide", callee: "persist_policy" })
  for (const expr of [
    "{ let f = Box::new(<dyn Ports>::persist_policy); f(ports, scope, fingerprint) }",
    "{ let f = Ports::persist_policy; f(ports, scope, fingerprint) }",
  ]) {
    const tree = replaceCall(
      base,
      { file: "crates/codepuppy-permissions/src/lib.rs", selfType: "PermissionsService", fnName: "decide", callee: "persist_policy" },
      expr,
    )
    const res = analyzePort(buildWorkspaceModel(tree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
    expect(res.verdict.status).toBe("unknown")
    expect(res.usage).toBe("unknown")
    expect(res.verdict.provenWrong).toEqual([])
    expect(res.verdict.unknown).toContainEqual(expect.objectContaining({
      kind: "boxed-closure",
      scope: "consumer",
      at: consumerAt,
    }))
  }
})

test.if(hasRealWorkspace)("impact --port counterexample 6b: unlisted file/external writes (`fs::rename`, `try_send`) stay unknown with file:line", () => {
  const base = shapeWorkspace()
  const renameTree = replaceCall(
    base,
    { file: "apps/desktop/src/lib.rs", selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "save_added_rules" },
    `std::fs::rename("rules.tmp", self.stores.path(PolicyDocument::CapabilityRules))`,
  )
  const renameRes = analyzePort(buildWorkspaceModel(renameTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(renameRes.verdict.status).toBe("unknown")
  expect(renameRes.finalWriters.kind).toBe("unknown")
  expect(renameRes.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "untracked-io",
    at: callPlace(renameTree, { file: "apps/desktop/src/lib.rs", selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "rename" }),
  }))

  const logPort = analyzePort(baseRealModel(), "codepuppy-platform::LogPort::write")
  expect(logPort.finalWriters.kind).toBe("unknown")
  expect(logPort.verdict.unknown).toContainEqual(expect.objectContaining({
    kind: "opaque-delegation",
    at: callPlace(realTree(), { file: "crates/codepuppy-platform/src/system/log_files.rs", selfType: "LogFiles", fnName: "order", callee: "try_send" }),
  }))
})

test("impact --port counterexample 6c: final writer follows actual DocumentFile::commit body and receiver document", () => {
  const base = shapeWorkspace()
  const noopCommit = analyzePort(
    buildWorkspaceModel(
      replaceCall(
        base,
        { file: "crates/codepuppy-storage/src/domain_stores.rs", selfType: "DocumentFile", fnName: "commit", callee: "write_durable" },
        "Ok(())",
      ),
      baseInputs,
    ),
    "codepuppy-permissions::Ports::persist_policy",
  )
  expect(noopCommit.finalWriters.targets).toEqual([])
  expect(noopCommit.finalWriters.kind).toBe("none")

  const wrongDoc = analyzePort(
    buildWorkspaceModel(
      replaceCall(
        base,
        { file: "crates/codepuppy-storage/src/domain_stores.rs", selfType: "PolicyJsonStores", fnName: "commit", callee: "commit" },
        "self.file(PolicyDocument::EgressSites).commit(bytes)",
      ),
      baseInputs,
    ),
    "codepuppy-permissions::Ports::persist_policy",
  )
  expect(wrongDoc.finalWriters.targets.map(t => t.path)).toEqual(["state/egress/sites.json"])
})

test("impact --port counterexample 6d: built-not-handed-on and test-only-wired ports never report real use", () => {
  const base = shapeWorkspace()
  // (a) `JournalOnly(Some(..))` constructed in a local binding that is never handed on: reported as `built-not-handed-on`
  //     and excluded from final-writer `via` chains.
  const notHandedTree = replaceCall(
    base,
    { file: "apps/desktop/src/lib.rs", selfType: "HostDesk", fnName: "advance", callee: "JournalOnly" },
    "{ let unused = JournalOnly(Some(&self.journal)); JournalOnly(None) }",
  )
  const notHanded = analyzePort(buildWorkspaceModel(notHandedTree, baseInputs), "codepuppy-permissions::Ports::record_decision_state")
  expect(notHanded.wiring.some(w => w.mode === "journal-only")).toBe(false)
  expect(notHanded.wiring).toContainEqual(expect.objectContaining({
    mode: "built-not-handed-on",
    handedOn: false,
    implType: "JournalOnly",
    at: callPlace(notHandedTree, { file: "apps/desktop/src/lib.rs", selfType: "HostDesk", fnName: "advance", callee: "JournalOnly", index: 0 }),
  }))
  expect(notHanded.finalWriters.targets[0]!.via.some(v => v.startsWith("JournalOnly"))).toBe(false)

  // (b) Control: with `DeskPorts` constructed and handed on in `HostDesk::decide`, `Ports::persist_policy` has `usage: "real"`.
  expect(analyzePort(buildWorkspaceModel(base, baseInputs), "codepuppy-permissions::Ports::persist_policy").usage).toBe("real")

  // (c) `DeskPorts` and `JournalOnly(Some(..))` constructed in production but never handed on -> `usage: "built-not-handed-on"`.
  const deskNotHandedTree = replaceCall(
    notHandedTree,
    { file: "apps/desktop/src/lib.rs", selfType: "HostDesk", fnName: "decide", callee: "decide" },
    "self.service.decide(&JournalOnly(None), scope, fingerprint, req, &DecisionState::Settled)",
  )
  const deskNotHanded = analyzePort(buildWorkspaceModel(deskNotHandedTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(deskNotHanded.usage).toBe("built-not-handed-on")
  expect(deskNotHanded.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "built-not-handed-on" }))

  // (d) No production real/journal construction left while `#[cfg(test)]` `StubPorts` remains -> `wired-in-tests-only`.
  const noJournalCtorTree = replaceCall(
    deskNotHandedTree,
    { file: "apps/desktop/src/lib.rs", selfType: "HostDesk", fnName: "advance", callee: "JournalOnly", index: 0 },
    "()",
  )
  const testWiredOnlyTree = replaceCall(
    noJournalCtorTree,
    { file: "apps/desktop/src/lib.rs", selfType: "HostDesk", fnName: "decide", callee: "DeskPorts" },
    "()",
  )
  const testWiredOnly = analyzePort(buildWorkspaceModel(testWiredOnlyTree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  expect(testWiredOnly.usage).toBe("wired-in-tests-only")
  expect(testWiredOnly.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "wired-in-tests-only" }))
})

test("impact --port counterexample 6e: implementations and wiring that keep a journal alone or nothing are told apart from the real one", () => {
  const model = buildWorkspaceModel(shapeWorkspace(), baseInputs)
  for (const [method, journal] of [["persist_policy", "refuses"], ["record_decision_state", "delegates"]] as const) {
    const impact = analyzePort(model, "codepuppy-permissions::Ports::" + method)
    expect(impact.implementers.map(i => `${i.type}:${i.mode}`).sort(), method).toEqual(["DeskPorts:real", "JournalOnly:journal-only"])
    expect(new Set(impact.wiring.map(w => w.mode)), method).toEqual(new Set(["real", "journal-only", "no-op", "test-only"]))
    expect(impact.delegation.map(d => `${d.type}:${d.forMethod}`).sort(), method).toEqual(["DeskPorts:delegates", "JournalOnly:" + journal])
  }
})

test("impact --port counterexample 6f: a closure is followed only where all it does is read, and a port handed to a domain is named", () => {
  const file = "apps/desktop/src/lib.rs"
  const writer = { file, selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "save_added_rules" }
  const portOf = (tree: Tree) => analyzePort(buildWorkspaceModel(tree, baseInputs), "codepuppy-permissions::Ports::persist_policy")
  const persist = (text: string) => {
    const tree = replaceCall(shapeWorkspace(), writer, text)
    const impact = portOf(tree)
    return { tree, impact, mode: impact.implementers.find(i => i.type === "DeskPorts")!.mode, paths: impact.finalWriters.targets.map(t => t.path).sort() }
  }
  const [sites, rules] = ["state/egress/sites.json", "state/policy/capability-rules.json"]

  // What is written in the closure, beside it or behind a pair of options is reached.
  for (const text of [
    "{ let save = |bytes: &[u8]| self.stores.save_added_rules(bytes); save(b\"{}\") }",
    "{ let of = |done| Some(done); of(1); self.stores.save_added_rules(b\"{}\") }",
    "{ let Some((stores, _)) = Some(self.stores).zip(Some(self.journal)) else { return Err(StorageFailure::Other) }; stores.save_added_rules(b\"{}\") }",
  ]) {
    const { impact, mode, paths } = persist(text)
    expect([mode, paths, impact.finalWriters.kind, impact.verdict.unknown], text).toEqual(["real", [sites, rules], "writes", []])
  }
  // What it calls may be anything, or its name means something else by then.
  for (const [text, callee] of [
    ["{ let run = |write: fn()| write(); run(elsewhere) }", "run"],
    ["{ let save = || {}; let save = self.writer(); save() }", "save"],
    ["{ let kept = self.stores; let run = |kept: &Other| kept.save_sites(b\"{}\"); run(other) }", "run"],
    ["{ let save: fn() = || {}; save() }", "save"],
  ] as const) {
    const { tree, impact, mode, paths } = persist(text)
    expect(paths, text).toEqual([sites])
    expect([mode, impact.verdict.status], text).toEqual(["unknown", "unknown"])
    expect(impact.verdict.unknown, text).toContainEqual(expect.objectContaining({ kind: "boxed-closure", at: callPlace(tree, { ...writer, callee }) }))
  }

  // The domain writes through what the host hands it: that is said, and never "no other writer".
  const handed = appendFile(appendFile(
    replaceCall(shapeWorkspace(), writer, "codepuppy_permissions::write_rule(&EngineRules)"),
    "crates/codepuppy-permissions/src/lib.rs",
    "pub trait ToolRules { fn set(&self) -> Result<(), StorageFailure>; }\npub fn write_rule(rules: &dyn ToolRules) -> Result<(), StorageFailure> { rules.set() }",
  ), file, "struct EngineRules;\nimpl codepuppy_permissions::ToolRules for EngineRules { fn set(&self) -> Result<(), StorageFailure> { std::fs::write(\"rules\", b\"{}\").map_err(|_| StorageFailure::Other) } }")
  expect(portOf(handed).verdict.unknown).toEqual([expect.objectContaining({
    kind: "opaque-delegation", at: callPlace(handed, { ...writer, callee: "write_rule" }), detail: expect.stringContaining("through the ToolRules it is handed"),
  })])
})

test.if(hasRealWorkspace)("impact --port proof on real approval_desk.rs: local rename + line break + arg reorder stays green; removing real writer turns red", () => {
  const file = "apps/desktop/src/application/approval_desk.rs"

  // Proof 1: rename locals (`partitions` -> `target_partitions`, `of` -> `delta_of`, `ports` -> `desk_ports` and others),
  // break calls across multiple lines, and reorder independent expressions in real `approval_desk.rs` -> ALL GREEN,
  // and syntax-tree mutations still locate `save_added_rules` without depending on text layout.
  let reshaped = renameLocalsInFn(
    realTree(),
    { file, selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy" },
    { partitions: "target_partitions", rules: "added_rules", of: "delta_of" },
  )
  reshaped = replaceCall(
    reshaped,
    { file, selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "save_added_rules" },
    `{
                        let _reordered = (&added_rules, &target_partitions);
                        stores
                            .policy
                            .save_added_rules(
                                &target_partitions,
                                &added_rules,
                            )
                    }`,
  )
  reshaped = renameLocalsInFn(
    reshaped,
    { file, selfType: "ApprovalDesk", fnName: "fence_advanced" },
    { fence: "next_fence", ports: "desk_ports" },
  )
  reshaped = replaceCall(
    reshaped,
    { file, selfType: "ApprovalDesk", fnName: "fence_advanced", callee: "DeskPorts" },
    `DeskPorts {
                    journal: self
                        .journal
                        .as_ref(),
                    ..DeskPorts::default()
                }`,
  )
  reshaped = replaceCall(
    reshaped,
    { file, selfType: "ApprovalDesk", fnName: "decide", callee: "DeskPorts" },
    "DeskPorts { decided: Some(decided), stores: Some(stores), egress, journal }",
  )

  const reshapedModel = buildWorkspaceModel(reshaped, baseInputs, "reshaped-head")
  const persistGreen = analyzePort(reshapedModel, "codepuppy-permissions::Ports::persist_policy")
  expect(persistGreen.usage).toBe("real")
  expect(persistGreen.implementers.map(i => `${i.type}:${i.mode}`).sort()).toEqual(["DeskPorts:real"])
  expect(persistGreen.finalWriters.targets.map(t => t.path).sort()).toEqual([
    "state/egress/sites.json",
    "state/policy/capability-rules.json",
  ])
  expect(persistGreen.verdict.provenWrong).toEqual([])

  const journalGreen = analyzePort(reshapedModel, "codepuppy-permissions::Ports::record_decision_state")
  expect(journalGreen.usage).toBe("real")
  expect(new Set(journalGreen.wiring.map(w => w.mode))).toEqual(new Set(["real", "test-only"]))
  expect(journalGreen.finalWriters.targets.map(t => t.path)).toEqual(["state/fence/decisions.json"])
  expect(journalGreen.verdict.status).toBe("known")
  expect(journalGreen.verdict.provenWrong).toEqual([])

  // Proof 2: taking the real storage writers out of real `approval_desk.rs` via AST drops every persisted target
  // and turns the ports RED (`proven-wrong`, `provider-not-observed`).
  let stripped = replaceCall(
    reshaped,
    { file, selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "save_added_rules" },
    "Ok(Needed::default())",
  )
  stripped = replaceCall(
    stripped,
    { file, selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "remember_added" },
    "Err(PersistPolicyFailure::Definite(StorageFailure::Other))",
  )
  const halfStrippedPersist = analyzePort(buildWorkspaceModel(stripped, baseInputs, "half-stripped-head"), "codepuppy-permissions::Ports::persist_policy")
  expect(halfStrippedPersist.finalWriters.targets).toEqual([])
  expect(halfStrippedPersist.provider.delegated).toEqual([])
  expect(halfStrippedPersist.verdict.status).toBe("unknown")

  stripped = replaceCall(
    stripped,
    { file, selfType: "DeskPorts", implTrait: "Ports", fnName: "persist_policy", callee: "ToolRuleChange::write" },
    "Ok(PolicyWriteDelta::default())",
  )
  stripped = replaceCall(
    stripped,
    { file, selfType: "DeskPorts", implTrait: "Ports", fnName: "record_decision_state", callee: "record_decision_state" },
    "Ok(())",
  )

  const strippedModel = buildWorkspaceModel(stripped, baseInputs, "stripped-head")
  const persistRed = analyzePort(strippedModel, "codepuppy-permissions::Ports::persist_policy")
  expect(persistRed.finalWriters.kind).toBe("none")
  expect(persistRed.finalWriters.targets).toEqual([])
  expect(persistRed.verdict.status).toBe("proven-wrong")
  expect(persistRed.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "provider-not-observed" }))

  const journalRed = analyzePort(strippedModel, "codepuppy-permissions::Ports::record_decision_state")
  expect(journalRed.finalWriters.kind).toBe("none")
  expect(journalRed.finalWriters.targets).toEqual([])
  expect(journalRed.verdict.status).toBe("proven-wrong")
  expect(journalRed.verdict.provenWrong).toContainEqual(expect.objectContaining({ kind: "provider-not-observed" }))
})
