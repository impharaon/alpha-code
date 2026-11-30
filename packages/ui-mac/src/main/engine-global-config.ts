import { existsSync, globSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync } from "node:fs"
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path"
import type { NormalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-shape"
import type { AppEnvironment } from "./codepuppy-environment"
import { migrationContains, migrationDirectory, migrationManifest, readMigrationRecord, stageMigrationTree, verifyMigrationFile, writeMigrationJson, writeMigrationRecord, type MigrationFile, type SovereigntyMigrationRecord } from "./sovereignty-migration"
import { fsyncDirSync } from "./ext-atomic-fs"

export const ENGINE_GLOBAL_IMPORTED_FILE = "opencode.json"
export const ENGINE_GLOBAL_FACTORY_FILE = "opencode.jsonc"
export const ENGINE_GLOBAL_IMPORT_RECORD = "codepuppy-import.json"

type OpenCodeImportRecord = {
  version: 1
  importedAt: string
  source: string
  imported: string[]
  skipped: { path: string; reason: "not-allowed" | "code" | "factory-owned-name" | "link-outside-source" | "unresolvable" | "normalize-dropped" }[]
  rewritten: { from: string; to: string }[]
}
const IMPORT_KEYS = new Set(["agents", "commands", "instructions", "skills", "permissions", "formatter", "lsp", "watcher", "shell"])
const IMPORT_ENTRIES = ["AGENTS.md", "agent", "agents", "mode", "modes", "command", "commands", "skill", "skills"]

/** Main only. The import record and every copied entity become visible as one directory publication. */
export function migrateEngineGlobalConfig(input: { userData: string; globalRoot: string; config: string; standalone: string; home: string; environment: AppEnvironment; factoryCommands: readonly string[] }, normalizeEngineConfigDocument: NormalizeEngineConfigDocument) {
  const completed = readMigrationRecord(input.userData, "engine-config", input.environment, input.config)
  if (completed) return completed
  const directory = join(migrationDirectory(input.userData), "engine-config")
  const staging = join(directory, "staging")
  const previous = `${input.config}.sovereignty-prev`
  const journal = join(directory, "journal.json")
  if (!existsSync(input.config) && existsSync(previous)) renameSync(previous, input.config)
  if (existsSync(journal)) {
    const saved: { manifest: MigrationFile[]; record: SovereigntyMigrationRecord } = JSON.parse(readFileSync(journal, "utf8"))
    if (saved.record.environment !== input.environment || saved.record.target !== input.config) throw new Error(`invalid engine config migration journal: ${journal}`)
    if (existsSync(staging)) {
      saved.manifest.forEach(entry => verifyMigrationFile(join(staging, entry.path), entry))
      publishGlobalConfig(input.config, staging, previous)
    } else saved.manifest.forEach(entry => verifyMigrationFile(join(input.config, entry.path), entry))
    writeMigrationRecord(input.userData, saved.record)
    return saved.record
  }
  const adopted = join(input.globalRoot, "engine-global")
  const oldRecord = join(adopted, ENGINE_GLOBAL_IMPORT_RECORD)
  const validOldRecord = existsSync(oldRecord) && readValidImportRecord(oldRecord)
  const source = validOldRecord ? adopted : input.standalone
  const canonical = existsSync(source) ? realpathSync(source) : resolve(source)
  const record: OpenCodeImportRecord = { version: 1, importedAt: new Date().toISOString(), source: canonical, imported: [], skipped: [], rewritten: [] }
  if (existsSync(staging)) rmSync(staging, { recursive: true })
  mkdirSync(staging, { recursive: true, mode: 0o700 })
  const copied = new Set<string>()
  const copy = (file: string, name: string, ancestors: readonly string[] = []) => {
    if (copied.has(name)) return
    let actual: string
    try {
      actual = realpathSync(file)
    } catch (error) {
      if (error instanceof Error && "code" in error && ["ENOENT", "ELOOP", "ENOTDIR"].includes(String(error.code))) { record.skipped.push({ path: name, reason: "unresolvable" }); return }
      throw error
    }
    if (!migrationContains(canonical, actual) || ancestors.includes(actual)) { record.skipped.push({ path: name, reason: "link-outside-source" }); return }
    const segments = relative(canonical, actual).split(sep)
    if (segments.some(segment => ["plugin", "plugins", "tool", "tools", "node_modules"].includes(segment)) || ["package.json", "package-lock.json", "bun.lock", "bun.lockb", "yarn.lock", "pnpm-lock.yaml"].includes(basename(actual))) { record.skipped.push({ path: name, reason: "code" }); return }
    const named = basename(actual).replace(/\.md$/, "")
    if ((segments.some(segment => ["command", "commands"].includes(segment)) && input.factoryCommands.includes(named)) || segments.some(segment => ["agent", "agents", "mode", "modes"].includes(segment)) && named.startsWith("codepuppy-")) { record.skipped.push({ path: name, reason: "factory-owned-name" }); return }
    copied.add(name)
    if (lstatSync(actual).isDirectory()) {
      mkdirSync(join(staging, name), { recursive: true, mode: 0o700 })
      readdirSync(actual).forEach(entry => copy(join(actual, entry), join(name, entry), [...ancestors, actual]))
      return
    }
    stageMigrationTree(actual, canonical, staging, name)
    record.imported.push(name)
  }
  const copyReference = (file: string) => {
    const name = relative(canonical, file)
    if (!migrationContains(canonical, file)) return
    if (existsSync(file)) copy(file, name)
    else globSync(name, { cwd: canonical }).forEach(entry => copy(join(canonical, entry), entry))
  }
  const reference = (value: string, kind: "file" | "path") => {
    const expanded = value.startsWith("~/") ? join(input.home, value.slice(2)) : value
    if (kind === "path" && !isAbsolute(expanded)) return value
    const file = resolve(canonical, expanded)
    const inside = migrationContains(canonical, file)
    if (inside) copyReference(file)
    const next = inside ? (kind === "file" && !isAbsolute(expanded) ? value : join(input.config, relative(canonical, file))) : kind === "file" && !isAbsolute(expanded) ? file : value
    if (next !== value) record.rewritten.push({ from: value, to: next })
    return next
  }
  const rewrite = (value: unknown, key?: string): unknown => {
    if (typeof value === "string") {
      const tokens = value.replace(/\{file:([^}]+)\}/g, (_, file: string) => `{file:${reference(file, "file")}}`)
      return key === "instructions" || key === "skills" ? reference(tokens, "path") : tokens
    }
    if (Array.isArray(value)) return value.map(item => rewrite(item, key))
    if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([name, entry]) => [name, rewrite(entry, name)]))
    return value
  }
  if (validOldRecord) {
    stageMigrationTree(canonical, canonical, staging, "")
    const imported = join(staging, ENGINE_GLOBAL_IMPORTED_FILE)
    if (existsSync(imported)) {
      const normalized = normalizeEngineConfigDocument(readFileSync(imported, "utf8"))
      if (normalized.check.status !== "loaded" || !normalized.encoded) throw new Error(`adopted engine config rejected: ${imported}`)
      writeMigrationJson(imported, rewrite(normalized.encoded))
    }
  } else if (existsSync(source)) {
    const document: Record<string, unknown> = {}
    for (const name of [ENGINE_GLOBAL_IMPORTED_FILE, ENGINE_GLOBAL_FACTORY_FILE]) {
      const file = join(source, name)
      if (!existsSync(file)) continue
      const normalized = normalizeEngineConfigDocument(readFileSync(file, "utf8"))
      if (normalized.check.status !== "loaded" || !normalized.encoded) throw new Error(`engine config import rejected: ${file}`)
      normalized.check.ignored.forEach(path => record.skipped.push({ path: `${name}#${path}`, reason: "normalize-dropped" }))
      for (const [key, original] of Object.entries(normalized.encoded)) {
        if (!IMPORT_KEYS.has(key)) { record.skipped.push({ path: `${name}#${key}`, reason: "not-allowed" }); continue }
        const filtered = original && typeof original === "object" && !Array.isArray(original) && ["agents", "commands"].includes(key)
          ? Object.fromEntries(Object.entries(original).filter(([id]) => key === "agents" ? !id.startsWith("codepuppy-") : !input.factoryCommands.includes(id)))
          : original
        const value = rewrite(filtered, key)
        document[key] = ["agents", "commands"].includes(key) ? { ...(document[key] as object ?? {}), ...(value as object) } : Array.isArray(value) && ["instructions", "skills", "permissions"].includes(key) ? [...(Array.isArray(document[key]) ? document[key] : []), ...value] : value
        record.imported.push(`${name}#${key}`)
      }
    }
    IMPORT_ENTRIES.filter(name => existsSync(join(source, name))).forEach(name => copy(join(source, name), name))
    writeMigrationJson(join(staging, ENGINE_GLOBAL_IMPORTED_FILE), document)
  } else writeMigrationJson(join(staging, ENGINE_GLOBAL_IMPORTED_FILE), {})
  if (!validOldRecord) writeMigrationJson(join(staging, ENGINE_GLOBAL_IMPORT_RECORD), record)
  // Preserve target-side user/escape-hatch writes; the generated factory layer will be written by main afterwards.
  if (existsSync(input.config)) {
    const existing = realpathSync(input.config)
    readdirSync(existing).filter(name => name !== ENGINE_GLOBAL_FACTORY_FILE).forEach(name => {
      stageMigrationTree(join(existing, name), existing, staging, name)
    })
  }
  const all = migrationManifest(staging)
  const receipt: SovereigntyMigrationRecord = { v: 1, slice: "engine-config", environment: input.environment, source: existsSync(source) ? canonical : null, target: input.config, outcome: existsSync(source) ? "copied" : "empty", files: all.map(entry => entry.path), notes: [] }
  writeMigrationJson(journal, { manifest: all, record: receipt })
  publishGlobalConfig(input.config, staging, previous)
  writeMigrationRecord(input.userData, receipt)
  return receipt
}

function validImportRecord(value: unknown): value is OpenCodeImportRecord {
  if (!value || typeof value !== "object") return false
  const record = value as OpenCodeImportRecord
  return record.version === 1 && typeof record.importedAt === "string" && typeof record.source === "string" && Array.isArray(record.imported) && Array.isArray(record.skipped) && Array.isArray(record.rewritten)
}

function readValidImportRecord(file: string) {
  try { return validImportRecord(JSON.parse(readFileSync(file, "utf8"))) } catch (error) { if (error instanceof SyntaxError) return false; throw error }
}

function publishGlobalConfig(target: string, staging: string, previous: string) {
  mkdirSync(dirname(target), { recursive: true, mode: 0o700 })
  if (existsSync(previous)) rmSync(previous, { recursive: true })
  if (existsSync(target)) renameSync(target, previous)
  try {
    renameSync(staging, target)
    fsyncDirSync(dirname(target))
  } catch (error) {
    if (existsSync(previous)) renameSync(previous, target)
    throw error
  }
}
