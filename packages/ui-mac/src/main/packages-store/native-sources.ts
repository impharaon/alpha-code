import { nativeFileBlocked, nativeFileKey, type NativeFileRef, type NativeFileSource, type NativeFileState } from "@opencode/schema/codepuppy-project-config"
import { realpathSync } from "node:fs"
import { packagesStore } from "./service"
import type { Reader, Writer } from "./index"

export type NativeSourceSyncWrite = { ok: true; states: NativeFileState[] } | { ok: false; reason: string }

export function readNativeSources(scopeKey?: string) {
  return packagesStore().read(db => bindings(db, scopeKey))
}

export async function syncNativeSources(sources: readonly { scopeKey: string; source: NativeFileSource }[]): Promise<NativeSourceSyncWrite> {
  try {
    return await packagesStore().mutate("save-config", async () => {}, db => {
      const at = new Date().toISOString()
      for (const { scopeKey, source } of sources) db.prepare("INSERT INTO native_source_bindings (scope_key,file,kind,entry,target,desired_state,removed,updated_at) VALUES (?,?,?,?,?,?,0,?) ON CONFLICT DO NOTHING").run(scopeKey, source.file, source.kind, source.entry, source.target ?? "", source.kind !== "plugin" && source.active ? "enabled" : "disabled", at)
      const keys = new Set(sources.map(item => nativeFileKey(item.source)))
      const scopes = new Set(["", ...sources.map(item => item.scopeKey)])
      return { value: { ok: true as const, states: [...scopes].flatMap(scope => bindings(db, scope)).filter(item => keys.has(nativeFileKey(item)) || nativeFileBlocked(item)) }, afterCommit: [] }
    })
  } catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : String(cause) } }
}

export async function setNativeSourceState(scopeKey: string, ref: NativeFileRef, action: "enable" | "disable" | "remove" | "rejoin"): Promise<NativeSourceSyncWrite> {
  try {
    return await packagesStore().mutate("set-state", async () => {}, db => {
      const current = bindings(db, scopeKey).find(item => nativeFileKey(item) === nativeFileKey(ref))
      if (!current) throw Error("no native source binding for this entry")
      if (ref.kind === "plugin" && (action === "enable" || action === "rejoin")) {
        if (!ref.target || !ref.target.startsWith("/")) throw Error("managed-install-required")
        const source = realpathSync(ref.target)
        const row = db.prepare("SELECT p.pkg, c.tripped_at, g.pkg AS granted FROM packages p JOIN components c ON c.pkg = p.pkg LEFT JOIN grants g ON g.pkg = p.pkg AND g.capability = 'host-code' AND g.source_key = p.source_key AND g.manifest_digest = p.manifest_digest WHERE p.source_key = ? AND p.scope_key = ? AND c.kind = 'opencode-plugin'").get(source, scopeKey)
        if (!row?.granted) throw Error("consent-required")
        if (row.tripped_at) throw Error("quarantined")
      }
      if (ref.kind === "plugin" && ref.target) {
        const source = (() => { try { return realpathSync(ref.target!) } catch { return ref.target } })()
        const enabled = Number(action === "enable" || action === "rejoin")
        db.prepare("UPDATE components SET enabled = ? WHERE kind = 'opencode-plugin' AND pkg IN (SELECT pkg FROM packages WHERE scope_key = ? AND source_key = ?)").run(enabled, scopeKey, source!)
        db.prepare("UPDATE packages SET desired_state = ?, updated_at = ? WHERE scope_key = ? AND source_key = ? AND materialization = 'link'").run(enabled ? "enabled" : "disabled", new Date().toISOString(), scopeKey, source!)
      }
      const state = { ...current, desiredState: action === "enable" || action === "rejoin" ? "enabled" as const : action === "disable" ? "disabled" as const : current.desiredState, removed: action === "remove" || action !== "rejoin" && current.removed }
      db.prepare("UPDATE native_source_bindings SET desired_state=?, removed=?, updated_at=? WHERE scope_key=? AND file=? AND kind=? AND entry=? AND target=?").run(state.desiredState, Number(state.removed), new Date().toISOString(), scopeKey, ref.file, ref.kind, ref.entry, ref.target ?? "")
      return { value: { ok: true as const, states: [state] }, afterCommit: ref.kind === "plugin" ? [{ kind: "runtime-snapshot" }] : [] }
    })
  } catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : String(cause) } }
}

function bindings(db: Reader | Writer, scopeKey?: string): NativeFileState[] {
  const rows = scopeKey === undefined ? db.prepare("SELECT * FROM native_source_bindings ORDER BY rowid").all() : db.prepare("SELECT * FROM native_source_bindings WHERE scope_key = ? ORDER BY rowid").all(scopeKey)
  return rows.map(row => ({ file: String(row.file), kind: row.kind as NativeFileState["kind"], entry: String(row.entry), ...(row.target ? { target: String(row.target) } : {}), desiredState: row.desired_state === "enabled" ? "enabled" : "disabled", removed: row.removed === 1 }))
}


/** A linked plugin has one desired state in both the package and its native discovery binding. */
export function setNativePluginPackageState(db: Writer, scopeKey: string, sourceKey: string, state: "enabled" | "disabled" | "removed") {
  for (const row of db.prepare("SELECT target FROM native_source_bindings WHERE kind='plugin' AND scope_key=?").all(scopeKey)) {
    const target = String(row.target)
    const canonical = (() => { try { return realpathSync(target) } catch { return target } })()
    if (canonical !== sourceKey) continue
    db.prepare("UPDATE native_source_bindings SET desired_state=?, removed=CASE WHEN ?='disabled' THEN removed ELSE ? END, updated_at=? WHERE kind='plugin' AND scope_key=? AND target=?").run(state === "enabled" ? "enabled" : "disabled", state, Number(state === "removed"), new Date().toISOString(), scopeKey, target)
  }
}
