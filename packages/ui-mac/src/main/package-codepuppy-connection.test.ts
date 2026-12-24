import { packagesStore } from "./packages-store/service"
import { configureUserDataPath } from "../../../ext/host/main/user-data-path"

import { createHash } from "node:crypto"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test"
import { CODEPUPPY_CONNECTION_RECORD_SCHEMA_V1, PACKAGE_CONNECTION_REASON_CODES_V1, PACKAGE_CONNECTION_RETRYABLE_REASONS_V1, decodeCodePuppyConnectionResultV1, type CodePuppyConnectionHandlerTableV1, type CodePuppyConnectionHandlerV1, type CodePuppyConnectionStatusV1, type ConnectionRecordV1 } from "../shared/package-codepuppy-connection"
import { CODEPUPPY_CONNECTION_HANDLERS_V1, codepuppyConnectionHandlerIdsV1, lookupCodePuppyConnectionHandlerV1 } from "./codepuppy-connection-handlers"
import { bindCodePuppyConnectionPackageV1, readCodePuppyConnectionRecordsV1, releaseCodePuppyConnectionBindingsV1, upsertCodePuppyConnectionRecordV1, type CodePuppyConnectionStoreScope } from "./codepuppy-connection-store"
import { packageStoreFixture, seedInstalledPackage } from "../../test-component/package-store-fixture"


const snapshotDigest = "7".repeat(64)
const HANDLER_ID = "example-connector"
const COMPONENT_ID = "mcp:connected-remote"
const CATALOG_ID = "package:connected-remote-mcp"
const PREREQUISITE_ID = `${COMPONENT_ID}#account-link`
const TOKEN_CANARY = "REQ128_CONNECTION_TOKEN_4f1c9a"

let tmp = ""
let root = ""
let userData = ""
let scope: CodePuppyConnectionStoreScope
let ledger: ReturnType<typeof packageStoreFixture>
const mutationSpies: Array<{ mockRestore(): void }> = []
const previousRoot = process.env.CODEPUPPY_GLOBAL_DIR

beforeEach(() => {
  tmp = mkdtempSync(join(tmpdir(), "package-codepuppy-connection-"))
  ledger = packageStoreFixture(join(tmp, "user-data"))
  root = ledger.paths.engine
  userData = join(tmp, "user-data")
  mkdirSync(root, { recursive: true })
  scope = { userDataPath: userData, extensionRoot: root }
  process.env.CODEPUPPY_GLOBAL_DIR = root
  configureUserDataPath(userData)

})

afterEach(async () => {
  mutationSpies.splice(0).forEach(spy => spy.mockRestore())
  await ledger.close()
  if (previousRoot === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
  else process.env.CODEPUPPY_GLOBAL_DIR = previousRoot
  rmSync(tmp, { recursive: true, force: true })
})

type HandlerCalls = { begin: number; status: number; disconnect: string[] }

function fakeHandler(
  calls: HandlerCalls,
  script: { statuses?: CodePuppyConnectionStatusV1[]; browserUrl?: string; beginFails?: boolean } = {},
): { table: CodePuppyConnectionHandlerTableV1; handler: CodePuppyConnectionHandlerV1 } {
  const statuses = [...(script.statuses ?? [])]
  const handler: CodePuppyConnectionHandlerV1 = {
    handlerId: HANDLER_ID,
    displayName: "Example connector",
    begin: async () => {
      calls.begin++
      if (script.beginFails) return { ok: false, reasonCode: "connection-handler-error" }
      return { ok: true, state: "pending", ...(script.browserUrl ? { browserUrl: script.browserUrl } : {}) }
    },
    status: async () => {
      calls.status++
      return statuses.shift() ?? { ok: true, state: "pending" }
    },
    disconnect: async (connectionId) => {
      calls.disconnect.push(connectionId)
      return { ok: true }
    },
  }
  return { table: Object.freeze({ [HANDLER_ID]: handler }), handler }
}

function readyResult(reuseKey = "acct-primary") {
  return { serviceIdentity: { serviceId: "example", accountLabel: "user@example.com" }, reuseKey }
}

async function seedConnection(overrides: Partial<ConnectionRecordV1> = {}): Promise<ConnectionRecordV1> {
  const record: ConnectionRecordV1 = {
    schema: CODEPUPPY_CONNECTION_RECORD_SCHEMA_V1,
    connectionId: `c-${"a".repeat(32)}`,
    handlerId: HANDLER_ID,
    serviceId: "example",
    accountLabel: "user@example.com",
    reuseKey: "acct-primary",
    state: "ready",
    packageBindings: [],
    createdAt: "2026-07-31T00:00:00.000Z",
    updatedAt: "2026-07-31T00:00:00.000Z",
    ...overrides,
  }
  const written = await upsertCodePuppyConnectionRecordV1(scope, record)
  if (!written.ok) throw new Error(written.reason)
  return record
}

describe("alpha connection allowlist", () => {
  /**
   * The shipped table. Pinned as an exact set rather than "is small" or "does not contain X": a
   * handler is App code that speaks to a third party on the user's behalf, so one appearing here
   * has to be a reviewed decision, not a diff nobody read.
   */
  test("the production handler table is empty in this build and every id is unknown", () => {
    expect(codepuppyConnectionHandlerIdsV1()).toEqual([])
    for (const id of [HANDLER_ID, "codepuppy-example", "github", "", "example-connector "])
      expect(lookupCodePuppyConnectionHandlerV1(id)).toEqual({ ok: false, reasonCode: "connection-handler-unknown" })
  })

  /**
   * Main looks the id up; it never reads meaning out of it. These ids all *look* like they belong
   * to a family the table serves, and none of them may borrow its authority.
   */
  test.each([
    ["a prefix sibling", "example-connector-staging"],
    ["a namespace parent", "example"],
    ["a segment suffix", "connector"],
    ["a prototype key", "constructor"],
    ["another prototype key", "__proto__"],
    ["an inherited method name", "toString"],
  ])("lookup refuses %s even though a real handler is registered", (_name, id) => {
    const { table } = fakeHandler({ begin: 0, status: 0, disconnect: [] })
    expect(lookupCodePuppyConnectionHandlerV1(id, table).ok).toBe(false)
    expect(lookupCodePuppyConnectionHandlerV1(HANDLER_ID, table).ok).toBe(true)
  })

  /** A table entry whose own id disagrees with its key is a mis-registration, not a handler. */
  test("lookup refuses a handler filed under the wrong key", () => {
    const { handler } = fakeHandler({ begin: 0, status: 0, disconnect: [] })
    const table: CodePuppyConnectionHandlerTableV1 = Object.freeze({ "other-connector": handler })
    expect(lookupCodePuppyConnectionHandlerV1("other-connector", table)).toEqual({
      ok: false,
      reasonCode: "connection-handler-unknown",
    })
  })

  test("the production table is frozen and prototype-free", () => {
    expect(Object.isFrozen(CODEPUPPY_CONNECTION_HANDLERS_V1)).toBe(true)
    expect(Object.getPrototypeOf(CODEPUPPY_CONNECTION_HANDLERS_V1)).toBe(null)
  })

  test("every non-ready reason code is retryable and every code is named", () => {
    const retryable = new Set<string>(PACKAGE_CONNECTION_RETRYABLE_REASONS_V1)
    const terminalOnly = PACKAGE_CONNECTION_REASON_CODES_V1.filter(
      (code) => !retryable.has(code) && code !== "connection-ready",
    )
    // `connection-handler-unknown` and `connection-profile-invalid` are the two that a retry cannot
    // fix — the first needs a new App build, the second a new package. Everything else must be
    // retryable, or "fail closed" turns into "stuck forever".
    expect(terminalOnly).toEqual(["connection-handler-unknown", "connection-profile-invalid"])
    expect(new Set(PACKAGE_CONNECTION_REASON_CODES_V1).size).toBe(PACKAGE_CONNECTION_REASON_CODES_V1.length)
  })
})

describe("handler results are untrusted input", () => {
  test("a clean bounded result decodes", () => {
    expect(decodeCodePuppyConnectionResultV1(readyResult())).toEqual({
      ok: true,
      result: { serviceIdentity: { serviceId: "example", accountLabel: "user@example.com" }, reuseKey: "acct-primary" },
    })
  })

  /**
   * The negative fixtures are *plausible* handler outputs, not degenerate ones: every one of them
   * is a shape a real connector author would write by accident, which is the only kind of negative
   * that proves the allowlist is doing work.
   */
  test.each([
    ["a top-level access token", { ...readyResult(), accessToken: TOKEN_CANARY }],
    ["a refresh token", { ...readyResult(), refreshToken: TOKEN_CANARY }],
    ["a token digest", { ...readyResult(), tokenSha256: createHash("sha256").update(TOKEN_CANARY).digest("hex") }],
    [
      "a credential smuggled into the identity",
      { ...readyResult(), serviceIdentity: { serviceId: "example", accountLabel: "u@e.com", apiKey: TOKEN_CANARY } },
    ],
    ["a missing reuse key", { serviceIdentity: { serviceId: "example", accountLabel: "u@e.com" } }],
    ["an uppercase service id", { ...readyResult(), serviceIdentity: { serviceId: "Example", accountLabel: "u" } }],
    ["a control character in the label", { ...readyResult(), serviceIdentity: { serviceId: "example", accountLabel: "u\u0000e" } }],
    ["a reuse key with a path separator", { ...readyResult("../../escape") }],
    ["a non-ISO expiry", { ...readyResult(), expiresAt: "tomorrow" }],
  ])("%s is refused", (_name, value) => {
    const decoded = decodeCodePuppyConnectionResultV1(value)
    expect(decoded.ok).toBe(false)
    expect(JSON.stringify(decoded)).not.toContain(TOKEN_CANARY)
  })

})
describe("a connection outlives the packages bound to it", () => {
  test("connection records use the current channel database and reject a different userData root", async () => {
    const record = await seedConnection()
    expect(packagesStore().read(db => JSON.parse(String(db.prepare("SELECT record_json FROM connections WHERE connection_id = ?").get(record.connectionId)?.record_json)))).toEqual(record)
    expect(existsSync(join(userData, "codepuppy-connections", "records.json"))).toBe(false)
    expect(readCodePuppyConnectionRecordsV1({ ...scope, userDataPath: join(root, "other") }).ok).toBe(false)
  })

  /**
   * The shared boundary. Two packages hold the same connection; one is uninstalled. Releasing the
   * binding is all that may happen — the record stays `ready`, the other binding survives, and the
   * handler's `disconnect` is never reached. Turning "no bindings left" into a delete makes the
   * second half of this red.
   */
  test("releasing one package's binding leaves the connection ready for the other", async () => {
    const record = await seedConnection()
    const calls: HandlerCalls = { begin: 0, status: 0, disconnect: [] }
    fakeHandler(calls)
    expect((await bindCodePuppyConnectionPackageV1(scope, record.connectionId, COMPONENT_ID, "2026-07-31T01:00:00.000Z")).ok).toBe(true)
    expect((await bindCodePuppyConnectionPackageV1(scope, record.connectionId, "mcp:other-remote", "2026-07-31T01:00:00.000Z")).ok).toBe(true)

    expect(await releaseCodePuppyConnectionBindingsV1(scope, COMPONENT_ID, "2026-07-31T02:00:00.000Z")).toEqual({ ok: true })
    const afterOne = readCodePuppyConnectionRecordsV1(scope)
    expect(afterOne.ok && afterOne.records).toHaveLength(1)
    expect(afterOne.ok && afterOne.records[0]).toMatchObject({
      connectionId: record.connectionId,
      state: "ready",
      packageBindings: ["mcp:other-remote"],
    })

    expect(await releaseCodePuppyConnectionBindingsV1(scope, "mcp:other-remote", "2026-07-31T03:00:00.000Z")).toEqual({ ok: true })
    const afterAll = readCodePuppyConnectionRecordsV1(scope)
    expect(afterAll.ok && afterAll.records).toHaveLength(1)
    expect(afterAll.ok && afterAll.records[0]).toMatchObject({ state: "ready", packageBindings: [] })
    expect(calls.disconnect).toEqual([])
  })

  test("an unrelated component id releases nothing", async () => {
    const record = await seedConnection()
    await bindCodePuppyConnectionPackageV1(scope, record.connectionId, COMPONENT_ID, "2026-07-31T01:00:00.000Z")
    expect(await releaseCodePuppyConnectionBindingsV1(scope, "mcp:not-installed", "2026-07-31T02:00:00.000Z")).toEqual({ ok: true })
    const stored = readCodePuppyConnectionRecordsV1(scope)
    expect(stored.ok && stored.records[0]?.packageBindings).toEqual([COMPONENT_ID])
  })

  test("a corrupt store is an error, never an empty connection list", async () => {
    await seedConnection()
    await packagesStore().mutate("save-config", async () => {}, db => {
      const row = db.prepare("SELECT connection_id,record_json FROM connections").get()!
      db.prepare("UPDATE connections SET record_json = ? WHERE connection_id = ?").run(JSON.stringify({ ...JSON.parse(String(row.record_json)), accessToken: TOKEN_CANARY }), row.connection_id!)
      return { value: undefined, afterCommit: [] }
    })
    const read = readCodePuppyConnectionRecordsV1(scope)
    expect(read.ok).toBe(false)
    expect(read.ok === false && read.reason).toContain("unknown key")
  })
})
