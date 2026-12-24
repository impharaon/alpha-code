import { USER_DATA_LAYOUT } from "../../../ext/host/main/user-data-layout"
import { createHash, randomUUID } from "node:crypto"
import { closeSync, existsSync, fstatSync, linkSync, lstatSync, mkdirSync, openSync, readFileSync, readdirSync, realpathSync, statSync, unlinkSync } from "node:fs"
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path"
import { fsyncDirSync, writeFileAtomicSync } from "../../../ext/host/main/ext-atomic-fs"
import type { AppEnvironment } from "../../../ext/host/main/codepuppy-environment"

export type SovereigntySlice = "user-data" | "engine-data" | "engine-config"
export type SovereigntyMigrationRecord = {
  v: 1
  slice: SovereigntySlice
  environment: AppEnvironment
  source: string | null
  target: string
  outcome: "copied" | "empty" | "existing-target" | "explicit-database" | "cleared"
  files: string[]
  notes: ("legacy-naming-journal-unfinished" | "db-wal-without-shm-recovered")[]
}
export type MigrationFile = { path: string; sha256: string; size: number }

export function migrationDirectory(userData: string) {
  return join(userData, USER_DATA_LAYOUT.migrations)
}

export function migrationMarker(userData: string, slice: SovereigntySlice) {
  return join(migrationDirectory(userData), `sovereignty-${slice}-v1.json`)
}

export function readMigrationRecord(userData: string, slice: SovereigntySlice, environment: AppEnvironment, target: string): SovereigntyMigrationRecord | undefined {
  const file = migrationMarker(userData, slice)
  if (!existsSync(file)) return
  const value: unknown = JSON.parse(readFileSync(file, "utf8"))
  if (!value || typeof value !== "object" || Array.isArray(value)) return
  const record = value as SovereigntyMigrationRecord
  if (Object.keys(record).sort().join() !== "environment,files,notes,outcome,slice,source,target,v" || record.v !== 1 || record.slice !== slice || record.environment !== environment || record.target !== canonicalMigrationTarget(target)) return
  if (record.source !== null && (typeof record.source !== "string" || !isAbsolute(record.source))) return
  if (!["copied", "empty", "existing-target", "explicit-database", "cleared"].includes(record.outcome) || !Array.isArray(record.files) || !record.files.every(item => typeof item === "string") || !Array.isArray(record.notes) || !record.notes.every(item => ["legacy-naming-journal-unfinished", "db-wal-without-shm-recovered"].includes(item))) return
  return record
}

/** Resolve existing ancestors too, without creating an absent target just to inspect its marker. */
export function canonicalMigrationTarget(target: string): string {
  if (target === ":memory:") return target
  if (existsSync(target)) return realpathSync(target)
  const parent = dirname(target)
  if (parent === target) return resolve(target)
  return join(canonicalMigrationTarget(parent), relative(parent, target))
}

export function writeMigrationRecord(userData: string, record: SovereigntyMigrationRecord) {
  writeMigrationJson(migrationMarker(userData, record.slice), { ...record, target: canonicalMigrationTarget(record.target) })
}

export function writeMigrationJson(file: string, value: unknown) {
  mkdirSync(dirname(file), { recursive: true, mode: 0o700 })
  writeFileAtomicSync(file, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600 })
}

export function migrationContains(root: string, file: string) {
  const rel = relative(root, file)
  return rel === "" || rel !== ".." && !rel.startsWith(`..${sep}`) && !isAbsolute(rel)
}

/** Materialize source entities; no source symlink survives in staging or can escape the source tree. */
export function stageMigrationTree(source: string, root: string, staging: string, name: string, ancestors: readonly string[] = []): MigrationFile[] {
  const actual = realpathSync(source)
  if (!migrationContains(root, actual) || ancestors.includes(actual)) throw new Error(`migration source link escapes or cycles: ${source}`)
  if (statSync(actual).isDirectory()) {
    mkdirSync(join(staging, name), { recursive: true, mode: 0o700 })
    return readdirSync(actual).flatMap(entry => stageMigrationTree(join(actual, entry), root, staging, join(name, entry), [...ancestors, actual]))
  }
  for (;;) {
    const fd = openSync(actual, "r")
    try {
      const before = fstatSync(fd)
      if (!before.isFile()) throw new Error(`migration source is not a regular file: ${source}`)
      const bytes = readFileSync(fd)
      const after = fstatSync(fd)
      const current = statSync(source)
      if ([after, current].some(meta => meta.dev !== before.dev || meta.ino !== before.ino || meta.size !== before.size || meta.mtimeMs !== before.mtimeMs || meta.ctimeMs !== before.ctimeMs)) continue
      writeFileAtomicSync(join(staging, name), bytes, { mode: 0o600 })
      return [{ path: name, sha256: createHash("sha256").update(bytes).digest("hex"), size: bytes.length }]
    } finally {
      closeSync(fd)
    }
  }
}

export function verifyMigrationFile(file: string, entry: MigrationFile) {
  const meta = lstatSync(file)
  if (!meta.isFile() || meta.size !== entry.size || createHash("sha256").update(readFileSync(file)).digest("hex") !== entry.sha256)
    throw new Error(`migration manifest mismatch: ${file}`)
}

export function migrationManifest(root: string, name = ""): MigrationFile[] {
  return readdirSync(join(root, name)).flatMap(entry => {
    const file = join(name, entry)
    const meta = lstatSync(join(root, file))
    if (meta.isDirectory()) return migrationManifest(root, file)
    if (!meta.isFile()) throw new Error(`migration staging contains a non-file: ${file}`)
    return [{ path: file, size: meta.size, sha256: createHash("sha256").update(readFileSync(join(root, file))).digest("hex") }]
  })
}

/**
 * link is atomic and cannot overwrite a newly used target. Staging retains conflict/source bytes.
 * Each copy is first written as a `.sovereignty-*` temporary in `temporaryDirectory` (default: beside the target file), then
 * linked into place; it must be on the target's volume. DESIGN-engine-config-fence §10 D24: the user-data publish passes its
 * migration directory (inside C1), so no temporary copy of a credential ever appears in the desktop root.
 */
export function publishMigrationFiles(staging: string, target: string, manifest: readonly MigrationFile[], temporaryDirectory?: string) {
  mkdirSync(target, { recursive: true, mode: 0o700 })
  const root = realpathSync(target)
  for (const entry of manifest) {
    if (!migrationContains(resolve(target), resolve(target, entry.path)) || isAbsolute(entry.path)) throw new Error("invalid migration manifest path")
    verifyMigrationFile(join(staging, entry.path), entry)
    const file = join(target, entry.path)
    // A conflicting parent belongs to the target; do not traverse it or overwrite its contents.
    const parents = entry.path.split(sep).slice(0, -1)
    const blocked = parents.some((_, index) => {
      const parent = join(target, ...parents.slice(0, index + 1))
      return existsSync(parent) && (!lstatSync(parent).isDirectory() || lstatSync(parent).isSymbolicLink())
    })
    if (blocked || existsSync(file)) continue
    mkdirSync(dirname(file), { recursive: true, mode: 0o700 })
    if (!migrationContains(root, realpathSync(dirname(file)))) throw new Error(`migration target escapes root: ${file}`)
    const temporary = join(temporaryDirectory ?? dirname(file), `.sovereignty-${randomUUID()}`)
    writeFileAtomicSync(temporary, readFileSync(join(staging, entry.path)), { mode: 0o600 })
    try {
      linkSync(temporary, file)
      fsyncDirSync(dirname(file))
    } catch (error) {
      if (!(error instanceof Error && "code" in error && error.code === "EEXIST")) throw error
    } finally {
      unlinkSync(temporary)
    }
  }
}
