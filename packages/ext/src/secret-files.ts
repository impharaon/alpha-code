import { readExecutionFile } from "./execution"
import { readdir, readlink, realpath, stat } from "node:fs/promises"
import type { BigIntStats, Dirent } from "node:fs"
import path from "node:path"
import { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"
import { codepuppyCredentialValues } from "../../util/src/codepuppy-credentials"
import { credentialValues, documentValues, registeredCredentialUnits, secretScalar } from "./secret-values"
import {
  reportSecretMaskDiagnostic,
  secretMaskDiagnostic,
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
  /** A store, a path inside a directory store, or a directory holding one: walking or resolving it would touch the store. */
  const reachesStore = (file: string) => {
    const target = fold(file)
    return stores.some((store) => under(target, store.path) || (store.kind === "dir" && under(store.path, target)))
  }
  const directories = new Map<string, { version: string; entries: Dirent[] }>()
  // Per source and directory version, whose entry names and kinds are then fixed: what each entry was found to be.
  const plans = new Map<string, { version: string; entries: EntryPlan[] }>()
  const files = new Map<string, string>()
  const retained = new Map<string, Uint8Array>()
  const encrypted = new Map<string, Uint8Array[]>()
  const tracked = new Map<string, ProtectedFiles.ProtectedFile>()
  let snapshot: readonly Uint8Array[] = []
  const publishValues = () => { snapshot = [...retained.values(), ...[...encrypted.values()].flat()] }
  let pending: Promise<void> | undefined
  let requested = 0
  let completed = 0
  let disposed = false
  const remember = (values: readonly Uint8Array[]) => {
    if (disposed) return
    const previous = retained.size
    for (const value of values) if (value.length) retained.set(Buffer.from(value).toString("base64"), value)
    if (retained.size !== previous) publishValues()
  }
  const capture = async (file: ProtectedFiles.ProtectedFile, identity: BigIntStats) => {
    const versions =
      file.format === "sqlite"
        ? await Promise.all(
            ["", "-wal", "-shm"].map(async (suffix) => {
              const info = await available(() =>
                stat(file.path.replace(/-(?:wal|shm)$/, "") + suffix, { bigint: true }),
              )
              return info ? sourceVersion(info) : "missing"
            }),
          )
        : [sourceVersion(identity)]
    const key = `${identity.dev}:${identity.ino}:${file.profile}:${file.format}`
    const version = versions.join("|")
    if (files.get(key) === version) return
    const values =
      file.format === "sqlite" ? await sqliteValues(file) : credentialValues(file, await readExecutionFile(file.path))
    if (file.profile === "encrypted-store") {
      for (const value of encrypted.get(file.path) ?? []) value.fill(0)
      encrypted.set(file.path, values)
      publishValues()
    } else remember(values)
    files.set(key, version)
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
  // Missing or unreadable sources are retried; other failures propagate, named for this file's classification, to the
  // call's hidden result.
  const collect = async (file: ProtectedFiles.ProtectedFile, info: BigIntStats) => {
    try {
      await capture(file, info)
      readable(file, "refresh")
    } catch (cause) {
      const code = unreadableCode(cause)
      if (!code) throw tagSecretFailure(cause, undefined, file.profile)
      unreadable(file, "refresh")(code)
    }
  }
  let registered: readonly string[] | undefined
  const scan = async () => {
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
    refresh: async () => {
      if (disposed) throw secretMaskFailure("LOCATION_RELEASED", "Secret files released")
      const generation = ++requested
      while (completed < generation) {
        if (!pending) {
          const capturing = requested
          pending = scan().then(() => { completed = capturing }).finally(() => { pending = undefined })
        }
        await pending
      }
      if (disposed) throw secretMaskFailure("LOCATION_RELEASED", "Secret files released")
    },
    dispose: () => {
      disposed = true
      directories.clear()
      plans.clear()
      files.clear()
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
  // DESIGN-v033 §4.11.1: wait out a writer's millisecond lock; a lock held longer still fails this refresh (BR-07).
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
