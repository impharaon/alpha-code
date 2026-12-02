import { expect, test } from "bun:test"
import { DatabaseSync } from "node:sqlite"
import { PACKAGES_MIGRATIONS, PACKAGES_SCHEMA } from "./schema"
import { decideMcpSkillConsent, observeMcpSkillConsent, readMcpSkillConsent, type RemoteSkillRef } from "./mcp-skill-consents"

const A = "a".repeat(64)
const B = "b".repeat(64)
const ref: RemoteSkillRef = { scope: { kind: "global" }, serverKey: "server-1", uri: "skill://docs/SKILL.md" }

function ledger() {
  const db = new DatabaseSync(":memory:")
  db.exec(PACKAGES_SCHEMA)
  for (const step of PACKAGES_MIGRATIONS) db.exec(step)
  return db
}
function allow(db: DatabaseSync, sha: string, revision = 1, target = ref) {
  return decideMcpSkillConsent(db, { ref: target, decision: "allow", expectedSha256: sha, expectedRevision: revision, current: { contentSha256: sha, revision } })
}

test("allow stores one consent per ref without any packages row; a new digest replaces it in the same row", () => {
  const db = ledger()
  expect(readMcpSkillConsent(db, ref)).toBeUndefined()
  expect(allow(db, A)).toEqual({ ok: true, state: "approved" })
  expect(readMcpSkillConsent(db, ref)?.contentSha256).toBe(A)
  expect(allow(db, B, 2)).toEqual({ ok: true, state: "approved" })
  expect(db.prepare("SELECT content_sha256 FROM mcp_skill_consents").all().map(row => row.content_sha256)).toEqual([B])
  expect(db.prepare("SELECT COUNT(*) AS n FROM packages").get()?.n).toBe(0)
})

test("the primary key allows only one active consent per (scope, scope_key, server_key, skill_id)", () => {
  const db = ledger()
  allow(db, A)
  expect(() => db.prepare("INSERT INTO mcp_skill_consents VALUES ('global', '', 'server-1', 'skill://docs/SKILL.md', ?, 'now')").run(B)).toThrow()
})

test("consents do not spread across scopes, servers or skills", () => {
  const db = ledger()
  allow(db, A)
  const others: RemoteSkillRef[] = [
    { ...ref, scope: { kind: "project", projectKey: "p1" } },
    { ...ref, serverKey: "server-2" },
    { ...ref, uri: "skill://other/SKILL.md" },
  ]
  for (const other of others) expect(readMcpSkillConsent(db, other)).toBeUndefined()
  allow(db, B, 1, others[0])
  expect(readMcpSkillConsent(db, ref)?.contentSha256).toBe(A)
  expect(readMcpSkillConsent(db, others[0]!)?.contentSha256).toBe(B)
})

test("invalid digests and inconsistent scope keys are rejected by the table", () => {
  const db = ledger()
  for (const sha of ["sha256:" + A, A.toUpperCase(), A.slice(1), "g".repeat(64)]) expect(() => allow(db, sha)).toThrow()
  expect(() => db.prepare("INSERT INTO mcp_skill_consents VALUES ('project', '', 's', 'u', ?, 'now')").run(A)).toThrow()
  expect(() => db.prepare("INSERT INTO mcp_skill_consents VALUES ('global', 'p', 's', 'u', ?, 'now')").run(A)).toThrow()
  expect(db.prepare("SELECT COUNT(*) AS n FROM mcp_skill_consents").get()?.n).toBe(0)
})

test("allow is compare-and-set: a stale digest or revision returns content-changed and writes nothing", () => {
  const db = ledger()
  const current = { contentSha256: B, revision: 2 }
  expect(decideMcpSkillConsent(db, { ref, decision: "allow", expectedSha256: A, expectedRevision: 2, current })).toEqual({ ok: false, reason: "content-changed" })
  expect(decideMcpSkillConsent(db, { ref, decision: "allow", expectedSha256: B, expectedRevision: 1, current })).toEqual({ ok: false, reason: "content-changed" })
  expect(readMcpSkillConsent(db, ref)).toBeUndefined()
})

test("not-now writes no consent row", () => {
  const db = ledger()
  expect(decideMcpSkillConsent(db, { ref, decision: "not-now", expectedSha256: A, expectedRevision: 1, current: { contentSha256: A, revision: 1 } })).toEqual({ ok: true, state: "unapproved" })
  expect(db.prepare("SELECT COUNT(*) AS n FROM mcp_skill_consents").get()?.n).toBe(0)
})

test("observing a different digest revokes the consent at once, and returning to the old bytes does not revive it", () => {
  const db = ledger()
  expect(observeMcpSkillConsent(db, ref, A)).toBe("unapproved")
  allow(db, A)
  expect(observeMcpSkillConsent(db, ref, A)).toBe("approved")
  expect(observeMcpSkillConsent(db, ref, B)).toBe("changed")
  expect(readMcpSkillConsent(db, ref)).toBeUndefined()
  expect(observeMcpSkillConsent(db, ref, A)).toBe("unapproved")
})
