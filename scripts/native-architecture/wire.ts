// The cross-language half of G3: the desktop reads what TypeScript writes, and the other way round.
//   1. The shape of `CapabilityRulesDocument` is read from its TypeScript declaration and written out as closed Rust
//      types, which the Rust golden test holds the desktop's own decoder against. G3 derives them again and compares.
//   2. `wire/golden-vectors.json` is one list of inputs and outcomes that the production code of both languages runs
//      (`wire.cases.ts`, the frames in `codepuppy-sidecar-messages.test.ts`, and
//      `codepuppy-desktop/tests/contracts/wire_golden/mod.rs`). G3 checks that the list still holds every kind of input,
//      that each outcome follows the tier of its contract, that TypeScript gives that outcome and keeps what it reads,
//      and that the Rust tests really compare the outcomes (`wire-proof.ts`).
//
//   bun scripts/native-architecture/wire.ts --write    writes the Rust types again after the contract changed
import assert from "node:assert/strict"
import { readFileSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { join, resolve } from "node:path"
import { isDeepStrictEqual } from "node:util"
import { decodeContract, type ContractName } from "../../packages/codepuppy-contracts-consumer/src/decode"
import { POSTEL_READ_CONTRACTS, STRICT_CLOSED_CONTRACTS } from "../../packages/codepuppy-contracts-consumer/src/contract-tiers"
import { parseCapabilityRulesDocument } from "../../packages/ui-mac/src/shared/tool-policy-wire"
import { readGateTests, readModuleTests } from "./gate-tests"
import { collectProofViolations } from "./wire-proof"

export const WIRE_CONTRACT = "CapabilityRulesDocument"
export const WIRE_SOURCE = "packages/ui-mac/src/shared/tool-policy-wire.ts"
export const WIRE_VECTORS = "scripts/native-architecture/wire/golden-vectors.json"
/** Paths in `codepuppy-desktop`. */
export const WIRE_TARGET = { name: "t00_baseline", file: "tests/contracts/t00_baseline.rs" }
export const WIRE_MODULE = { name: "wire_golden", file: "tests/contracts/wire_golden/mod.rs" }
export const WIRE_RUST = "tests/contracts/wire_golden/capability_rules.rs"
const WRITE = "bun scripts/native-architecture/wire.ts --write"

// ── the shape ─────────────────────────────────────────────────────────────────────────────────

type WireType =
  | { kind: "string" | "number" | "boolean" }
  | { kind: "literal"; values: string[] }
  | { kind: "constant"; value: number }
  | { kind: "list" | "map"; item: WireType }
  | { kind: "record"; name: string }
type Field = { name: string; optional: boolean; type: WireType }
export type Shape = { root: string; records: Map<string, Field[]> }

/** Reads the exported type `root` and the types it names. What this cannot read throws: it is never guessed. */
export function deriveShape(source: string, root: string, repo = resolve(import.meta.dir, "../..")): Shape {
  const ts = createRequire(join(repo, "package.json"))("typescript") as typeof import("typescript")
  const parsed = ts.createSourceFile(WIRE_SOURCE, source, ts.ScriptTarget.Latest, true)
  const aliases = new Map(parsed.statements.filter(ts.isTypeAliasDeclaration).map(node => [node.name.text, node.type]))
  const records = new Map<string, Field[]>()
  type Node = import("typescript").TypeNode
  const unread = (node: Node): never => assert.fail(`G3 ${WIRE_SOURCE}: cannot read the type \`${node.getText(parsed)}\``)

  const fieldsOf = (node: Node): Field[] => {
    if (ts.isIntersectionTypeNode(node)) return node.types.flatMap(fieldsOf)
    if (ts.isTypeReferenceNode(node) && ts.isIdentifier(node.typeName)) return fieldsOf(aliases.get(node.typeName.text) ?? unread(node))
    if (!ts.isTypeLiteralNode(node)) return unread(node)
    return node.members.map(member => {
      if (!ts.isPropertySignature(member) || !member.type || !ts.isIdentifier(member.name)) return unread(node)
      return { name: member.name.text, optional: !!member.questionToken, type: typeOf(member.type) }
    })
  }
  const record = (name: string): WireType => {
    if (!records.has(name)) {
      records.set(name, [])
      records.set(name, fieldsOf(aliases.get(name) ?? assert.fail(`G3 ${WIRE_SOURCE}: the type ${name} is gone`)))
    }
    return { kind: "record", name }
  }
  const typeOf = (node: Node): WireType => {
    if (node.kind === ts.SyntaxKind.StringKeyword) return { kind: "string" }
    if (node.kind === ts.SyntaxKind.NumberKeyword) return { kind: "number" }
    if (node.kind === ts.SyntaxKind.BooleanKeyword) return { kind: "boolean" }
    if (ts.isArrayTypeNode(node)) return { kind: "list", item: typeOf(node.elementType) }
    const values = (ts.isUnionTypeNode(node) ? [...node.types] : [node]).map(part => (ts.isLiteralTypeNode(part) ? part.literal : undefined))
    if (values.every(value => value && ts.isStringLiteral(value))) return { kind: "literal", values: values.map(value => (value as { text: string }).text) }
    if (values.length === 1 && values[0] && ts.isNumericLiteral(values[0])) return { kind: "constant", value: Number(values[0].text) }
    if (ts.isTypeReferenceNode(node) && ts.isIdentifier(node.typeName)) {
      const [key, item] = node.typeArguments ?? []
      if (node.typeName.text === "Record" && key?.kind === ts.SyntaxKind.StringKeyword && item) return { kind: "map", item: typeOf(item) }
      if (!node.typeArguments && aliases.has(node.typeName.text)) return record(node.typeName.text)
    }
    return unread(node)
  }
  record(root)
  return { root, records }
}

const RUST_KEYWORDS = new Set(["match", "type", "ref", "use", "move", "where", "mod", "in", "as"])
const pascal = (text: string) => text.split(/[^A-Za-z0-9]+|(?=[A-Z])/).filter(Boolean).map(part => part[0]!.toUpperCase() + part.slice(1)).join("")
const snake = (text: string) => text.replace(/[A-Z]/g, letter => "_" + letter.toLowerCase())

/** The shape as Rust, formatted as `rustfmt` leaves it. */
export function renderRust({ root, records }: Shape): string {
  const items: string[] = []
  const optional = [...records.values()].some(fields => fields.some(field => field.optional))
  for (const [name, fields] of records) {
    const closed: string[] = []
    const rust = (field: string, type: WireType): string => {
      const own = name + pascal(field)
      if (type.kind === "string") return "String"
      if (type.kind === "number") return "f64"
      if (type.kind === "boolean") return "bool"
      if (type.kind === "list") return `Vec<${rust(field, type.item)}>`
      if (type.kind === "map") return `BTreeMap<String, ${rust(field, type.item)}>`
      if (type.kind === "record") return type.name
      if (type.kind === "literal") {
        const variants = type.values.map(value => `    #[serde(rename = ${JSON.stringify(value)})]\n    ${pascal(value)},\n`)
        closed.push(`/// \`${name}.${field}\`\n#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]\npub enum ${own} {\n${variants.join("")}}\n`)
        return own
      }
      closed.push([
        `/// \`${name}.${field}\`: always ${type.value}.`,
        "#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]",
        '#[serde(try_from = "u64", into = "u64")]',
        `pub struct ${own};`,
        "",
        `impl TryFrom<u64> for ${own} {`,
        "    type Error = &'static str;",
        "",
        "    fn try_from(value: u64) -> Result<Self, Self::Error> {",
        `        if value == ${type.value} { Ok(Self) } else { Err("must be ${type.value}") }`,
        "    }",
        "}",
        "",
        `impl From<${own}> for u64 {`,
        `    fn from(_: ${own}) -> Self {`,
        `        ${type.value}`,
        "    }",
        "}",
        "",
      ].join("\n"))
      return own
    }
    const members = fields.map(field => {
      const named = snake(field.name)
      const attributes = [
        ...(named === field.name ? [] : [`rename = ${JSON.stringify(field.name)}`]),
        ...(field.optional ? ["default", 'deserialize_with = "present"', 'skip_serializing_if = "Option::is_none"'] : []),
      ]
      const type = rust(field.name, field.type)
      return (attributes.length ? `    #[serde(${attributes.join(", ")})]\n` : "")
        + `    pub ${RUST_KEYWORDS.has(named) ? "r#" : ""}${named}: ${field.optional ? `Option<${type}>` : type},\n`
    })
    items.push(`/// \`${name}\`\n#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]\n#[serde(deny_unknown_fields)]\npub struct ${name} {\n${members.join("")}}\n`, ...closed)
  }
  const body = items.join("\n")
  return [
    `//! \`${root}\` as \`${WIRE_SOURCE}\` declares it: a member or value it`,
    "//! does not name is refused.",
    "//!",
    `//! Generated by \`${WRITE}\`. Do not edit: G3 derives it again.`,
    "",
    ...(body.includes("BTreeMap") ? ["use std::collections::BTreeMap;", ""] : []),
    `use serde::{Deserialize, ${optional ? "Deserializer, " : ""}Serialize};`,
    "",
    ...(optional ? [
      "/// An optional member is left out, never null.",
      "fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {",
      "    T::deserialize(deserializer).map(Some)",
      "}",
      "",
    ] : []),
    body,
  ].join("\n")
}

type Fault = { kind: "missing-field" | "unknown-field" | "unknown-value" | "wrong-type"; at: string }

/** The first way `value` differs from the shape, and into `seen` which optional members it has and lacks. */
export function shapeFault({ root, records }: Shape, value: unknown, seen: Set<string> = new Set()): Fault | undefined {
  const check = (type: WireType, value: unknown, at: string): Fault | undefined => {
    const wrong: Fault = { kind: "wrong-type", at }
    if (type.kind === "literal" || type.kind === "constant") {
      return (type.kind === "literal" ? type.values : [type.value]).includes(value as never) ? undefined : { kind: "unknown-value", at }
    }
    if (type.kind === "list") return Array.isArray(value) ? first(value.map(item => () => check(type.item, item, at))) : wrong
    if (type.kind === "string" || type.kind === "number" || type.kind === "boolean") return typeof value === type.kind ? undefined : wrong
    if (typeof value !== "object" || value === null || Array.isArray(value)) return wrong
    if (type.kind === "map") return first(Object.values(value).map(item => () => check(type.item, item, at)))
    const fields = records.get(type.name)!
    if (Object.keys(value).some(key => !fields.some(field => field.name === key))) return { kind: "unknown-field", at: type.name }
    return first(fields.map(field => () => {
      const path = `${type.name}.${field.name}`
      const has = Object.hasOwn(value, field.name)
      if (field.optional) seen.add(`${path} ${has ? "given" : "left out"}`)
      if (!has) return field.optional ? undefined : { kind: "missing-field", at: path }
      return check(field.type, (value as Record<string, unknown>)[field.name], path)
    }))
  }
  return check({ kind: "record", name: root }, value, root)
}

function first(checks: Array<() => Fault | undefined>) {
  for (const check of checks) {
    const fault = check()
    if (fault) return fault
  }
  return undefined
}

/** Every way a document can leave the shape, each of which needs a vector. */
function faultsOf({ records }: Shape): string[] {
  const closed = (type: WireType): boolean => (type.kind === "list" || type.kind === "map" ? closed(type.item) : type.kind === "literal" || type.kind === "constant")
  return [...records].flatMap(([name, fields]) => [
    `unknown-field ${name}`,
    ...fields.filter(field => !field.optional).map(field => `missing-field ${name}.${field.name}`),
    ...fields.filter(field => closed(field.type)).map(field => `unknown-value ${name}.${field.name}`),
  ])
}

// ── the vectors ───────────────────────────────────────────────────────────────────────────────

export type Tier = "strict-closed" | "postel-read"
export type DocumentCase = {
  case: string
  kind: "valid" | "unknown-field" | "unknown-value" | "missing-field" | "wrong-type" | "new-classification" | "constraint"
  accepted: boolean
  /** JSON pointer of the one edit, and the value put there; without a value the member is removed. */
  at?: string
  set?: unknown
}
export type DocumentVectors = { contract: string; tier: Tier; document?: unknown; sample?: string; cases: DocumentCase[] }
/** `raw` is the whole input in hex; otherwise a frame of `kind` around `text` or `hex`. */
export type FrameInput = { raw: string } | { kind: number; text: string } | { kind: number; hex: string }
export type FrameCase = { case: string; frames: FrameInput[]; outcome: "delivered" | "opened" | "closed" | "ignored" | "incomplete" | "refused" }
export type RevisionStep = { publish: true } | { ack: { seq: number; nonceOf: number }; taken: boolean }
export type RevisionCase = { case: string; steps: RevisionStep[] }
export type RetentionCase = {
  case: string
  selected: string
  /** The models the engine registered, or null while it has not said. */
  engine: string[] | null
  localKeyed: string[]
  selection: "kept" | "provider-gone"
  send: "allowed" | "not-ready" | "byok-not-registered"
}
export type SendCase = {
  case: string
  answer: "admitted" | "transport" | "timeout" | "server-error" | "conflict" | "session-not-found"
  /** What the read-only check finds. */
  found: boolean
  probed: boolean
  result: "admitted" | "unconfirmed" | "refused"
}
export type Vectors = { documents: DocumentVectors[]; frames: FrameCase[]; revisions: RevisionCase[]; byokRetention: RetentionCase[]; ambiguousSend: SendCase[] }
export const SECTIONS = ["documents", "frames", "revisions", "byokRetention", "ambiguousSend"] as const

/** The document of one case: the contract's own document or sample, with the edit of the case. */
export function documentOf(vectors: DocumentVectors, one: DocumentCase, repo = resolve(import.meta.dir, "../..")): unknown {
  const base = vectors.sample ? JSON.parse(readFileSync(join(repo, vectors.sample), "utf8")).value : vectors.document
  const document = structuredClone(base) as unknown
  if (one.at === undefined) return document
  const path = one.at.split("/").slice(1)
  const last = path.pop()!
  const holder = path.reduce((value, key) => (value as Record<string, unknown> | undefined)?.[key], document) as Record<string, unknown> | undefined
  assert(holder && typeof holder === "object", `${vectors.contract}, ${one.case}: ${one.at} is not in the document`)
  if ("set" in one) holder[last] = one.set
  else {
    assert(last in holder, `${vectors.contract}, ${one.case}: ${one.at} is not in the document`)
    delete holder[last]
  }
  return document
}

/** What each kind of edit must come to. An open read takes additions; no tier takes a value or a gap it cannot read. */
const OUTCOMES: Record<Tier, Partial<Record<DocumentCase["kind"], boolean>>> = {
  "strict-closed": { valid: true, "unknown-field": false, "unknown-value": false, "missing-field": false, "wrong-type": false, constraint: false },
  "postel-read": { valid: true, "unknown-field": true, "new-classification": true, "unknown-value": false, "missing-field": false },
}
const REQUIRED_KINDS: Record<Tier, DocumentCase["kind"][]> = {
  "strict-closed": ["valid", "unknown-field", "unknown-value", "missing-field"],
  "postel-read": ["valid", "unknown-field", "new-classification", "unknown-value", "missing-field"],
}
/** The contracts both languages decode, by the tier they must stay in. */
const TIERS: Record<string, Tier> = { [WIRE_CONTRACT]: "strict-closed", ByokCatalogV2: "strict-closed", ModelCatalogV4: "postel-read", CloudJobStatusV1: "postel-read" }
/** The behaviour vectors and what each comes to: a vector that is gone or says something else fails here first. */
const REQUIRED = {
  frames: {
    "control-message": "delivered", "stream-open": "opened", "duplicate-stream-open": "closed", "older-generation-message": "ignored",
    "older-generation-stream": "ignored", "truncated-header": "incomplete", "truncated-payload": "incomplete", "unknown-kind": "refused",
    oversized: "refused", "not-json": "refused", "unknown-envelope-version": "refused", "short-stream-address": "refused",
    "reserved-channel": "refused", "unknown-close-reason": "refused",
  },
  revisions: {
    "current-list": "taken", duplicate: "taken,ignored", "out-of-order": "taken,ignored,taken", "never-published": "ignored,taken",
    "nonce-of-another-list": "taken,ignored,taken",
  },
  byokRetention: {
    registered: "kept,allowed", "missing-from-the-engine-list": "kept,byok-not-registered", "nothing-registered": "kept,byok-not-registered",
    "another-model-registered": "kept,byok-not-registered", "engine-not-ready": "kept,not-ready", "key-removed": "provider-gone,byok-not-registered",
  },
  ambiguousSend: {
    admitted: "false,admitted", "transport-found": "true,admitted", "timeout-found": "true,admitted", "server-error-found": "true,admitted",
    "transport-not-found": "true,unconfirmed", "timeout-not-found": "true,unconfirmed", "server-error-not-found": "true,unconfirmed",
    conflict: "false,refused", "session-not-found": "false,refused",
  },
} as const
const stated = (vectors: Vectors): Record<keyof typeof REQUIRED, Array<[string, string]>> => ({
  frames: vectors.frames.map(one => [one.case, one.outcome]),
  revisions: vectors.revisions.map(one => [one.case, one.steps.flatMap(step => ("ack" in step ? [step.taken ? "taken" : "ignored"] : [])).join()]),
  byokRetention: vectors.byokRetention.map(one => [one.case, `${one.selection},${one.send}`]),
  ambiguousSend: vectors.ambiguousSend.map(one => [one.case, `${one.probed},${one.result}`]),
})

// ── the check ─────────────────────────────────────────────────────────────────────────────────

export type WireInputs = {
  /** The TypeScript source of the contract. */
  source: string
  vectors: Vectors
  tiers: Record<Tier, readonly string[]>
  /** What the production TypeScript decoder of a contract makes of a value, or undefined when it refuses it. */
  decode: (contract: string, value: unknown) => unknown
}

export function readWireInputs(repo: string): WireInputs {
  return {
    source: readFileSync(join(repo, WIRE_SOURCE), "utf8"),
    vectors: JSON.parse(readFileSync(join(repo, WIRE_VECTORS), "utf8")),
    tiers: { "strict-closed": [WIRE_CONTRACT, ...STRICT_CLOSED_CONTRACTS], "postel-read": POSTEL_READ_CONTRACTS },
    decode(contract, value) {
      if (contract === WIRE_CONTRACT) return parseCapabilityRulesDocument(value)
      try {
        return decodeContract(contract as ContractName, value, "desktop")
      } catch {
        return undefined
      }
    },
  }
}

export function collectWireViolations(files: Map<string, string>, { source, vectors, tiers, decode }: WireInputs): string[] {
  const violations: string[] = []
  const report = (at: string, message: string) => void violations.push(`G3 ${at}: ${message}`)
  const shape = deriveShape(source, WIRE_CONTRACT)
  if (files.get(WIRE_RUST) !== renderRust(shape)) report(WIRE_RUST, `is not what ${WIRE_CONTRACT} in ${WIRE_SOURCE} says; run ${WRITE}`)

  for (const [contract, tier] of Object.entries(TIERS)) {
    if (!tiers[tier].includes(contract)) report(contract, `is no longer ${tier}`)
    const of = vectors.documents.find(one => one.contract === contract)
    if (!of) {
      report(WIRE_VECTORS, `has no vectors for ${contract}`)
      continue
    }
    if (of.tier !== tier) report(WIRE_VECTORS, `${contract} is ${tier}, not ${of.tier}`)
    for (const kind of REQUIRED_KINDS[tier]) if (!of.cases.some(one => one.kind === kind)) report(WIRE_VECTORS, `${contract} has no ${kind} vector`)
    const covered = new Set<string>()
    for (const one of of.cases) {
      const name = `${contract}, ${one.case}`
      const document = documentOf(of, one)
      if (one.accepted !== OUTCOMES[tier][one.kind]) report(WIRE_VECTORS, `${name}: ${tier} does not ${one.accepted ? "accept" : "refuse"} ${one.kind}`)
      // The decoder gets a copy: it may not change what it is compared with.
      const read = decode(contract, structuredClone(document))
      if ((read !== undefined) !== one.accepted) report(WIRE_VECTORS, `${name}: the TypeScript decoder ${one.accepted ? "refuses" : "accepts"} it`)
      else if (one.accepted && !isDeepStrictEqual(read, document)) report(WIRE_VECTORS, `${name}: the TypeScript decoder does not give back what it read`)
      if (contract !== WIRE_CONTRACT) continue
      const fault = shapeFault(shape, document, one.accepted ? covered : undefined)
      // The declaration cannot say that a text is a date or not empty; everything else it does say.
      if ((fault?.kind ?? "valid") !== (one.kind === "constraint" ? "valid" : one.kind)) report(WIRE_VECTORS, `${name}: the declared shape finds ${fault?.kind ?? "nothing wrong"}`)
      if (fault) covered.add(`${fault.kind} ${fault.at}`)
    }
    if (contract !== WIRE_CONTRACT) continue
    const optional = [...shape.records].flatMap(([name, fields]) => fields.filter(field => field.optional).flatMap(field => [`${name}.${field.name} given`, `${name}.${field.name} left out`]))
    for (const need of [...faultsOf(shape), ...optional]) if (!covered.has(need)) report(WIRE_VECTORS, `${contract} has no vector for ${need}`)
  }

  const found = stated(vectors)
  for (const section of Object.keys(REQUIRED) as Array<keyof typeof REQUIRED>) {
    const outcomes = new Map(found[section])
    for (const [name, outcome] of Object.entries(REQUIRED[section])) {
      if (outcomes.get(name) !== outcome) report(WIRE_VECTORS, `${section} must say that ${name} is ${outcome}, not ${outcomes.get(name) ?? "nothing"}`)
    }
  }

  for (const problem of readGateTests(files, "apps/desktop", WIRE_TARGET.name, WIRE_TARGET.file).problems) report(problem.location, problem.message)
  const tests = readModuleTests(files, WIRE_TARGET.file, WIRE_MODULE.name, WIRE_MODULE.file)
  for (const section of SECTIONS) if (!tests.some(test => test.strings.has(section))) report(WIRE_MODULE.file, `no Rust test of ${WIRE_TARGET.name} runs the ${section} vectors`)
  for (const problem of collectProofViolations(files, WIRE_TARGET, WIRE_MODULE)) report(problem.location, problem.message)
  return violations
}

export function checkWire(files: Map<string, string>, inputs: WireInputs) {
  const violations = collectWireViolations(files, inputs)
  assert(violations.length === 0, violations.join("\n"))
  const { documents, ...behaviour } = inputs.vectors
  return {
    contracts: documents.length,
    documents: documents.reduce((sum, one) => sum + one.cases.length, 0),
    behaviour: Object.values(behaviour).reduce((sum, cases) => sum + cases.length, 0),
  }
}

if (import.meta.main) {
  assert(process.argv.includes("--write"), "usage: " + WRITE)
  const repo = resolve(import.meta.dir, "../..")
  writeFileSync(join(repo, "codepuppy-desktop", WIRE_RUST), renderRust(deriveShape(readFileSync(join(repo, WIRE_SOURCE), "utf8"), WIRE_CONTRACT)))
  console.log("wrote codepuppy-desktop/" + WIRE_RUST)
}
