import { sha256Hex } from "@codepuppy/kernel"
import { EXTENSIONS_CONSENT_VERSION } from "../../../ext/host/main/codepuppy-ext-trust"
import { projectTrustIdentity, type ProjectTrustIdentity } from "../../../ext/host/main/project-trust-truth"
import { PackagesStoreError } from "./packages-store"
import { packagesStore } from "./packages-store/service"

/** The consent decision and its snapshot revision commit through the package queue. */
export async function recordProjectTrustDecision(identity: ProjectTrustIdentity, granted: boolean, iso: string, log: (line: string) => void): Promise<{ ok: true } | { ok: false; reason: string }> {
  try {
    return await packagesStore().mutate("save-config", async () => {}, db => {
      const current = projectTrustIdentity(identity.directory)
      if (!current || current.directory !== identity.directory || current.ino !== identity.ino) throw new PackagesStoreError("scope-moved", "Project directory identity changed while recording consent")
      db.prepare("INSERT INTO project_trust (scope_key,project_path,decision,decided_at,prompt_version) VALUES (?,?,?,?,?) ON CONFLICT(scope_key) DO UPDATE SET decision=excluded.decision,decided_at=excluded.decided_at,prompt_version=excluded.prompt_version").run(sha256Hex(new TextEncoder().encode(identity.directory)), identity.directory, granted ? "trusted" : "denied", iso, EXTENSIONS_CONSENT_VERSION)
      return { value: { ok: true }, afterCommit: [{ kind: "runtime-snapshot" }, { kind: "engine-reload", scope: { project: identity.directory } }] }
    })
  } catch (cause) {
    const reason = cause instanceof Error ? cause.message : String(cause)
    log(`Project consent could not be saved: ${reason}`)
    return { ok: false, reason }
  }
}
