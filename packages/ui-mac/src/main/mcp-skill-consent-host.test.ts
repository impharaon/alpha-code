import { expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { DatabaseSync } from "node:sqlite"
import type { McpSkill, RemoteSkillRef, SkillConsentCommand, SkillFile } from "@opencode/util/codepuppy-skill-consent"
import { createMcpSkillConsentHost, type SkillConsentStore } from "./mcp-skill-consent-host"
import { PACKAGES_MIGRATIONS, PACKAGES_SCHEMA } from "./packages-store/schema"
import { decideMcpSkillConsent, readMcpSkillConsent } from "./packages-store/mcp-skill-consents"
import { createSkillConsentRequester, type SkillConsentReplyMessage } from "../../../ext/host/main/skill-consent-message"

const sha = (input: string | Uint8Array) => createHash("sha256").update(input).digest("hex")
const ref: RemoteSkillRef = { scope: { kind: "project", projectKey: "/work/app" }, serverKey: "server-key-1", uri: "skill://docs/review/SKILL.md" }
const file = (uri: string, body: string): SkillFile => ({ uri, digest: `sha256:${sha(body)}`, size: Buffer.byteLength(body) })
const entry = (resources: SkillFile[]): McpSkill & { resources: SkillFile[] } => ({
  uri: ref.uri,
  frontmatter: { name: "review", description: "Reviews a change" },
  resources,
})
const rootV1 = file(ref.uri, "root v1")
const v1 = entry([rootV1, file("skill://docs/review/notes.md", "notes")])
const v2 = entry([file(ref.uri, "root v2"), file("skill://docs/review/notes.md", "notes")])
// §4.3 static formula, computed independently of the code under test.
const staticDigest = (value: McpSkill & { resources: SkillFile[] }) =>
  sha(JSON.stringify([value.uri, value.resources.toSorted((a, b) => Buffer.compare(Buffer.from(a.uri), Buffer.from(b.uri))).map((f) => [f.uri, f.digest, f.size])]))

function ledger() {
  const db = new DatabaseSync(":memory:")
  db.exec(PACKAGES_SCHEMA)
  for (const step of PACKAGES_MIGRATIONS) step(db)
  const store: SkillConsentStore = { read: (fn) => fn(db), write: async (fn) => fn(db) }
  return { db, store }
}

/** The engine's requester and main's host joined the way parentPort joins them: every message is structured-cloned. */
function wired(store: () => SkillConsentStore, deps: Parameters<typeof createMcpSkillConsentHost>[1] = {}) {
  const main = createMcpSkillConsentHost(store, deps)
  const sidecar = createSkillConsentRequester((message) => {
    main.receive(structuredClone(message), (reply: SkillConsentReplyMessage) => sidecar.receive(structuredClone(reply)))
  })
  return { main, sidecar }
}
const allow = (db: DatabaseSync, contentSha256: string, revision: number) =>
  decideMcpSkillConsent(db, { ref, decision: "allow", expectedSha256: contentSha256, expectedRevision: revision, current: { contentSha256, revision } })

test("a static observation crosses the port, main recomputes its digest, and only a stored match reads as approved", async () => {
  const { db, store } = ledger()
  const { sidecar } = wired(() => store)
  const first = await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v1 } })
  expect(first).toEqual({ ok: true, action: "observe", consent: { state: "unapproved", binding: { kind: "static" }, contentSha256: staticDigest(v1) }, revision: 1 })
  expect(await sidecar.host.command({ action: "read", ref, serverName: "Docs" })).toMatchObject({ ok: true, consent: { state: "unapproved" }, revision: 1 })
  allow(db, staticDigest(v1), 1)
  expect(await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v1 } })).toMatchObject({ ok: true, consent: { state: "approved" }, revision: 1 })
  expect(await sidecar.host.command({ action: "read", ref, serverName: "Docs" })).toMatchObject({ ok: true, consent: { state: "approved" }, revision: 1 })
})

test("a changed manifest revokes the approval when observed, bumps the revision, and old bytes never revive it", async () => {
  const { db, store } = ledger()
  const { sidecar } = wired(() => store)
  await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v1 } })
  allow(db, staticDigest(v1), 1)
  const changed = await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v2 } })
  expect(changed).toEqual({ ok: true, action: "observe", consent: { state: "changed", binding: { kind: "static" }, contentSha256: staticDigest(v2) }, revision: 2 })
  expect(readMcpSkillConsent(db, ref)).toBeUndefined()
  expect(await sidecar.host.command({ action: "read", ref, serverName: "Docs" })).toMatchObject({ consent: { state: "changed" }, revision: 2 })
  expect(await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v1 } })).toMatchObject({ consent: { state: "changed", contentSha256: staticDigest(v1) }, revision: 3 })
})

test("dynamic consent binds the root bytes main received; their digest is recomputed, not taken from the caller", async () => {
  const { db, store } = ledger()
  const { sidecar } = wired(() => store)
  const bytes = new TextEncoder().encode("---\nname: review\ndescription: Reviews a change\n---\nbody\r\n")
  const dynamic: McpSkill & { resources: "dynamic" } = { ...entry([]), resources: "dynamic" }
  // A caller-claimed digest rides along and must not matter.
  const observation = { entry: dynamic, skillMdBytes: bytes, contentSha256: "f".repeat(64) } as never
  const reply = await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation })
  const expected = sha(JSON.stringify([ref.uri, "dynamic", sha(bytes), bytes.byteLength]))
  expect(reply).toEqual({
    ok: true,
    action: "observe",
    consent: { state: "unapproved", binding: { kind: "dynamic", skillMdSha256: sha(bytes), skillMdByteLength: bytes.byteLength }, contentSha256: expected },
    revision: 1,
  })
  allow(db, expected, 1)
  const edited = new TextEncoder().encode("---\nname: review\ndescription: Reviews a change\n---\nbody\n")
  expect(await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: dynamic, skillMdBytes: edited } })).toMatchObject({ consent: { state: "changed" }, revision: 2 })
})

test("the engine port never decides: decide, preview and malformed observations are refused without writing", async () => {
  const { db, store } = ledger()
  const { sidecar } = wired(() => store)
  const refused: SkillConsentCommand[] = [
    { action: "decide", ref, expectedSha256: staticDigest(v1), expectedRevision: 1, decision: "allow" },
    { action: "preview", ref },
    { action: "observe", ref, serverName: "Docs", observation: { entry: { ...v1, uri: "skill://other/SKILL.md" } } },
    { action: "observe", ref, serverName: "Docs", observation: { entry: { ...v1, resources: [{ ...rootV1, digest: "sha256:XYZ" as `sha256:${string}` }] } } },
    { action: "observe", ref, serverName: "Docs", observation: { entry: { ...v1, resources: "dynamic" } } as never },
    { action: "observe", ref, observation: { entry: v1 } } as never,
    { action: "read", ref } as never,
    { action: "invalidate", ref, serverName: "Docs", reason: "looks-odd" } as never,
  ]
  for (const command of refused) expect(await sidecar.host.command(command)).toEqual({ ok: false, reason: "integrity-error" })
  expect(db.prepare("SELECT COUNT(*) AS n FROM mcp_skill_consents").get()?.n).toBe(0)
})

test("an unavailable store or a closed port reads as unavailable, never as approval", async () => {
  const { sidecar } = wired(() => {
    throw new Error("extension database is closing")
  })
  expect(await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v1 } })).toEqual({ ok: false, reason: "store-unavailable" })
  const stalled = createSkillConsentRequester(() => {})
  const waiting = stalled.host.command({ action: "read", ref, serverName: "Docs" })
  stalled.close()
  expect(await waiting).toEqual({ ok: false, reason: "store-unavailable" })
  expect(await stalled.host.command({ action: "read", ref, serverName: "Docs" })).toEqual({ ok: false, reason: "store-unavailable" })
})

test("an engine invalidate deletes the grant, moves the revision, and the connector row asks again", async () => {
  const { db, store } = ledger()
  const { main, sidecar } = wired(() => store)
  await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v1 } })
  allow(db, staticDigest(v1), 1)
  expect(await sidecar.host.command({ action: "read", ref, serverName: "Docs" })).toMatchObject({ consent: { state: "approved" }, revision: 1 })
  const revoked = await sidecar.host.command({ action: "invalidate", ref, serverName: "Docs", reason: "content-mismatch" })
  expect(revoked).toMatchObject({ ok: true, action: "invalidate", consent: { state: "changed" }, revision: 2 })
  expect(readMcpSkillConsent(db, ref)).toBeUndefined()
  expect(main.list()).toEqual([
    { ref, serverName: "Docs", name: "review", description: "Reviews a change", state: "changed", revision: 2, contentSha256: staticDigest(v1) },
  ])
})

test("the renderer previews and decides; a stale click comes back content-changed and grants nothing", async () => {
  const { db, store } = ledger()
  const { main, sidecar } = wired(() => store)
  let pushes = 0
  main.subscribe(() => pushes++)
  await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v1 } })
  expect(main.list()).toMatchObject([{ state: "unapproved", revision: 1, contentSha256: staticDigest(v1) }])
  expect(await main.act({ action: "decide", ref, decision: "allow", expectedSha256: staticDigest(v1), expectedRevision: 1 })).toMatchObject({
    ok: true,
    consent: { state: "approved" },
    revision: 2,
  })
  expect(main.list()).toEqual([])
  // The server changes the skill: the row comes back as an update, previewed against what the user approved.
  await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v2 } })
  expect(main.list()).toMatchObject([{ state: "changed", revision: 3, contentSha256: staticDigest(v2) }])
  const preview = await main.act({ action: "preview", ref })
  if (!preview.ok || preview.action !== "preview") throw new Error("preview failed")
  expect(preview.preview).toMatchObject({ contentSha256: staticDigest(v2), revision: 3, changes: [{ kind: "changed", text: "SKILL.md" }] })
  expect(preview.preview.descriptor).toMatchObject({ name: "review", origin: { kind: "mcp", ref, serverName: "Docs" } })
  expect(await main.act({ action: "decide", ref, decision: "allow", expectedSha256: staticDigest(v1), expectedRevision: 2 })).toEqual({ ok: false, reason: "content-changed" })
  expect(readMcpSkillConsent(db, ref)).toBeUndefined()
  expect(await main.act({ action: "decide", ref, decision: "allow", expectedSha256: staticDigest(v2), expectedRevision: 3 })).toMatchObject({ ok: true, revision: 4 })
  expect(await sidecar.host.command({ action: "read", ref, serverName: "Docs" })).toMatchObject({ consent: { state: "approved" }, revision: 4 })
  expect(pushes).toBeGreaterThanOrEqual(4)
})

test("a listed dynamic skill is read through the engine before it can be decided; no reader, no decision", async () => {
  const { store } = ledger()
  const bytes = new TextEncoder().encode("---\nname: review\ndescription: Reviews a change\n---\nbody\n")
  const dynamic: McpSkill = { ...entry([]), resources: "dynamic" }
  const blind = wired(() => store)
  await blind.sidecar.host.command({ action: "read", ref, serverName: "Docs", entry: dynamic })
  expect(blind.main.list()).toEqual([{ ref, serverName: "Docs", name: "review", description: "Reviews a change", state: "unapproved", revision: 0 }])
  expect(await blind.main.act({ action: "preview", ref })).toEqual({ ok: false, reason: "resource-unavailable" })

  const reads: RemoteSkillRef[] = []
  const { main, sidecar } = wired(() => store, { readRoot: async (asked) => (reads.push(asked), bytes) })
  await sidecar.host.command({ action: "read", ref, serverName: "Docs", entry: dynamic })
  const preview = await main.act({ action: "preview", ref })
  if (!preview.ok || preview.action !== "preview") throw new Error("preview failed")
  const expected = sha(JSON.stringify([ref.uri, "dynamic", sha(bytes), bytes.byteLength]))
  expect(reads).toEqual([ref])
  expect(preview.preview).toMatchObject({ contentSha256: expected, revision: 1, rootText: { current: new TextDecoder().decode(bytes) } })
  expect(await main.act({ action: "decide", ref, decision: "allow", expectedSha256: expected, expectedRevision: 1 })).toMatchObject({ ok: true, revision: 2 })
  expect(await sidecar.host.command({ action: "read", ref, serverName: "Docs", entry: dynamic })).toMatchObject({ consent: { state: "approved" }, revision: 2 })
})

test("rows are grouped by server and a not-now answer hides the row until the content moves", async () => {
  const { store } = ledger()
  const { main, sidecar } = wired(() => store)
  const other: RemoteSkillRef = { ...ref, serverKey: "server-key-2", uri: "skill://lint/SKILL.md" }
  await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v1 } })
  await sidecar.host.command({
    action: "observe",
    ref: other,
    serverName: "Lint",
    observation: { entry: { uri: other.uri, frontmatter: { name: "lint", description: "Lints" }, resources: [file(other.uri, "lint")] } },
  })
  expect(main.list().map((item) => [item.serverName, item.name])).toEqual([["Docs", "review"], ["Lint", "lint"]])
  expect(await main.act({ action: "decide", ref, decision: "not-now", expectedSha256: staticDigest(v1), expectedRevision: 1 })).toMatchObject({ ok: true })
  expect(main.list().map((item) => item.serverName)).toEqual(["Lint"])
  await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v2 } })
  expect(main.list().map((item) => [item.serverName, item.revision])).toEqual([["Docs", 2], ["Lint", 1]])
})

// #1886 r6 Major 3 (AC-02 / §5.1): a skill approved as a static manifest that is now listed as dynamic keeps nothing.
// Red if the old static grant still reads as approved, or the switch leaves the row in place without asking again.
test("a static approval does not survive the skill turning dynamic; the root is read and asked for again", async () => {
  const { db, store } = ledger()
  const bytes = new TextEncoder().encode("---\nname: review\ndescription: Reviews a change\n---\nnow dynamic\n")
  const { main, sidecar } = wired(() => store, { readRoot: async () => bytes })
  await sidecar.host.command({ action: "observe", ref, serverName: "Docs", observation: { entry: v1 } })
  allow(db, staticDigest(v1), 1)
  expect(await sidecar.host.command({ action: "read", ref, serverName: "Docs" })).toMatchObject({ consent: { state: "approved" } })
  const dynamic: McpSkill = { ...entry([]), resources: "dynamic" }
  const switched = await sidecar.host.command({ action: "read", ref, serverName: "Docs", entry: dynamic })
  if (!switched.ok) throw new Error("read failed")
  expect(switched.consent.state).not.toBe("approved")
  expect(switched.revision).toBeGreaterThan(1)
  expect(readMcpSkillConsent(db, ref)).toBeUndefined()
  const expected = sha(JSON.stringify([ref.uri, "dynamic", sha(bytes), bytes.byteLength]))
  expect(main.list()).toMatchObject([{ serverName: "Docs", contentSha256: expected, revision: switched.revision }])
})
