import { randomUUID } from "node:crypto"
import { existsSync, lstatSync, readFileSync, readdirSync, realpathSync } from "node:fs"
import { join, relative, resolve, sep } from "node:path"
import { applyEdits, modify, parseTree, type Node, type ParseError } from "jsonc-parser"
import { USER_DATA_LAYOUT } from "./user-data-layout"
import { LEGACY_USER_DATA } from "./naming-migration-map"
import { tryAcquireBundleLock } from "./ext-bundle-lock"
import { mcpServerTruthPath } from "./mcp-server-truth"
import { writeFileAtomicSync } from "./ext-atomic-fs"
import { canonicalMigrationTarget, migrationDirectory, publishMigrationFiles, readMigrationRecord, stageMigrationTree, writeMigrationJson, writeMigrationRecord, type MigrationFile, type SovereigntyMigrationRecord } from "./sovereignty-migration"
import type { AppEnvironment } from "./codepuppy-environment"

export const APP_IDS = { prod: "com.tide.codepuppy", beta: "com.tide.codepuppy.beta", dev: "com.tide.codepuppy.dev" } as const
export const LEGACY_APP_IDS = { prod: "ai.opencode.desktop", beta: "ai.opencode.desktop.beta", dev: "ai.opencode.desktop.dev" } as const

type UserDataMigrationInput = { userData: string; legacyUserData: string; environment: AppEnvironment }
type UserDataMigrationJournal = {
  v: 1
  environment: AppEnvironment
  source: string
  phase: "1a-staging" | "1a-published"
  manifest: MigrationFile[]
}
export type UserDataMigration = { record?: SovereigntyMigrationRecord; journal?: UserDataMigrationJournal; outcome: "copied" | "empty" | "existing-target" }

const NAMING_DIRECTORY = "codepuppy-naming-migration"
const USER_FILES = new Set<string>([
  USER_DATA_LAYOUT.auth, USER_DATA_LAYOUT.pkce, USER_DATA_LAYOUT.byokKeys, USER_DATA_LAYOUT.secrets, USER_DATA_LAYOUT.mcpSecrets,
  USER_DATA_LAYOUT.envFile, USER_DATA_LAYOUT.connections, USER_DATA_LAYOUT.endpoints, USER_DATA_LAYOUT.surfaces,
  "default.dat", "opencode.settings", "opencode.updater", "opencode.global.dat", USER_DATA_LAYOUT.dbBackups,
  "chat-archive-cursor.json", "artifact-quota-machine-id", USER_DATA_LAYOUT.liveModels, USER_DATA_LAYOUT.byokCatalog,
  USER_DATA_LAYOUT.appliedCatalog, USER_DATA_LAYOUT.discoveredEndpoints, USER_DATA_LAYOUT.shellEnv, "remote-catalog.json", "catalog-channel-state.json",
  ...Object.values(LEGACY_USER_DATA),
])

export function legacyCodePuppyInstallation(source: string) {
  if (!existsSync(source)) return false
  return [USER_DATA_LAYOUT.auth, USER_DATA_LAYOUT.byokKeys, join(USER_DATA_LAYOUT.connections, "records.json"), LEGACY_USER_DATA.auth, LEGACY_USER_DATA.byokKeys, join(LEGACY_USER_DATA.connections, "records.json")].some(name => existsSync(join(source, name))) || completedNamingJournal(source)
}

function completedNamingJournal(source: string) {
  const file = join(source, NAMING_DIRECTORY, "journal.json")
  if (!existsSync(file)) return false
  try {
    return JSON.parse(readFileSync(file, "utf8"))?.status === "complete"
  } catch (error) {
    if (error instanceof SyntaxError) return false
    throw error
  }
}

export function hasUserDataContent(target: string) {
  if (!existsSync(target)) return false
  return readdirSync(target).some(name => {
    if (["engine-scratch-cwd", "logs", "Crashpad"].includes(name) || name.startsWith("Singleton")) return false
    if (name === "state" && lstatSync(join(target, name)).isDirectory() && !lstatSync(join(target, name)).isSymbolicLink())
      return readdirSync(join(target, name)).some(entry => entry !== "migrations")
    return true
  })
}

/** Stage 1a is synchronous and never writes the completion marker. */
export function prepareUserDataMigration(input: UserDataMigrationInput): UserDataMigration {
  const record = readMigrationRecord(input.userData, "user-data", input.environment, input.userData)
  if (record) return { record, outcome: record.outcome === "copied" ? "copied" : record.outcome === "existing-target" ? "existing-target" : "empty" }
  const directory = join(migrationDirectory(input.userData), "user-data")
  const journalPath = join(directory, "journal.json")
  const saved: UserDataMigrationJournal | undefined = existsSync(journalPath) ? JSON.parse(readFileSync(journalPath, "utf8")) : undefined
  if (saved && (saved.v !== 1 || saved.environment !== input.environment || !["1a-staging", "1a-published"].includes(saved.phase) || !Array.isArray(saved.manifest))) throw new Error(`invalid user-data migration journal: ${journalPath}`)
  if (saved?.phase === "1a-published") return { journal: saved, outcome: "copied" }
  if (!saved && hasUserDataContent(input.userData)) return { outcome: "existing-target" }
  if (!saved && !legacyCodePuppyInstallation(input.legacyUserData)) return { outcome: "empty" }
  const source = saved?.source ?? realpathSync(input.legacyUserData)
  const journal: UserDataMigrationJournal = saved ?? { v: 1, environment: input.environment, source, phase: "1a-staging", manifest: [] }
  writeMigrationJson(journalPath, journal)
  const staging = join(directory, "staging")
  if (!journal.manifest.length) {
    const names = readdirSync(source).filter(name => USER_FILES.has(name) || /^opencode\.(workspace|draft)\.[A-Za-z0-9._-]+\.[A-Za-z0-9._-]+\.dat$/.test(name) || /^opencode\.window\.[A-Za-z0-9._-]+\.dat$/.test(name) || name === NAMING_DIRECTORY && completedNamingJournal(source))
    journal.manifest = names.flatMap(name => stageMigrationTree(join(source, name), source, staging, name))
    if (existsSync(join(source, NAMING_DIRECTORY)) && !completedNamingJournal(source))
      stageMigrationTree(join(source, NAMING_DIRECTORY), source, directory, "legacy-naming-journal")
    writeMigrationJson(journalPath, journal)
  }
  // Both spellings may exist in an old root. Preserve the historical bytes in staging, publish the current one.
  const current = new Set(journal.manifest.map(file => file.path.split(sep)[0]))
  const shadowed = new Set<string>(Object.entries(LEGACY_USER_DATA).filter(([key, old]) => current.has(old) && current.has(USER_DATA_LAYOUT[key as keyof typeof LEGACY_USER_DATA])).map(([, old]) => old))
  publishMigrationFiles(staging, input.userData, journal.manifest.filter(file => !shadowed.has(file.path.split(sep)[0])))
  journal.phase = "1a-published"
  writeMigrationJson(journalPath, journal)
  return { journal, outcome: "copied" }
}

export function credentialRefRemap(source: string, target: string) {
  const fromPrefixes = [...new Set([resolve(source), realpathSync(source)])]
  const stores: readonly string[] = [USER_DATA_LAYOUT.secrets, USER_DATA_LAYOUT.mcpSecrets, USER_DATA_LAYOUT.envFile, USER_DATA_LAYOUT.auth, USER_DATA_LAYOUT.pkce, USER_DATA_LAYOUT.byokKeys]
  const names = new Map([...stores.map(name => [name, name] as const), ...Object.entries(LEGACY_USER_DATA).filter(([key]) => stores.includes(USER_DATA_LAYOUT[key as keyof typeof LEGACY_USER_DATA])).map(([key, name]) => [name, USER_DATA_LAYOUT[key as keyof typeof LEGACY_USER_DATA]] as const)])
  const to = resolve(target)
  return (value: string) => value.replace(/\{file:([^}]+)\}/g, (token, file: string) => {
    for (const prefix of fromPrefixes) for (const [old, current] of names) {
      const base = join(prefix, old)
      if (file === base || file.startsWith(base + sep)) return `{file:${join(to, current)}${file.slice(base.length)}}`
    }
    return token
  })
}

/** Keeps JSONC comments and changes values, never property names or text outside a reference. */
function rewriteDocument(text: string, rewrite: (value: string) => string, settings: boolean, dataHome: string) {
  const errors: ParseError[] = []
  const tree = parseTree(text, errors, { allowTrailingComma: true })
  if (!tree || errors.length) throw new Error("credential reference migration: invalid JSON/JSONC document")
  const edits: { offset: number; length: number; content: string }[] = []
  const visit = (node: Node) => {
    if (node.type === "property") {
      if (node.children?.[1]) visit(node.children[1])
      return
    }
    if (node.type === "string") {
      const next = rewrite(node.value as string)
      if (next !== node.value) edits.push({ offset: node.offset, length: node.length, content: JSON.stringify(next) })
    }
    node.children?.forEach(visit)
  }
  if (settings) {
    const secretRefs = tree.children?.find(node => node.children?.[0]?.value === "secretRefs")?.children?.[1]
    if (secretRefs) visit(secretRefs)
  } else visit(tree)
  const rewritten = applyEdits(text, edits)
  return settings ? applyEdits(rewritten, modify(rewritten, ["dataHome"], dataHome, {})) : rewritten
}

/** Stage 1b runs after naming/keychain and before any credential reader or GC. */
export function finishUserDataMigration(input: UserDataMigrationInput & { migration: UserDataMigration; globalRoot: string; stateBase: string; dataHome: string }) {
  if (input.migration.record) return input.migration.record
  const files: string[] = []
  if (input.migration.journal) {
    const acquired = tryAcquireBundleLock(input.globalRoot, { txId: `sovereignty-${randomUUID()}` })
    if (!acquired.ok) throw new Error(`credential reference migration: config busy (${acquired.reason})`)
    try {
      const rewrite = credentialRefRemap(input.legacyUserData, input.userData)
      const store = join(input.globalRoot, "ext-store")
      const documents = [join(input.globalRoot, "codepuppy.jsonc"), mcpServerTruthPath(input.stateBase, input.environment), ...(existsSync(store) ? readdirSync(store).map(name => join(store, name, "package-settings.json")) : [])]
      for (const file of documents.filter(file => existsSync(file))) {
        const text = readFileSync(file, "utf8")
        const next = rewriteDocument(text, rewrite, file.endsWith(`${sep}package-settings.json`), input.dataHome)
        if (text === next) continue
        writeFileAtomicSync(file, next, { mode: 0o600 })
        files.push(relative(input.globalRoot, file))
      }
    } finally {
      acquired.lock.release()
    }
  }
  const record: SovereigntyMigrationRecord = {
    v: 1, slice: "user-data", environment: input.environment,
    source: input.migration.journal?.source ?? null, target: canonicalMigrationTarget(input.userData), outcome: input.migration.outcome,
    files: [...(input.migration.journal?.manifest.map(file => file.path) ?? []), ...files],
    notes: existsSync(join(migrationDirectory(input.userData), "user-data", "legacy-naming-journal")) ? ["legacy-naming-journal-unfinished"] : [],
  }
  writeMigrationRecord(input.userData, record)
  return record
}
