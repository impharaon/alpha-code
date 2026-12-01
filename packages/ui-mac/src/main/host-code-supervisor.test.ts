import { afterEach, expect, test } from "bun:test"
import { chmodSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { createHostCodeFixture } from "../../test-component/host-code-fixture"

const cleanup: Array<() => Promise<void>> = []
afterEach(async () => {
  for (const close of cleanup.splice(0).reverse()) await close()
})
// Integration: real captured package, prepared files and SQLite; clock/OS kill are controlled.
async function fixture() {
  const value = await createHostCodeFixture()
  cleanup.push(value.close)
  return value
}

test("begin persists importing only after current grant and runtime tree verification", async () => {
  const f = await fixture()
  expect(await f.supervisor.begin("interactive", 1, await f.add("without-consent", false))).toEqual({
    ok: false,
    code: "consent-required",
  })
  const request = await f.add()
  await f.begin(request)
  expect(f.phases().map((row) => row.phase)).toEqual(["importing"])
  if (request.digest.kind !== "pinned") throw Error("pinned expected")
  const digest = request.digest.runtimeDigest
  const runtime = f.store.read((db) =>
    String(
      db.prepare("SELECT path FROM package_files WHERE content_digest=? AND kind='file' LIMIT 1").get(digest)!.path,
    ),
  )
  const file = join(f.root, "state/runtime", digest.slice(7), runtime)
  chmodSync(file, 0o644)
  writeFileSync(file, Buffer.concat([readFileSync(file), Buffer.from("\nchanged")]))
  expect(await f.supervisor.begin("interactive", 1, request)).toEqual({ ok: false, code: "integrity-mismatch" })
  expect(f.phases()).toHaveLength(1)
})

test("exact failure quarantines its package and retry permits one new attempt with no expiry", async () => {
  const f = await fixture()
  const first = await f.begin(await f.add())
  await f.begin(await f.add("second"))
  await f.supervisor.settle("interactive", 1, {
    type: "host-code.settle",
    requestId: "failed",
    attemptId: first,
    phase: "load-failed",
    reason: "reserved-id",
  })
  expect(f.rows().map((row) => row.trip_reason)).toEqual(["reserved-id", null])
  expect(f.decisions).toEqual(["clean-restart"])
  await f.settle(first)
  expect(f.rows()[0]!.trip_reason).toBe("reserved-id")
  f.clock.value += 86400_000
  expect(f.rows()[0]!.tripped_at).not.toBeNull()
  expect(await f.supervisor.recover({ packageId: "opencode:first", scopeKey: "", action: "retry" })).toEqual({
    ok: true,
    value: { packageId: "opencode:first" },
  })
  f.supervisor.start("interactive", 2, () => {})
  const again = await f.supervisor.begin("interactive", 2, await f.add())
  if (!again.ok) throw Error("retry refused")
  await f.supervisor.settle("interactive", 2, {
    type: "host-code.settle",
    requestId: "failed-again",
    attemptId: again.attemptId,
    phase: "load-failed",
    reason: "load-failed",
  })
  expect(f.rows()[0]!.crash_count).toBe(2)
  expect(f.rows()[0]!.trip_reason).toBe("load-failed")
  expect(await f.supervisor.recover({ packageId: "opencode:first", scopeKey: "", action: "disable" })).toEqual({
    ok: true,
    value: { packageId: "opencode:first" },
  })
  expect(
    f.store.read(
      (db) => db.prepare("SELECT desired_state FROM packages WHERE package_id='opencode:first'").get()!.desired_state,
    ),
  ).toBe("disabled")
  expect(await f.supervisor.recover({ packageId: "opencode:first", scopeKey: "", action: "uninstall" })).toEqual({
    ok: true,
    value: { packageId: "opencode:first" },
  })
  expect(f.rows()).toHaveLength(1)
})

test("live failure after healthy promotion quarantines all live packages once", async () => {
  const f = await fixture()
  f.supervisor.ready("interactive", 1)
  for (const name of ["first", "second"]) await f.settle(await f.begin(await f.add(name)))
  for (let beat = 0; beat < 12; beat++) {
    f.clock.value += 5_000
    f.supervisor.heartbeat("interactive", 1)
    await f.supervisor.tick()
  }
  expect(f.phases().map((row) => row.phase)).toEqual(["healthy", "healthy"])
  const failure = {
    purpose: "interactive" as const,
    generation: 1,
    stage: "post-ready" as const,
    cause: "engine-exit" as const,
  }
  expect(await f.supervisor.onEngineFailed(failure)).toBe("clean-restart")
  expect(await f.supervisor.onEngineFailed(failure)).toBe("clean-restart")
  expect(f.rows().map((row) => [row.trip_reason, row.crash_count])).toEqual([
    ["engine-exit", 1],
    ["engine-exit", 1],
  ])
  expect(f.decisions).toEqual(["clean-restart"])
})

test("relaunch quarantines importing and active but excludes healthy and avoids generation reuse", async () => {
  const f = await fixture()
  for (const name of ["importing", "active", "healthy"]) await f.phase(await f.begin(await f.add(name)), name)
  const relaunched = f.create()
  await relaunched.incompleteStart()
  expect(f.rows().map((row) => row.trip_reason)).toEqual(["incomplete-start", "incomplete-start", null])
  expect(f.phases().map((row) => row.phase)).toEqual(["failed", "failed", "healthy"])
  expect(relaunched.generation()).toBe(1)
})

test("planned stop closes all three live phases before exit without quarantine", async () => {
  const f = await fixture()
  for (const phase of ["importing", "active", "healthy"]) await f.phase(await f.begin(await f.add(phase)), phase)
  await f.supervisor.plannedStop("interactive", 1)
  expect(f.phases().map((row) => row.phase)).toEqual(["planned-stop", "planned-stop", "planned-stop"])
  expect(
    await f.supervisor.onEngineFailed({
      purpose: "interactive",
      generation: 1,
      stage: "post-ready",
      cause: "engine-exit",
    }),
  ).toBe("existing")
  expect(f.rows().every((row) => row.tripped_at === null)).toBe(true)
})

test("suspend pauses watchdogs and resume gives grace before actual heartbeat loss", async () => {
  const f = await fixture()
  await f.begin(await f.add())
  f.supervisor.ready("interactive", 1)
  f.supervisor.suspend()
  f.clock.value += 600_000
  await f.supervisor.tick()
  expect(f.killed).toEqual([])
  f.supervisor.resume()
  f.clock.value += 29_000
  await f.supervisor.tick()
  expect(f.killed).toEqual([])
  f.clock.value += 30_000
  await f.supervisor.tick()
  expect(f.killed).toEqual([])
  f.clock.value += 1_000
  await f.supervisor.tick()
  expect(f.killed).toEqual([1])
  expect(f.rows()[0]!.trip_reason).toBe("heartbeat-lost")
})

test("startup stall commits before one clean generation and a failed clean generation requires recovery", async () => {
  const f = await fixture()
  await f.begin(await f.add())
  f.clock.value += 60_000
  await f.supervisor.tick()
  expect(f.rows()[0]!.trip_reason).toBe("startup-stall")
  expect(f.killed).toEqual([1])
  f.supervisor.start("interactive", 2, () => {
    f.killed.push(2)
  })
  const next = await f.supervisor.begin("interactive", 2, await f.add("next"))
  expect(next.ok).toBe(true)
  f.clock.value += 60_000
  await f.supervisor.tick()
  await f.supervisor.tick()
  expect(f.killed).toEqual([1, 2])
  expect(f.decisions).toEqual(["clean-restart", "recovery"])
  expect(f.supervisor.requiresRecovery()).toBe(true)
})

test("runtime view reports current checkpoints and policy refusal rather than desired enablement", async () => {
  const f = await fixture()
  const request = await f.add()
  expect(f.supervisor.view()[0]?.state).toBe("pending")
  const attempt = await f.begin(request)
  await f.settle(attempt)
  expect(f.supervisor.view()[0]?.state).toBe("pending")
  f.supervisor.ready("interactive", 1)
  expect(f.supervisor.view()[0]?.state).toBe("normal")
  f.supervisor.heartbeat("interactive", 1, [
    { packageId: request.packageId, scopeKey: "", entryId: request.entryId, directory: f.root, code: "policy-denied" },
  ])
  expect(f.supervisor.view()[0]).toMatchObject({ state: "pending", reason: "policy-denied" })
  f.supervisor.heartbeat("interactive", 1, [])
  expect(f.supervisor.view()[0]?.state).toBe("normal")
  await f.supervisor.recover({ packageId: request.packageId, scopeKey: "", action: "disable" })
  expect(f.supervisor.view()[0]?.state).toBe("disabled")
})

// Integration: a clean restart may still contain other consented runtime packages.
test.each(["exact", "process"] as const)(
  "a %s failure in the clean generation distinguishes package quarantine from engine recovery",
  async (mode) => {
    const f = await fixture()
    const first = await f.begin(await f.add())
    await f.supervisor.settle("interactive", 1, {
      type: "host-code.settle",
      requestId: "first-failure",
      attemptId: first,
      phase: "load-failed",
      reason: "load-failed",
    })
    f.supervisor.start("interactive", 2, () => {})
    const request = await f.add("remaining")
    const begun = await f.supervisor.begin("interactive", 2, request)
    if (!begun.ok) throw Error(begun.code)
    if (mode === "exact")
      await f.supervisor.settle("interactive", 2, {
        type: "host-code.settle",
        requestId: "clean-failure",
        attemptId: begun.attemptId,
        phase: "load-failed",
        reason: "reserved-id",
      })
    if (mode === "process")
      await f.supervisor.onEngineFailed({
        purpose: "interactive",
        generation: 2,
        stage: "pre-ready",
        cause: "engine-exit",
      })
    expect(f.supervisor.requiresRecovery()).toBe(mode === "process")
    expect(f.rows().find((row) => row.package_id === request.packageId)?.trip_reason).toBe(
      mode === "exact" ? "reserved-id" : "engine-exit",
    )
    if (mode === "exact") {
      expect(f.decisions).toEqual(["clean-restart"])
      f.supervisor.ready("interactive", 2)
      const other = await f.supervisor.begin("interactive", 2, await f.add("survivor"))
      expect(other.ok).toBe(true)
      f.supervisor.heartbeat("interactive", 2)
      await f.supervisor.tick()
      expect(f.killed).toEqual([])
      expect(f.rows().find(row => row.package_id === "opencode:survivor")?.tripped_at).toBeNull()
    }
    expect(f.phases().filter(row => row.phase === "failed")).toHaveLength(2)
  },
)

// Integration: watchdog eligibility uses the real attempt ledger, not engine existence.
test.each(["interactive", "automation"] as const)("host-code watchdog never kills a plugin-free %s engine", async purpose => {
  const f = await fixture()
  if (purpose === "automation") {
    // Purposes can have the same generation number; an interactive attempt must not authorize an automation kill.
    await f.begin(await f.add())
    f.supervisor.ready("interactive", 1)
  }
  const generation = purpose === "automation" ? 1 : 2
  f.supervisor.start(purpose, generation, () => f.killed.push(generation))
  expect(f.supervisor.hasHostCodeAttempts(purpose, generation)).toBe(false)
  f.clock.value += 60_000
  f.supervisor.heartbeat("interactive", 1)
  await f.supervisor.tick()
  expect(f.killed).toEqual([])
  f.supervisor.ready(purpose, generation)
  f.clock.value += 60_000
  f.supervisor.heartbeat("interactive", 1)
  await f.supervisor.tick()
  expect(f.killed).toEqual([])
  expect(f.decisions).toEqual([])
})

test("a failed planned-stop write leaves an actual exit eligible for quarantine", async () => {
  const { spyOn } = await import("bun:test")
  const f = await fixture()
  await f.begin(await f.add())
  const mutation = spyOn(f.store, "mutate").mockRejectedValue(Error("disk unavailable"))
  await expect(f.supervisor.plannedStop("interactive", 1)).rejects.toThrow("disk unavailable")
  mutation.mockRestore()
  expect(await f.supervisor.onEngineFailed({ purpose: "interactive", generation: 1, stage: "post-ready", cause: "engine-exit" })).toBe("clean-restart")
  expect(f.rows()[0]!.trip_reason).toBe("engine-exit")
})
