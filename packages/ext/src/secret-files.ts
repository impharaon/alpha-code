import { readExecutionFile } from "./execution"
import { readdir, readlink, realpath, stat } from "node:fs/promises"
import type { BigIntStats, Dirent } from "node:fs"
import path from "node:path"
import { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"
import { codepuppyCredentialValues } from "../../util/src/codepuppy-credentials"
import { credentialExtraction, documentValues, registeredCredentialUnits, secretScalar } from "./secret-values"
import {
  reportSecretMaskDiagnostic,
  secretMaskDiagnostic,
  secretMaskErrorCode,
  secretMaskFailure,
  tagSecretFailure,
  unreadableCode,
  type SecretMaskDiagnose,
  type UnreadableCode,
} from "./secret-diagnostics"

export function sourceVersion(value: Pick<BigIntStats, "dev" | "ino" | "size" | "mtimeNs" | "ctimeNs">) {
  return [value.dev, value.ino, value.size, value.mtimeNs, value.ctimeNs].join(":")
}

export async function resolveProtectedFile(file: string, roots: ProtectedFiles.ProtectedRoots) {
  const api = roots.platform === "win32" ? path.win32 : path
  const absolute = api.resolve(roots.directory, file)
  const lexical = ProtectedFiles.match({ path: absolute, roots })
  if (lexical) return lexical
  const target = await available(() => realpath(absolute))
  if (!target) return
  const direct = ProtectedFiles.match({ path: target, roots })
  if (direct) return direct
  for (const source of ProtectedFiles.sources(roots)) {
    const root = await available(() => realpath(source.root))
    if (!root) continue
    const relative = api.relative(root, target)
    if (relative === ".." || relative.startsWith(`..${api.sep}`) || api.isAbsolute(relative)) continue
    const match = ProtectedFiles.match({ path: api.join(source.root, relative), roots })
    if (match) return { ...match, path: target }
  }
}

/**
 * #1994 (DESIGN-desktop-sole-authority-and-ux §4.4.1-3): what one protected file version came to. A version whose bytes were
 * read is kept, so it is parsed and reported once; `deferred` is opened again at the next refresh (a lock ends without a new
 * stat). `failed` is an extraction failure of those fixed bytes (a broken document, a corrupt database): not parsed again,
 * but its coverage stays unknown at every refresh until the file changes. A read that failed for any other reason (EIO,
 * EMFILE, a database that would not open) is not kept: the next refresh reads it again.
 */
type SourceVersionResult =
  | { version: string; kind: "complete" | "fallback" | "unavailable" | "deferred" }
  | { version: string; kind: "failed"; failure: unknown }
/**
 * What one refresh found: whether a store it depends on is still held by a writer (its earlier values only), and the failure
 * of a protected source whose coverage is unknown — one that could not be read or parsed. Either way only the verified read
 * tools keep their output; anything that may print a file is hidden (§4.4.3).
 */
export type SecretRefreshReport = { readonly deferred: boolean; readonly uncovered?: unknown }

/** SQLite result codes that are the database's own bytes, the same at every read of this version: SQLITE_CORRUPT, SQLITE_NOTADB. */
const CORRUPT_SQLITE = new Set([11, 26])
/** A failure of the bytes this version holds, not of reading them: it repeats at every read, so it is not retried. */
const extractionFailure = (cause: unknown) => {
  const code = secretMaskErrorCode(cause)
  if (code === "PARSE" || code === "UTF8") return true
  const errcode = cause && typeof cause === "object" ? (cause as { errcode?: unknown }).errcode : undefined
  return typeof errcode === "number" && CORRUPT_SQLITE.has(errcode & 0xff)
}

type EntryPlan = { readonly candidate: string; readonly descend: boolean; readonly link: boolean; resolved?: readonly (ProtectedFiles.ProtectedFile | undefined)[] }

/** The app's own credential stores, the list the fence plans into C1 (ui-mac codepuppy-secret-files.ts credentialLayout().fence). */
export type CredentialStorePaths = readonly { readonly path: string; readonly kind: "dir" | "file" }[]

export function createSecretFiles(
  roots: ProtectedFiles.ProtectedRoots,
  credentialStores: CredentialStorePaths = [],
  diagnose: SecretMaskDiagnose = reportSecretMaskDiagnostic,
) {
  // Literal comparison on case-insensitive volumes (darwin and win32 defaults): fold so a case variant still matches.
  const fold = (file: string) => path.resolve(file).toLowerCase()
  const stores = credentialStores.map((store) => ({ kind: store.kind, path: fold(store.path) }))
  const under = (parent: string, child: string) => child === parent || child.startsWith(parent.endsWith(path.sep) ? parent : parent + path.sep)
  /** A store or a path inside a directory store. */
  const inStore = (file: string) => {
    const target = fold(file)
    return stores.some((store) => target === store.path || (store.kind === "dir" && under(store.path, target)))
  }
  /** That, or a directory holding a store: walking or resolving it would touch the store. */
  const reachesStore = (file: string) => inStore(file) || stores.some((store) => under(fold(file), store.path))
  const directories = new Map<string, { version: string; entries: Dirent[] }>()
  // Per source and directory version, whose entry names and kinds are then fixed: what each entry was found to be.
  const plans = new Map<string, { version: string; entries: EntryPlan[] }>()
  const files = new Map<string, SourceVersionResult>()
  /** Stores found held by a writer in the scan now running; a store not visited again is no longer waited on. */
  let deferredNow = new Set<string>()
  const deferredReported = new Map<string, string>()
  /** Sources whose coverage the scan now running could not establish, with their failure; one not visited again is clear. */
  let uncoveredNow = new Map<string, unknown>()
  /** The version and error class last reported per source: a retried read that fails the same way is not reported again. */
  const uncoveredReported = new Map<string, string>()
  const retained = new Map<string, Uint8Array>()
  const encrypted = new Map<string, Uint8Array[]>()
  const tracked = new Map<string, ProtectedFiles.ProtectedFile>()
  let snapshot: readonly Uint8Array[] = []
  const publishValues = () => { snapshot = [...retained.values(), ...[...encrypted.values()].flat()] }
  let pending: Promise<SecretRefreshReport> | undefined
  let requested = 0
  let completed = 0
  let disposed = false
  const remember = (values: readonly Uint8Array[]) => {
    if (disposed) return
    const previous = retained.size
    for (const value of values) if (value.length) retained.set(Buffer.from(value).toString("base64"), value)
    if (retained.size !== previous) publishValues()
  }
  /** A source whose coverage is unknown now: reported once per version and error class, hides what may print it (§4.4.3). */
  const uncover = (key: string, version: string, failure: unknown) => {
    uncoveredNow.set(key, failure)
    const reported = `${version}\0${secretMaskErrorCode(failure)}`
    if (uncoveredReported.get(key) === reported) return
    uncoveredReported.set(key, reported)
    diagnose(secretMaskDiagnostic({ phase: "refresh", outcome: "file-uncovered", cause: failure, sourceKind: "unknown" }))
  }
  const capture = async (file: ProtectedFiles.ProtectedFile, identity: BigIntStats) => {
    const key = `${identity.dev}:${identity.ino}:${file.profile}:${file.format}`
    // Several sources can reach one file; a read that failed is tried once per scan.
    if (uncoveredNow.has(key)) return
    let version = sourceVersion(identity)
    // Read: the source's bytes (and a database's sidecar versions). Extract: the values those fixed bytes hold.
    let stage: "read" | "extract" = "read"
    let values: Uint8Array[]
    let kind: "complete" | "fallback" = "complete"
    try {
      if (file.format === "sqlite")
        version = (
          await Promise.all(
            ["", "-wal", "-shm"].map(async (suffix) => {
              const info = await available(() => stat(file.path.replace(/-(?:wal|shm)$/, "") + suffix, { bigint: true }))
              return info ? sourceVersion(info) : "missing"
            }),
          )
        ).join("|")
      const known = files.get(key)
      if (known?.version === version) {
        if (known.kind === "failed") return uncover(key, version, known.failure)
        if (known.kind !== "deferred") return
      }
      if (file.format === "sqlite") values = await sqliteValues(file)
      else {
        const bytes = await readExecutionFile(file.path)
        stage = "extract"
        const extraction = credentialExtraction(file, bytes)
        values = extraction.values
        if (extraction.kind === "fallback") {
          kind = "fallback"
          diagnose(secretMaskDiagnostic({ phase: "refresh", outcome: "file-fallback", cause: secretMaskFailure(extraction.errorCode, "Protected file read by the superset scan"), sourceKind: file.profile }))
        }
      }
    } catch (cause) {
      const code = secretMaskErrorCode(cause)
      // §4.4.2 point 3: a store a writer holds past the busy timeout keeps its earlier values; it is opened again next time.
      if (file.format === "sqlite" && (code === "SQLITE_BUSY" || code === "SQLITE_LOCKED")) {
        files.set(key, { version, kind: "deferred" })
        deferredNow.add(key)
        if (deferredReported.get(key) !== version) {
          deferredReported.set(key, version)
          diagnose(secretMaskDiagnostic({ phase: "refresh", outcome: "file-deferred", cause, sourceKind: file.profile }))
        }
        return
      }
      // No process can read it: unavailable, no value (DESIGN-v033 §4.11.1); recorded by the caller.
      if (unreadableCode(cause)) {
        files.set(key, { version, kind: "unavailable" })
        throw cause
      }
      const failure = tagSecretFailure(cause, undefined, file.profile)
      // These bytes do not yield their values: kept for this version, so they are not parsed or reported again.
      if (stage === "extract" || extractionFailure(cause)) files.set(key, { version, kind: "failed", failure })
      // Otherwise reading failed (I/O, a database that would not open): nothing is kept, the next refresh reads it again.
      return uncover(key, version, failure)
    }
    if (file.profile === "encrypted-store") {
      for (const value of encrypted.get(file.path) ?? []) value.fill(0)
      encrypted.set(file.path, values)
      publishValues()
    } else remember(values)
    files.set(key, { version, kind })
    // Covered again: a later failure of this source is reported anew.
    uncoveredReported.delete(key)
  }
  // DESIGN-v033 §4.10: a protected file that no process can read is recorded once per path, phase and error class, and
  // again only after it was readable in between — a refresh runs on every tool event, a log line per refresh would not.
  const unavailable = new Map<string, UnreadableCode>()
  const unreadable = (file: ProtectedFiles.ProtectedFile, phase: "scan" | "refresh") => (code: UnreadableCode) => {
    const key = `${phase}\0${file.path}`
    if (unavailable.get(key) === code) return
    unavailable.set(key, code)
    diagnose(secretMaskDiagnostic({ phase, outcome: "file-unavailable", cause: { code }, sourceKind: file.profile }))
  }
  const readable = (file: ProtectedFiles.ProtectedFile, phase: "scan" | "refresh") => void unavailable.delete(`${phase}\0${file.path}`)
  // An unreadable source is recorded; any other failure is this file's alone (§4.4.2): the scan goes on, and while the file's
  // coverage is unknown each refresh reports it uncovered, named for this file's classification.
  const collect = async (file: ProtectedFiles.ProtectedFile, info: BigIntStats) => {
    // §4.4.2 point 3: protected from the read tool, never opened by the per-event collector.
    if (file.collect === false) return
    try {
      await capture(file, info)
      readable(file, "refresh")
    } catch (cause) {
      const code = unreadableCode(cause)
      if (code) unreadable(file, "refresh")(code)
      else uncover(`path\0${file.path}`, sourceVersion(info), tagSecretFailure(cause, undefined, file.profile))
    }
  }
  let registered: readonly string[] | undefined
  const scan = async (): Promise<SecretRefreshReport> => {
    deferredNow = new Set()
    uncoveredNow = new Map()
    await walkSources()
    const [uncovered] = uncoveredNow.values()
    return { deferred: deferredNow.size > 0, ...(uncoveredNow.size ? { uncovered } : {}) }
  }
  const walkSources = async () => {
    // Spec v7 BR-03: the values the app registered, from the engine process's credential table (design v3.6 §4.3.2). A table
    // this bundle cannot parse rejects the refresh, so that output is hidden (BR-07).
    const table = (() => {
      try {
        return codepuppyCredentialValues()
      } catch (cause) {
        throw tagSecretFailure(cause, "PARSE", "unknown")
      }
    })()
    if (table !== registered) {
      remember(table.flatMap(registeredCredentialUnits))
      registered = table
    }
    const sources = ProtectedFiles.sources(roots)
    // Design §10 SPEC5-04: HOME is itself a source root, and the stores live under it; they never count as inside a source.
    const inside = (file: string) => !reachesStore(file) && withinSources(sources, file)
    for (const [index, source] of sources.entries()) {
      const visited = new Set<string>()
      const walk = async (directory: string): Promise<void> => {
        if (disposed) return
        const identity = await available(() => stat(directory, { bigint: true }))
        if (!identity) {
          // Observe the nearest existing parent without treating siblings as sources.
          const parent = path.dirname(directory)
          if (parent !== directory) {
            const ancestor = await available(() => stat(parent, { bigint: true }))
            if (!ancestor) await walkMissing(parent)
            else await directoryEntries(parent, ancestor)
          }
          return
        }
        if (!identity.isDirectory()) return
        const key = `${identity.dev}:${identity.ino}`
        if (visited.has(key)) return
        visited.add(key)
        const entries = await directoryEntries(directory, identity)
        const version = sourceVersion(identity)
        const planKey = `${index}\0${directory}`
        let plan = plans.get(planKey)
        if (plan?.version !== version) {
          plan = {
            version,
            entries: entries.flatMap((entry): EntryPlan[] => {
              const candidate = path.join(directory, entry.name)
              // HOME as the project holds them: the walk ends at a store as a link does (SPEC5-04).
              if (inStore(candidate)) return []
              if (!entry.isDirectory() && !entry.isSymbolicLink()) return [{ candidate, descend: false, link: false }]
              const relative = path.relative(source.root, candidate).split(path.sep).join("/")
              // Published literal subtree exclusions prune IO; only Schema matches protected file paths.
              if (relative.split("/").some((segment) => source.exclude.includes(`**/${segment}`))) return []
              const descend = source.include.some((pattern) => canDescend(relative, pattern, roots.platform))
              return [{ candidate, descend, link: entry.isSymbolicLink() }]
            }),
          }
          plans.set(planKey, plan)
        }
        for (const item of plan.entries) {
          if (disposed) return
          const candidate = item.candidate
          // Design §10 SPEC5-04: a link is walked or resolved only while its literal target stays inside a source.
          if (item.link && (await literalTarget(candidate, inside)) === undefined) continue
          if (item.descend) await walk(candidate)
          let matches = item.resolved
          if (!matches) {
            const target = await available(() => realpath(candidate))
            if (!target) continue
            matches = [ProtectedFiles.match({ path: candidate, roots }), ProtectedFiles.match({ path: target, roots })]
            // A link's target can move while its directory stays the same; any other entry resolves the same until it does.
            if (!item.link) item.resolved = matches
          }
          if (!matches.some((file) => file !== undefined)) continue
          const matched = matches.find((file) => file !== undefined)!
          const info = await available(() => stat(candidate, { bigint: true }), unreadable(matched, "scan"))
          if (!info?.isFile()) continue
          readable(matched, "scan")
          for (const file of matches) if (file) await collect(file, info)
        }
      }
      await walk(source.root)
    }
    // Protected files outside every source (another project's, once read) are re-checked without listing their directory.
    for (const file of tracked.values()) {
      if (disposed) return
      // SPEC5-04 holds for registered files too: a link is read only while its literal target stays inside a source.
      if ((await literalTarget(file.path, inside, unreadable(file, "scan"))) === undefined) continue
      const info = await available(() => stat(file.path, { bigint: true }), unreadable(file, "scan"))
      if (!info) continue
      readable(file, "scan")
      if (info.isFile()) await collect(file, info)
    }
  }
  const directoryEntries = async (directory: string, identity: BigIntStats) => {
    const version = sourceVersion(identity)
    const previous = directories.get(directory)
    if (previous?.version === version) return previous.entries
    const entries = (await available(() => readdir(directory, { withFileTypes: true }))) ?? []
    directories.set(directory, { version, entries })
    return entries
  }
  const walkMissing = async (directory: string): Promise<void> => {
    const identity = await available(() => stat(directory, { bigint: true }))
    if (identity) {
      await directoryEntries(directory, identity)
      return
    }
    if (path.dirname(directory) !== directory) await walkMissing(path.dirname(directory))
  }
  return {
    roots,
    remember,
    track: (file: ProtectedFiles.ProtectedFile) => {
      // The app's own credential stores are never collected, however a path reaches them (SPEC5-04).
      if (!disposed && !reachesStore(file.path)) tracked.set(file.path, file)
    },
    /**
     * A path a command names that is a link registers the list file its literal target is (spec v6 BR-05). The walk is the
     * same hop-by-hop readlink, reading a hop only inside a source or at a list file, so other outside locations (the app's
     * own fenced credential stores) are never touched; a target that is no list file, or a broken or looping walk, is skipped.
     */
    trackLink: async (candidate: string) => {
      const sources = ProtectedFiles.sources(roots)
      const readable = (file: string) => !reachesStore(file) && (withinSources(sources, file) || ProtectedFiles.match({ path: file, roots }) !== undefined)
      if (disposed || !readable(candidate)) return
      // A word that cannot be read as a link (ENOTDIR, ENAMETOOLONG) names no link; the command itself must still run.
      const target = await literalTarget(candidate, readable).catch((cause) => {
        diagnose(secretMaskDiagnostic({ phase: "scan", outcome: "file-unavailable", cause, sourceKind: "unknown" }))
        return undefined
      })
      const file = target === undefined || target === candidate ? undefined : ProtectedFiles.match({ path: target, roots })
      if (file && !disposed) tracked.set(file.path, file)
    },
    values: () => snapshot,
    /** Whether the credential table collected last is still the engine's current one (a reused refresh must not be older). */
    current: () => {
      try {
        const table = codepuppyCredentialValues()
        // The published table is memoised per revision; with none published every read is a fresh empty list.
        return table === registered || (table.length === 0 && registered?.length === 0)
      } catch {
        return false
      }
    },
    refresh: async (): Promise<SecretRefreshReport> => {
      if (disposed) throw secretMaskFailure("LOCATION_RELEASED", "Secret files released")
      const generation = ++requested
      let report: SecretRefreshReport = { deferred: false }
      while (completed < generation) {
        if (!pending) {
          const capturing = requested
          pending = scan().then((result) => { completed = capturing; return result }).finally(() => { pending = undefined })
        }
        report = await pending
      }
      if (disposed) throw secretMaskFailure("LOCATION_RELEASED", "Secret files released")
      return report
    },
    dispose: () => {
      disposed = true
      directories.clear()
      plans.clear()
      files.clear()
      deferredReported.clear()
      uncoveredReported.clear()
      tracked.clear()
      retained.clear()
      for (const values of encrypted.values()) for (const value of values) value.fill(0)
      encrypted.clear()
      snapshot = []
    },
  }
}

/**
 * A link's target worked out literally, hop by hop with readlink: each hop reads only the link itself, never what it points
 * to. Undefined once a hop leaves every source, dangles or loops; otherwise the first path that is not a link.
 */
async function literalTarget(
  link: string,
  inside: (file: string) => boolean,
  onUnavailable?: (code: UnreadableCode) => void,
): Promise<string | undefined> {
  const seen = new Set<string>()
  let current = link
  while (!seen.has(current)) {
    seen.add(current)
    let next: string
    try {
      next = await readlink(current)
    } catch (cause) {
      if ((cause as NodeJS.ErrnoException | undefined)?.code === "EINVAL") return current
      // DESIGN-v033 §4.11.1: the same unreadable-by-all set as `available`.
      const code = unreadableCode(cause)
      if (!code) throw cause
      onUnavailable?.(code)
      return
    }
    current = path.resolve(path.dirname(current), next)
    if (!inside(current)) return
  }
}

function withinSources(sources: ReturnType<typeof ProtectedFiles.sources>, file: string) {
  return sources.some((source) => {
    const relative = path.relative(source.root, file)
    return relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative)
  })
}

/**
 * DESIGN-v033 §4.11.1: a path no process can read (ENOENT, ENOTDIR, EACCES, EPERM, ELOOP, EISDIR, ENAMETOOLONG) is
 * unavailable and has no value; any other failure — one this read could have overcome — propagates (BR-03, BR-07).
 */
async function available<T>(run: () => Promise<T>, onUnavailable?: (code: UnreadableCode) => void): Promise<T | undefined> {
  try {
    return await run()
  } catch (cause) {
    const code = unreadableCode(cause)
    if (!code) throw cause
    onUnavailable?.(code)
    return
  }
}

function canDescend(relative: string, pattern: string, platform: ProtectedFiles.PathPlatform) {
  const segments = (platform === "win32" ? relative.toLowerCase() : relative).split("/")
  const parts = (platform === "win32" ? pattern.toLowerCase() : pattern).split("/")
  const recursive = parts.indexOf("**")
  const prefix = recursive === -1 ? parts.slice(0, -1) : parts.slice(0, recursive)
  if (recursive === -1 && segments.length >= parts.length) return false
  return segments.every((segment, index) => index >= prefix.length || /[*?]/.test(prefix[index]) || segment === prefix[index])
}

async function sqliteValues(file: ProtectedFiles.ProtectedFile) {
  const selection = ProtectedFiles.CredentialFields[file.profile]
  if (!("sqlite" in selection)) throw new Error("Invalid credential database profile")
  const { DatabaseSync } = await import("node:sqlite")
  // DESIGN-v033 §4.11.1: wait out a writer's millisecond lock; a lock held longer defers the store (#1994 §4.4.2 point 3).
  const database = new DatabaseSync(file.path.replace(/-(?:wal|shm)$/, ""), { readOnly: true, allowExtension: false, timeout: 250 })
  try {
    const values: Uint8Array[] = []
    for (const table of selection.sqlite) {
      const exists = database.prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name=?").get(table.table)
      if (!exists) continue
      const columns = database
        .prepare(`SELECT name FROM pragma_table_info('${table.table}')`)
        .all()
        .map((row) => row.name)
      const selected = table.columns.filter((name) => columns.includes(name))
      if (!selected.length) continue
      for (const row of database
        .prepare(`SELECT ${selected.map((name) => `"${name}"`).join(",")} FROM "${table.table}"`)
        .iterate()) {
        for (const name of selected) {
          const value = row[name]
          if (value === null || value === "") continue
          if ("json" in table) {
            const text =
              value instanceof Uint8Array ? new TextDecoder("utf-8", { fatal: true }).decode(value) : String(value)
            values.push(...documentValues(file.profile, JSON.parse(text)))
            continue
          }
          values.push(...secretScalar(name, value))
        }
      }
    }
    return values
  } finally {
    database.close()
  }
}
