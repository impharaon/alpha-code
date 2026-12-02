import type { Reader, Writer } from "./index"

import type { RemoteSkillRef } from "@opencode/util/codepuppy-skill-consent"

// MCP 2026 design §4.3/§4.8/§5.1. Main owns these rows; the observation revision lives with the caller.
export type { McpSkillScope, RemoteSkillRef } from "@opencode/util/codepuppy-skill-consent"
export type McpSkillConsent = { contentSha256: string; grantedAt: string }
/** What main currently observes for a ref: the digest it computed and the revision it published. */
export type McpSkillObservation = { contentSha256: string; revision: number }
export type McpSkillConsentDecision =
  | { ok: true; state: "approved" | "unapproved" }
  | { ok: false; reason: "content-changed" }

function key(ref: RemoteSkillRef) {
  return [ref.scope.kind, ref.scope.kind === "project" ? ref.scope.projectKey : "", ref.serverKey, ref.uri] as const
}

const WHERE = "scope = ? AND scope_key = ? AND server_key = ? AND skill_id = ?"

export function readMcpSkillConsent(db: Reader, ref: RemoteSkillRef): McpSkillConsent | undefined {
  const row = db.prepare(`SELECT content_sha256, granted_at FROM mcp_skill_consents WHERE ${WHERE}`).get(...key(ref))
  return row ? { contentSha256: String(row.content_sha256), grantedAt: String(row.granted_at) } : undefined
}

/**
 * Compares the stored consent with a freshly observed digest. A different digest deletes the only row
 * for that ref at once (OR-C3), so returning to old bytes later never revives the old approval.
 */
export function observeMcpSkillConsent(db: Writer, ref: RemoteSkillRef, contentSha256: string): "approved" | "changed" | "unapproved" {
  const stored = readMcpSkillConsent(db, ref)
  if (!stored) return "unapproved"
  if (stored.contentSha256 === contentSha256) return "approved"
  db.prepare(`DELETE FROM mcp_skill_consents WHERE ${WHERE}`).run(...key(ref))
  return "changed"
}

/** Bytes or frontmatter contradicted the approved manifest: the only grant for that ref is deleted. */
export function invalidateMcpSkillConsent(db: Writer, ref: RemoteSkillRef): boolean {
  return Number(db.prepare(`DELETE FROM mcp_skill_consents WHERE ${WHERE}`).run(...key(ref)).changes) > 0
}

/**
 * allow is compare-and-set against what the user saw (expected) and what main observes now (current);
 * a stale click returns content-changed and writes nothing. not-now writes nothing and is not a refusal.
 */
export function decideMcpSkillConsent(db: Writer, input: {
  ref: RemoteSkillRef
  decision: "allow" | "not-now"
  expectedSha256: string
  expectedRevision: number
  current: McpSkillObservation
}): McpSkillConsentDecision {
  if (input.expectedSha256 !== input.current.contentSha256 || input.expectedRevision !== input.current.revision) return { ok: false, reason: "content-changed" }
  if (input.decision === "not-now") return { ok: true, state: readMcpSkillConsent(db, input.ref)?.contentSha256 === input.expectedSha256 ? "approved" : "unapproved" }
  db.prepare(`INSERT INTO mcp_skill_consents (scope, scope_key, server_key, skill_id, content_sha256, granted_at) VALUES (?, ?, ?, ?, ?, ?)
    ON CONFLICT (scope, scope_key, server_key, skill_id) DO UPDATE SET content_sha256 = excluded.content_sha256, granted_at = excluded.granted_at`)
    .run(...key(input.ref), input.expectedSha256, new Date().toISOString())
  return { ok: true, state: "approved" }
}
