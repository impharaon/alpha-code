// Offline contract & authority verifier. Reads pinned or candidate AST/JSON as data; never executes application code.
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { createRequire } from "node:module"
import { resolve } from "node:path"
import { strict as assert } from "node:assert"

const root = resolve(process.argv[2] ?? ".")
const ts = createRequire(resolve(root, "package.json"))("typescript")
const load = name => JSON.parse(readFileSync(new URL(name, import.meta.url), "utf8"))
const { alphaCode, contracts } = load("contracts.json")
const recovery = load("recovery.json")
const base = "packages/codepuppy-contracts-consumer"
assert.match(alphaCode, /^[0-9a-f]{40}$/)

const candidate = process.argv[3] === "--worktree"
const files = new Map()
function read(path) {
  if (!files.has(path)) {
    const text = candidate
      ? readFileSync(resolve(root, path), "utf8")
      : execFileSync("git", ["-C", root, "cat-file", "blob", alphaCode + ":" + path], {
          encoding: "utf8",
          maxBuffer: 16 * 1024 * 1024,
        })
    files.set(path, text)
  }
  return files.get(path)
}

function parseSource(file) {
  const parsed = ts.createSourceFile(file, read(file), ts.ScriptTarget.Latest, true)
  assert.equal(parsed.parseDiagnostics.length, 0, file)
  return parsed
}

function declarations(file) {
  const parsed = parseSource(file)
  const exported = new Map()
  for (const node of parsed.statements) {
    if (!node.modifiers?.some(m => m.kind === ts.SyntaxKind.ExportKeyword)) continue
    if (node.name) exported.set(node.name.text, node)
    if (ts.isVariableStatement(node)) {
      for (const decl of node.declarationList.declarations) {
        if (ts.isIdentifier(decl.name)) exported.set(decl.name.text, decl)
      }
    }
  }
  return exported
}

// Parse CONTRACT_ROOTS via AST (no fragile whitespace/string grepping on generator source).
function extractContractRoots(file) {
  const decl = declarations(file).get("CONTRACT_ROOTS")
  assert(decl?.initializer, "missing CONTRACT_ROOTS export")
  let init = decl.initializer
  while (ts.isAsExpression(init) || ts.isSatisfiesExpression(init)) init = init.expression
  assert(ts.isArrayLiteralExpression(init), "expected CONTRACT_ROOTS array literal")
  const out = new Map()
  for (const elem of init.elements) {
    if (ts.isSpreadElement(elem)) {
      const call = elem.expression
      assert(ts.isCallExpression(call) && ts.isPropertyAccessExpression(call.expression), "unexpected CONTRACT_ROOTS spread")
      let target = call.expression.expression
      while (ts.isAsExpression(target)) target = target.expression
      assert(ts.isArrayLiteralExpression(target), "expected string array before .map")
      const fn = call.arguments[0]
      assert(ts.isArrowFunction(fn), "expected map arrow function")
      let body = fn.body
      while (ts.isParenthesizedExpression(body)) body = body.expression
      assert(ts.isObjectLiteralExpression(body), "expected mapped object literal")
      const fileProp = body.properties.find(p => ts.isPropertyAssignment(p) && p.name.text === "file")
      assert(fileProp && ts.isStringLiteral(fileProp.initializer), "expected static schema file path")
      for (const item of target.elements) {
        assert(ts.isStringLiteral(item), "expected string contract name")
        out.set(item.text, `${fileProp.initializer.text}#/$defs/${item.text}`)
      }
    } else if (ts.isObjectLiteralExpression(elem)) {
      const props = Object.fromEntries(
        elem.properties.map(p => {
          assert(ts.isPropertyAssignment(p) && ts.isIdentifier(p.name) && ts.isStringLiteral(p.initializer))
          return [p.name.text, p.initializer.text]
        }),
      )
      out.set(props.name, props.pointer ? `${props.file}#/$defs/${props.pointer}` : props.file)
    } else {
      assert.fail("unsupported CONTRACT_ROOTS element")
    }
  }
  return out
}

function tierNames(tier) {
  const declaration = declarations(base + "/src/contract-tiers.ts").get(tier + "_CONTRACTS")
  let init = declaration?.initializer
  while (init && (ts.isAsExpression(init) || ts.isSatisfiesExpression(init))) init = init.expression
  assert(init && ts.isArrayLiteralExpression(init), tier + "_CONTRACTS")
  return init.elements.map(e => e.text)
}

const expectedRoots = extractContractRoots(base + "/scripts/generate-contract-types.ts")
const strict = tierNames("STRICT_CLOSED")
const readable = tierNames("POSTEL_READ")
const generated = declarations(base + "/src/types.generated.ts")
const indexedSchemas = new Map()

function verifyLockedVendorFile(vendorRelPath) {
  const [producer, ...parts] = vendorRelPath.split("/")
  const lock = JSON.parse(read(`${base}/${producer}.lock.json`))
  const entry = lock.files.find(f => f.path === parts.join("/"))
  const raw = read(`${base}/vendor/${vendorRelPath}`)
  assert.equal(createHash("sha256").update(raw).digest("hex"), entry?.sha256, vendorRelPath)
  return JSON.parse(raw)
}

for (const [name, ref] of Object.entries(contracts)) {
  assert(read(ref.test).trim(), ref.test)
  if (ref.configSchema) {
    verifyLockedVendorFile(ref.configSchema)
    verifyLockedVendorFile(ref.configData)
    const exported = declarations(ref.source)
    for (const symbol of [name, ...ref.related]) assert(exported.has(symbol), `${ref.source} ${symbol}`)
  } else if (ref.schema) {
    const [path, pointer] = ref.schema.split("#")
    const schema = verifyLockedVendorFile(path)
    if (pointer) {
      assert.equal(pointer, "/$defs/" + name)
      assert(schema.$defs?.[name], `${path}#${pointer}`)
    }
    assert.equal(expectedRoots.get(name), ref.schema, `schema mismatch for ${name}`)
    indexedSchemas.set(name, ref.schema)
    assert(generated.has(name), `types.generated.ts missing ${name}`)
    assert.notEqual(strict.includes(name), readable.includes(name), name)
    assert.equal(ref.tier, strict.includes(name) ? "STRICT_CLOSED" : "POSTEL_READ", name)
  } else {
    const exported = declarations(ref.source)
    for (const symbol of [name, ...ref.related]) assert(exported.has(symbol), `${ref.source} ${symbol}`)
  }
}
// 100% producer-schema parity: adding a wire schema in alpha-code without registering a Rust contract owner fails closed.
assert.deepEqual([...indexedSchemas.keys()].sort(), [...expectedRoots.keys()].sort(), "unregistered producer wire contract")

// Verify exact 15-table set in PACKAGES_SCHEMA and across all SQL literals in state/packages.db schema.ts.
function extractSqlCreateTables(sql) {
  const withoutComments = sql.replace(/--[^\n]*|\/\*[\s\S]*?\*\//g, " ")
  const matches = withoutComments.matchAll(
    /\bCREATE\s+(?:TEMP(?:ORARY)?\s+)?TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:[A-Za-z_][A-Za-z0-9_]*\s*\.\s*)?(?:"([^"]+)"|`([^`]+)`|\[([^\]]+)\]|([A-Za-z_][A-Za-z0-9_]*))/gi,
  )
  return [...matches].map(m => (m[1] ?? m[2] ?? m[3] ?? m[4]).toLowerCase())
}
const expectedTables = [...(contracts.PACKAGES_SCHEMA.tables ?? [])].sort()
assert.equal(expectedTables.length, 15, "PACKAGES_SCHEMA.tables must list all 15 tables")
const schemaInit = declarations(contracts.PACKAGES_SCHEMA.source).get("PACKAGES_SCHEMA")?.initializer
assert(schemaInit && (ts.isNoSubstitutionTemplateLiteral(schemaInit) || ts.isStringLiteral(schemaInit)), "PACKAGES_SCHEMA literal")
const terminalTables = extractSqlCreateTables(schemaInit.text)
assert.equal(terminalTables.length, new Set(terminalTables).size, "duplicate CREATE TABLE in PACKAGES_SCHEMA")
assert.deepEqual([...terminalTables].sort(), expectedTables, "PACKAGES_SCHEMA tables drifted from contracts.json")
const allSqlTables = new Set()
function collectSqlTables(node) {
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
    for (const table of extractSqlCreateTables(node.text)) allSqlTables.add(table)
  }
  ts.forEachChild(node, collectSqlTables)
}
collectSqlTables(parseSource(contracts.PACKAGES_SCHEMA.source))
assert.deepEqual([...allSqlTables].sort(), expectedTables, "unregistered CREATE TABLE in packages-store/schema.ts")

// Compare empty-root settings example & 100% 68-key LAYER_LAYOUT ownership coverage.
function initializer(path, name, fn) {
  const file = parseSource(path)
  const statements = fn ? declarations(path).get(fn).body.statements : file.statements
  const variable = statements
    .filter(ts.isVariableStatement)
    .flatMap(s => s.declarationList.declarations)
    .find(d => d.name.text === name)
  assert(variable?.initializer, path + " " + name)
  return variable.initializer
}
function literal(node, ui) {
  if (ts.isAsExpression(node)) return literal(node.expression, ui)
  if (ts.isObjectLiteralExpression(node))
    return Object.fromEntries(
      node.properties.map(p => {
        assert(ts.isPropertyAssignment(p) && ts.isIdentifier(p.name), "expected static field")
        return [p.name.text, literal(p.initializer, ui)]
      }),
    )
  if (ts.isStringLiteral(node)) return node.text
  if (ts.isNumericLiteral(node)) return Number(node.text)
  if (node.kind === ts.SyntaxKind.TrueKeyword) return true
  if (node.kind === ts.SyntaxKind.FalseKeyword) return false
  assert(ui && node.getText() === "structuredClone(CODEPUPPY_SETTINGS_DEFAULTS)", node.getText())
  return ui
}
const { authority, configuration, writers } = load("architecture.json")
const paths = literal(initializer(configuration.paths, "LAYER_LAYOUT"))
const sharedLayoutKeys = Object.entries(configuration.layoutOwners)
  .filter(([, spec]) => !spec.nativeOnly)
  .map(([key]) => key)
  .sort()
assert.deepEqual(
  sharedLayoutKeys,
  Object.keys(paths).sort(),
  "LAYER_LAYOUT keys drifted from architecture.json layoutOwners",
)
const nativePaths = new Set()
for (const [key, spec] of Object.entries(configuration.layoutOwners)) {
  if (spec.writer) assert(Object.hasOwn(writers, spec.writer), "unknown layout writer: " + key)
  if (!spec.nativeOnly) continue
  assert(
    typeof spec.path === "string" && spec.path && !spec.path.startsWith("/") && !spec.path.split("/").includes(".."),
    "invalid native layout path: " + key,
  )
  assert(!nativePaths.has(spec.path), "duplicate native layout path: " + spec.path)
  nativePaths.add(spec.path)
  if (spec.kind !== "directory") assert(spec.writer, "native layout entry missing writer: " + key)
}
const names = Object.keys(configuration.resources).map(key => paths[key])
assert(names.every(Boolean) && new Set(names).size === names.length, "missing or aliased layout role")
assert.equal(paths.settings, "settings.json", "unexpected preference path")
assert.equal(paths.config, "config.jsonc", "unexpected user capability path")
assert.equal(paths.engineConfig, "state/engine/user-last-good.jsonc", "unexpected derived path")

const projection = configuration.resources.engineConfig
const purpose = declarations(projection.purposeType).get("EnginePurpose").type
assert(ts.isUnionTypeNode(purpose))
// U-28: native runs one primary engine; the pinned legacy union may name purposes native never starts.
assert.deepEqual(projection.purposes, ["interactive"], "native engine purpose must be the single primary engine")
const legacyPurposes = new Set(purpose.types.map(t => t.literal.text))
assert(projection.purposes.every(p => legacyPurposes.has(p)), "engine purpose missing from EnginePurpose")
assert(declarations(projection.resolver).has("explicitConfigPath"), "missing projection resolver")

const schema = declarations(contracts[configuration.document].source).get(configuration.document)
assert(ts.isTypeLiteralNode(schema.type))
assert.deepEqual(
  Object.keys(configuration.sections).sort(),
  schema.type.members.map(m => m.name.text).sort(),
  "settings section coverage",
)
const defaults = literal(initializer(contracts.SettingsWriteResult.source, "CODEPUPPY_SETTINGS_DEFAULTS"))
const document = initializer(contracts[configuration.document].source, "defaults", "readUserSettingsFile")
// 原生端的设置文档比旧端少这 16 个字段：15 个在正式版只校验、不使用；autoApprove 在正式版有效，按 U-27 移除。
// 旧端生产者不改，所以先从它的默认值里去掉这些字段，再逐项比较留下的字段；旧端多出别的字段仍会失败。
const retired = {
  general: [
    "autoSave", "showFileTree", "showNavigation", "showSearch", "showStatus", "showTerminal",
    "showReasoningSummaries", "shellToolPartsExpanded", "editToolPartsExpanded", "showSessionProgressBar",
    "mobileTitlebarPosition", "shouldDisplayTabsToast",
  ],
  appearance: ["mono", "sans", "terminal"],
  permissions: ["autoApprove"],
}
for (const [group, fields] of Object.entries(retired)) {
  for (const field of fields) {
    assert(field in defaults[group], "retired setting unknown to the producer: " + group + "." + field)
    delete defaults[group][field]
  }
  if (!Object.keys(defaults[group]).length) delete defaults[group]
}
// 正式版第一次启动时会把这几项写成与字面默认值不同的值，用户装好后看到的就是这里的值。原生端没有「先写字面值、
// 启动后再改一遍」这一步，所以它的默认值直接等于改过之后的值。旧端不再这样写，或字面默认值已经相同，这里都会失败。
const firstStart = read("packages/ui-mac/src/main/codepuppy-defaults.ts")
for (const [group, field, value] of [["general", "showCustomAgents", true]]) {
  assert(firstStart.includes(`next.${group}.${field} = ${value}\n`), "setting is not written at the first start: " + group + "." + field)
  assert.notEqual(defaults[group][field], value, "first start writes the literal default: " + group + "." + field)
  defaults[group][field] = value
}
assert.deepEqual(load(configuration.example), literal(document, defaults), "settings sample drift")

// Full 88-entry authority registry verification + mandatory desktop Rust binding for every packages/ui-mac/ entry.
const entries = JSON.parse(read(authority.registry)).entries
const active = new Map(entries.filter(row => !row.retired).map(row => [row.id, row]))
const external = new Set([...authority.opencode, ...authority.platform])
assert.equal(new Set(entries.map(row => row.id)).size, entries.length, "duplicate registry ID")
for (const row of entries) {
  assert(!external.has(row.id), "registry decision reassigned: " + row.id)
  assert(!row.blocked, "unresolved registry decision: " + row.id)
  if (row.retired) continue
  assert(row.mechanism?.file && row.tests?.length, "missing evidence: " + row.id)
}
const desktopBound = new Map()
for (const [role, ids] of Object.entries(authority.codepuppyBindings)) {
  assert(Object.hasOwn(writers, role), role)
  for (const id of ids) {
    assert(active.has(id), "unknown or retired desktop decision: " + id)
    assert(!desktopBound.has(id), "duplicate desktop decision binding: " + id)
    desktopBound.set(id, role)
  }
}
const extBound = new Map()
for (const [role, ids] of Object.entries(authority.engineExtensionBindings)) {
  assert(Object.hasOwn(writers, role), role)
  for (const id of ids) {
    assert(active.has(id), "unknown or retired engine-extension decision: " + id)
    assert(!desktopBound.has(id) && !extBound.has(id), "duplicate decision binding: " + id)
    extBound.set(id, role)
  }
}
for (const [id, row] of active) {
  if (row.mechanism.file.startsWith("packages/ui-mac/")) {
    assert(desktopBound.has(id), `packages/ui-mac/ authority decision must bind to a desktop Rust module: ${id}`)
  } else {
    assert(desktopBound.has(id) || extBound.has(id), `unmapped active authority decision: ${id}`)
  }
}

if (process.argv[3] === "--decision") {
  const row = entries.find(r => r.id === process.argv[4])
  assert(row, "decision not found in pinned registry")
  const desktopRole = desktopBound.get(row.id)
  const extRole = extBound.get(row.id)
  const role = desktopRole ?? extRole
  const result = {
    alphaCode,
    id: row.id,
    decision: row.decision,
    adr: row.adr,
    status: row.retired ? "retired" : "active",
    retired: row.retired,
    enforcement: desktopRole ? "desktop-rust" : extRole ? "ext-in-engine" : null,
    proposedDesktopModule: role ? writers[role] : null,
    evidence: row.retired ? undefined : { mechanism: row.mechanism, tests: row.tests },
  }
  await new Promise(done => process.stdout.write(JSON.stringify(result, null, 2) + "\n", done))
  process.exit(0)
}
console.log(
  "Verified settings sample, 68 layout keys, 15 SQLite tables and 100% authority coverage:",
  active.size,
  "active,",
  entries.length - active.size,
  "retired",
)

// Exhaustive TypeScript compiler check over all 4 domain recovery tables (including PreflightBlockReason).
const selected = {
  SelectedVerdict: ["SelectedVerdict"],
  PreflightBlockReason: ["PreflightBlockReason"],
  PromptAdmission: ["PromptAdmission", "SendFailure"],
  SettingsWriteResult: ["CodePuppySettings", "SettingsAuthority", "SettingsWriteResult"],
}
const aliases = []
const emittedSymbols = new Set()
for (const [name, symbols] of Object.entries(selected)) {
  const exported = declarations(contracts[name].source)
  for (const symbol of symbols) {
    if (emittedSymbols.has(symbol)) continue
    emittedSymbols.add(symbol)
    const node = exported.get(symbol)
    assert(node && ts.isTypeAliasDeclaration(node), symbol)
    aliases.push(node.getText())
  }
}
const checked =
  aliases.join("\n") +
  `
type Rejected = Extract<PromptAdmission, { admitted: false }>["failure"]
type SelectionAction = "show-account-state" | "show-existing-billing-entry" | "keep-selection-show-unavailable"
type PreflightAction = "wait-for-engine-facts" | "prompt-login-keep-input"
                     | "guide-login-or-byok-setup" | "keep-selection-explain-unregistered"
type RejectionAction = "keep-draft-show-conflict" | "keep-draft-correct-input"
                    | "return-to-session-recovery" | "keep-draft-check-selection"
type WriteAction = "keep-current-correct-input" | "keep-current-report-read-error"
                 | "reread-merge-unrelated-fields" | "verify-persisted-revision"
type Cases<K extends string, A> = [K] extends [never] ? never : string extends K ? never : Record<K, A>
type Recovery = {
  SelectedVerdict: Cases<Extract<SelectedVerdict, { ok: false }>["reason"], SelectionAction>
  PreflightBlockReason: Cases<PreflightBlockReason, PreflightAction>
  PromptAdmission: [Rejected] extends [never] ? never : {
    [K in Rejected["kind"]]: K extends "definite"
      ? Cases<Extract<Rejected, {kind: "definite"}>["error"], RejectionAction>
      : K extends "ambiguous" ? Cases<Extract<Rejected, {kind: "ambiguous"}>["cause"], "reconcile-by-message-id"> : never
  }
  SettingsWriteResult: Cases<Extract<SettingsWriteResult, { ok: false }>["code"], WriteAction>
}
const actions = ${JSON.stringify(recovery)} as const satisfies Recovery
`
const file = resolve(root, "codepuppy-contract-draft.ts")
const options = { noEmit: true, strict: true, types: [], target: ts.ScriptTarget.ES2022, lib: ["lib.es2022.d.ts"] }
const host = ts.createCompilerHost(options)
const original = host.getSourceFile.bind(host)
host.getSourceFile = (path, ...args) =>
  path === file ? ts.createSourceFile(path, checked, options.target, true) : original(path, ...args)
const program = ts.createProgram([file], options, host)
const errors = ts.getPreEmitDiagnostics(program)
if (errors.length) throw Error(ts.formatDiagnostics(errors, host))
console.log(
  candidate ? "Candidate contracts verified:" : "Pinned contract sources and sample coverage verified:",
  Object.keys(contracts).length,
  "contracts,",
  Object.keys(recovery).length,
  "recovery tables. TypeScript",
  ts.version,
)
