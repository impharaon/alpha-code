// REQ-093/#279 —— run/project artifact quota 预约准入。真实 temp project + 真实
// `.part → fsync → reservation scan/decision → final rename`:末余额多进程、崩溃预约与脱敏错误面。

import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test"
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { uniquePartPath, writeChunksChecked, type ArtifactDownloadOutcome } from "./codepuppy-artifact-download"
import {
  artifactQuotaReservationsPath,
  ARTIFACT_QUOTA_MACHINE_ID_FILE,
  finalizeArtifactWithQuota,
  initializeArtifactQuotaEnvironment,
  type ArtifactQuotaFinalizeOptions,
  type ArtifactQuotaLimits,
} from "./artifact-service"
import { PROJECT_HIDDEN_DIR } from "../../../ext/host/shared/project-hidden-dir"

const RUN = "job-quota"
const OTHER_RUN = "job-other"
const SECRET = "Bearer-TOKEN-MARKER-req093"
const YIELDED_DETAIL = "artifact quota admission yielded to an earlier reservation"
const RACE_ROUNDS = Number(process.env.ARTIFACT_QUOTA_STRESS_ROUNDS ?? "1")
if (!Number.isSafeInteger(RACE_ROUNDS) || RACE_ROUNDS <= 0)
  throw new Error("ARTIFACT_QUOTA_STRESS_ROUNDS must be a positive integer")
const RACE_TEST_TIMEOUT = Math.max(20_000, RACE_ROUNDS * 1_000)
const RACE_STARTED_AT = Date.parse("2026-07-20T12:00:00.000Z")

/**
 * `#1300`:期限判据不再量墙钟。产品里的期限/预算全部读 `Date.now()`(注入的 `now` 只管预约时间戳),
 * 所以把 `Date.now` 冻住:循环里「到期了没」在钩子把时钟拨过去之前恒为「没到」—— 满载时也不会在
 * 钩子被触到之前先自行到期。真计时器(setTimeout)不受影响,于是「钩子永不返回 ⇒ 只能由期限计时器
 * 收尾」这一形状仍然成立,且与机器闲忙无关。原判据 `expect(Date.now() - startedAt).toBeLessThan(100)`
 * 在同机 31 个 bun test 并跑时收到 156ms,拦下一个纯文档 PR。
 */
function freezeClock() {
  const real = Date.now
  let frozen = real()
  Date.now = () => frozen
  return {
    advance: (ms: number) => {
      frozen += ms
    },
    restore: () => {
      Date.now = real
    },
  }
}

async function withFrozenClock<T>(run: (advance: (ms: number) => void) => Promise<T>): Promise<T> {
  const clock = freezeClock()
  try {
    return await run(clock.advance)
  } finally {
    clock.restore()
  }
}

/** 永不返回的钩子:被触到即记下,然后把收尾交给期限计时器。 */
function hang(onEntered: () => void) {
  return () => {
    onEntered()
    return new Promise<void>(() => {})
  }
}

let projectDir: string
let reservationCounter: number
let machineId: string
const artifactsDir = (runId = RUN) => join(projectDir, PROJECT_HIDDEN_DIR, "runs", runId, "artifacts")
const target = (name: string) => join(artifactsDir(), name)

beforeEach(async () => {
  projectDir = realpathSync(mkdtempSync(join(tmpdir(), "artifact-quota-")))
  reservationCounter = 100
  mkdirSync(artifactsDir(), { recursive: true })
  const initialized = await initializeArtifactQuotaEnvironment(projectDir)
  if (!initialized.ok) throw new Error(`test setup: artifact quota initialization failed (${initialized.error})`)
  machineId = readFileSync(join(projectDir, ARTIFACT_QUOTA_MACHINE_ID_FILE), "utf8").trim()
})

afterEach(() => {
  rmSync(projectDir, { recursive: true, force: true })
})

function limits(over: Partial<ArtifactQuotaLimits> = {}): ArtifactQuotaLimits {
  return { runMaxBytes: 10, runMaxCount: 10, projectMaxBytes: 20, ...over }
}

function finalize(opts: ArtifactQuotaFinalizeOptions = {}) {
  return (input: Parameters<typeof finalizeArtifactWithQuota>[2]) =>
    finalizeArtifactWithQuota(projectDir, RUN, input, opts)
}

async function write(name: string, content: string, opts: ArtifactQuotaFinalizeOptions = {}) {
  return writeChunksChecked(
    (async function* () {
      yield Buffer.from(content)
    })(),
    {
      targetPath: target(name),
      maxBytes: 100,
      expectedSize: Buffer.byteLength(content),
      via: "stream",
      finalize: finalize(opts),
    },
  )
}

function stagingResidue(): string[] {
  return readdirSync(artifactsDir()).filter((name) => name.endsWith(".part"))
}

function reservations(runId = RUN): string[] {
  const dir = artifactQuotaReservationsPath(projectDir, runId)
  if (!dir || !existsSync(dir)) return []
  return readdirSync(dir)
}

function seedReservation(
  over: Partial<{ pid: number; machineId: string; declaredBytes: number; startedAt: string; uuid: string }> = {},
  runId = RUN,
): string {
  const dir = artifactQuotaReservationsPath(projectDir, runId)
  if (!dir) throw new Error("test setup: reservation path unavailable")
  mkdirSync(dir, { recursive: true })
  const uuid = `00000000-0000-4000-8000-${String(reservationCounter++).padStart(12, "0")}`
  const record = {
    pid: process.pid,
    machineId,
    declaredBytes: 1,
    startedAt: String(RACE_STARTED_AT * 1_000),
    uuid,
    ...over,
  }
  const file = join(dir, `${record.startedAt}-${record.uuid}.json`)
  writeFileSync(file, JSON.stringify(record) + "\n", { flag: "wx" })
  return file
}

type ChildFinalizeResult = { name: string; result: ArtifactDownloadOutcome }

async function waitForBarrier(
  barrierDir: string,
  marker: string,
  deadline: number,
  children: Bun.Subprocess<"ignore", "pipe", "pipe">[],
) {
  while (!existsSync(join(barrierDir, marker)) && Date.now() < deadline) await Bun.sleep(5)
  if (existsSync(join(barrierDir, marker))) return
  children.forEach((child) => child.kill())
  throw new Error(`artifact quota barrier failed (${marker})`)
}

async function runConcurrentFinalizers(names: string[], quota: ArtifactQuotaLimits, scenario: "race" | "ordered") {
  const barrierDir = mkdtempSync(join(projectDir, "artifact-quota-barrier-"))
  const helper = join(import.meta.dir, "artifact-quota-child.ts")
  const deadline = Date.now() + 10_000
  const children = names.map((name, index) =>
    Bun.spawn(
      [
        process.execPath,
        helper,
        projectDir,
        RUN,
        name,
        "x",
        barrierDir,
        index.toString(),
        JSON.stringify(quota),
        deadline.toString(),
        RACE_STARTED_AT.toString(),
        scenario,
      ],
      { stdin: "ignore", stdout: "pipe", stderr: "pipe" },
    ),
  )

  await Promise.all(names.map((_, index) => waitForBarrier(barrierDir, `reserved-${index}`, deadline, children)))
  if (scenario === "race") {
    writeFileSync(join(barrierDir, "scan"), "scan\n", { flag: "wx" })
    await Promise.all(
      names.map(async (_, index) => {
        while (
          !existsSync(join(barrierDir, `scanned-${index}`)) &&
          !existsSync(join(barrierDir, `done-${index}`)) &&
          Date.now() < deadline
        )
          await Bun.sleep(5)
        if (existsSync(join(barrierDir, `scanned-${index}`)) || existsSync(join(barrierDir, `done-${index}`))) return
        children.forEach((child) => child.kill())
        throw new Error(`artifact quota decision barrier failed (${index})`)
      }),
    )
  }
  if (scenario === "ordered") {
    writeFileSync(join(barrierDir, "scan-0"), "scan\n", { flag: "wx" })
    await waitForBarrier(barrierDir, "scanned-0", deadline, children)
    for (const index of names
      .slice(1)
      .map((_, offset) => offset + 1)
      .reverse()) {
      writeFileSync(join(barrierDir, `scan-${index}`), "scan\n", { flag: "wx" })
      await waitForBarrier(barrierDir, `done-${index}`, deadline, children)
    }
  }

  // 证伪屏障固定在“扫描+准入判定完成”之后、“final rename”之前。
  expect(names.some((name) => existsSync(target(name)))).toBe(false)
  expect(readFileSync(join(barrierDir, "reserved-0"), "utf8").trim()).toContain("reservations")
  writeFileSync(join(barrierDir, "commit"), "commit\n", { flag: "wx" })

  const killTimer = setTimeout(() => children.forEach((child) => child.kill()), Math.max(1, deadline - Date.now()))
  const [codes, stdout, stderr] = await Promise.all([
    Promise.all(children.map((child) => child.exited)),
    Promise.all(children.map((child) => new Response(child.stdout).text())),
    Promise.all(children.map((child) => new Response(child.stderr).text())),
  ])
  clearTimeout(killTimer)
  rmSync(barrierDir, { recursive: true, force: true })
  if (codes.some((code) => code !== 0))
    throw new Error(`artifact quota child failed (${codes.join(", ")}): ${stderr.join(" | ")}`)
  return stdout.map((output) => JSON.parse(output) as ChildFinalizeResult)
}

async function runLateLowerKeyFinalizers(names: [string, string], quota: ArtifactQuotaLimits) {
  const barrierDir = mkdtempSync(join(projectDir, "artifact-quota-late-lower-"))
  const helper = join(import.meta.dir, "artifact-quota-child.ts")
  const deadline = Date.now() + 10_000
  const spawn = (name: string, index: number) =>
    Bun.spawn(
      [
        process.execPath,
        helper,
        projectDir,
        RUN,
        name,
        "x",
        barrierDir,
        index.toString(),
        JSON.stringify(quota),
        deadline.toString(),
        RACE_STARTED_AT.toString(),
        "ordered",
      ],
      { stdin: "ignore", stdout: "pipe", stderr: "pipe" },
    )
  const greater = spawn(names[1], 1)
  const children = [greater]
  await waitForBarrier(barrierDir, "reserved-1", deadline, children)
  writeFileSync(join(barrierDir, "scan-1"), "scan\n", { flag: "wx" })
  await waitForBarrier(barrierDir, "scanned-1", deadline, children)

  const lower = spawn(names[0], 0)
  children.push(lower)
  await waitForBarrier(barrierDir, "reserved-0", deadline, children)
  writeFileSync(join(barrierDir, "scan-0"), "scan\n", { flag: "wx" })
  await waitForBarrier(barrierDir, "scanned-0", deadline, children)
  expect(names.some((name) => existsSync(target(name)))).toBe(false)
  writeFileSync(join(barrierDir, "commit"), "commit\n", { flag: "wx" })

  const killTimer = setTimeout(() => children.forEach((child) => child.kill()), Math.max(1, deadline - Date.now()))
  const [codes, stdout, stderr] = await Promise.all([
    Promise.all(children.map((child) => child.exited)),
    Promise.all(children.map((child) => new Response(child.stdout).text())),
    Promise.all(children.map((child) => new Response(child.stderr).text())),
  ])
  clearTimeout(killTimer)
  rmSync(barrierDir, { recursive: true, force: true })
  if (codes.some((code) => code !== 0))
    throw new Error(`artifact quota late-lower child failed (${codes.join(", ")}): ${stderr.join(" | ")}`)
  return stdout.map((output) => JSON.parse(output) as ChildFinalizeResult)
}

function expectMinimumOnly(results: ChildFinalizeResult[], names: string[]) {
  expect(
    results.find((entry) => entry.name === names[0])?.result.ok,
    `minimum reservation failed: ${JSON.stringify(results)}`,
  ).toBe(true)
  results
    .filter((entry) => entry.name !== names[0])
    .forEach((entry) => expect(entry.result).toEqual({ ok: false, error: "over-limit", detail: YIELDED_DETAIL }))
  expect(names.map((name) => existsSync(target(name))).filter(Boolean)).toHaveLength(1)
  expect(reservations()).toEqual([])
  expect(stagingResidue()).toEqual([])
}

describe("finalizeArtifactWithQuota", () => {
  test("machine identity persists in userData", async () => {
    const initialized = await initializeArtifactQuotaEnvironment(projectDir)

    expect(initialized).toEqual({ ok: true })
    expect(readFileSync(join(projectDir, ARTIFACT_QUOTA_MACHINE_ID_FILE), "utf8").trim()).toBe(machineId)
  })

  test("under both run and project limits admits before final rename and removes its reservation", async () => {
    writeFileSync(target("existing.bin"), "1234")
    const result = await write("admitted.bin", "12345", { limits: limits() })

    expect(result.ok).toBe(true)
    expect(readFileSync(target("admitted.bin"), "utf8")).toBe("12345")
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  // #901: 唯一 final 落名点(fs.promises.rename)前的折叠比较(NFC + toLowerCase)兜底——callers
  // (codepuppy-workdir.ts / cloud-ipc.ts)已按同一折叠键预约过名字,这里是不可绕过的最后一道:真出现
  // 折叠键相同但字符串不同的既有文件时一律拒绝,绝不静默覆盖。host-independent:不依赖测试机文件
  // 系统是否大小写敏感——判据是显式 readdir + 折叠比较,不是让 OS 的 rename 语义去揭示冲突。
  test("final rename refuses a target that only differs from an existing artifact by case", async () => {
    writeFileSync(target("Report.pdf"), "original-bytes")
    const generousLimits = limits({ runMaxBytes: 1_000, projectMaxBytes: 2_000 })
    const result = await write("report.pdf", "clobbering-bytes", { limits: generousLimits })

    expect(result).toMatchObject({ ok: false, error: "disk" })
    expect(String((result as { detail?: string }).detail)).toContain("case-insensitively")
    // the pre-existing artifact must keep its original bytes — no silent overwrite. (Not asserting
    // `existsSync(target("report.pdf"))` here: on a case-insensitive host that path *is*
    // "Report.pdf", so that check would just re-test the OS, not our guard.)
    expect(readFileSync(target("Report.pdf"), "utf8")).toBe("original-bytes")
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test("exact re-download of the same target name is still allowed (not a #901 false positive)", async () => {
    writeFileSync(target("report.pdf"), "stale-bytes")
    const generousLimits = limits({ runMaxBytes: 1_000, projectMaxBytes: 2_000 })
    const result = await write("report.pdf", "refreshed-bytes", { limits: generousLimits })

    expect(result.ok).toBe(true)
    expect(readFileSync(target("report.pdf"), "utf8")).toBe("refreshed-bytes")
  })

  test("replacement admission never subtracts a pre-scan target snapshot", async () => {
    writeFileSync(target("replace.bin"), "12345")
    writeFileSync(target("other.bin"), "12345")
    const result = await write("replace.bin", "x", { limits: limits({ runMaxCount: 10 }) })

    expect(result).toEqual({
      ok: false,
      error: "over-limit",
      detail: "artifact quota exceeded (run bytes: next 11, limit 10)",
    })
    expect(readFileSync(target("replace.bin"), "utf8")).toBe("12345")
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test("run byte and count limits fail closed with no final file, reservation, or staging residue", async () => {
    writeFileSync(target("existing.bin"), "12345678")
    const bytes = await write("run-bytes.bin", "123", { limits: limits() })
    expect(bytes).toMatchObject({ ok: false, error: "over-limit" })
    expect(String((bytes as { detail?: string }).detail)).toContain("run bytes")

    const count = await write("run-count.bin", "1", { limits: limits({ runMaxBytes: 100, runMaxCount: 1 }) })
    expect(count).toMatchObject({ ok: false, error: "over-limit" })
    expect(String((count as { detail?: string }).detail)).toContain("run artifact count")
    expect(existsSync(target("run-bytes.bin"))).toBe(false)
    expect(existsSync(target("run-count.bin"))).toBe(false)
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test("project limit includes committed bytes and reservations from other runs", async () => {
    mkdirSync(artifactsDir(OTHER_RUN), { recursive: true })
    writeFileSync(join(artifactsDir(OTHER_RUN), "other.bin"), "12345678")
    seedReservation({ declaredBytes: 1 }, OTHER_RUN)
    const result = await write("project.bin", "12", {
      limits: limits({ runMaxBytes: 100, projectMaxBytes: 10 }),
      now: () => new Date(RACE_STARTED_AT + 1_000),
      pidAlive: () => true,
    })

    expect(result).toEqual({ ok: false, error: "over-limit", detail: YIELDED_DETAIL })
    expect(existsSync(target("project.bin"))).toBe(false)
    expect(reservations(OTHER_RUN)).toHaveLength(1)
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test(
    "two Bun processes racing for the final byte admit exactly the minimum key",
    async () => {
      writeFileSync(target("existing.bin"), "1234")
      for (let round = 0; round < RACE_ROUNDS; round++) {
        const names = [`racer-a-${round}.bin`, `racer-b-${round}.bin`]
        const results = await runConcurrentFinalizers(names, limits({ runMaxBytes: 5, projectMaxBytes: 5 }), "race")

        expectMinimumOnly(results, names)
        names.forEach((name) => rmSync(target(name), { force: true }))
      }
    },
    RACE_TEST_TIMEOUT,
  )

  test(
    "three-process interleaving admits no pair and the minimum key progresses",
    async () => {
      writeFileSync(target("existing.bin"), "1234")
      for (let round = 0; round < RACE_ROUNDS; round++) {
        const names = [`triple-a-${round}.bin`, `triple-b-${round}.bin`, `triple-c-${round}.bin`]
        const results = await runConcurrentFinalizers(names, limits({ runMaxBytes: 5, projectMaxBytes: 5 }), "ordered")

        expectMinimumOnly(results, names)
        names.forEach((name) => rmSync(target(name), { force: true }))
      }
    },
    RACE_TEST_TIMEOUT,
  )

  test("a lower key published after a greater key's decision cannot double-admit", async () => {
    writeFileSync(target("existing.bin"), "1234")
    const names: [string, string] = ["late-lower.bin", "already-decided.bin"]
    const results = await runLateLowerKeyFinalizers(names, limits({ runMaxBytes: 5, projectMaxBytes: 5 }))

    expect(results.find((entry) => entry.name === names[1])?.result.ok).toBe(true)
    expect(results.find((entry) => entry.name === names[0])?.result).toEqual({
      ok: false,
      error: "over-limit",
      detail: "artifact quota exceeded (run bytes: next 6, limit 5)",
    })
    expect(names.map((name) => existsSync(target(name)))).toEqual([false, true])
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test("a crashed reservation stays conservatively charged until same-machine PID death is conclusive", async () => {
    writeFileSync(target("existing.bin"), "1234")
    writeFileSync(uniquePartPath(target("orphan.bin")), "orphan staging is excluded")
    const owner = Bun.spawn([process.execPath, "-e", "setInterval(() => {}, 1000)"], {
      stdin: "ignore",
      stdout: "ignore",
      stderr: "ignore",
    })
    const stale = seedReservation({ pid: owner.pid })

    const live = await write("live-owner.bin", "x", {
      limits: limits({ runMaxBytes: 5, projectMaxBytes: 5 }),
      now: () => new Date(RACE_STARTED_AT + 1_000),
    })
    expect(live).toEqual({ ok: false, error: "over-limit", detail: YIELDED_DETAIL })
    expect(existsSync(stale)).toBe(true)

    owner.kill()
    await owner.exited
    const indeterminate = await write("unknown-owner.bin", "x", {
      limits: limits({ runMaxBytes: 5, projectMaxBytes: 5 }),
      now: () => new Date(RACE_STARTED_AT + 2_000),
      pidAlive: () => undefined,
    })
    expect(indeterminate).toEqual({ ok: false, error: "over-limit", detail: YIELDED_DETAIL })
    expect(existsSync(stale)).toBe(true)

    const cleaned = await write("dead-owner.bin", "x", {
      limits: limits({ runMaxBytes: 5, projectMaxBytes: 5 }),
      now: () => new Date(RACE_STARTED_AT + 3_000),
    })
    expect(cleaned).toEqual({ ok: false, error: "over-limit", detail: YIELDED_DETAIL })
    expect(existsSync(stale)).toBe(false)
    const retried = await write("dead-owner.bin", "x", {
      limits: limits({ runMaxBytes: 5, projectMaxBytes: 5 }),
      now: () => new Date(RACE_STARTED_AT + 4_000),
    })
    expect(retried.ok).toBe(true)
    expect(existsSync(target("dead-owner.bin"))).toBe(true)
    expect(reservations()).toEqual([])
  })

  test("foreign-machine reservations are never cleaned even when their PID probe says dead", async () => {
    writeFileSync(target("existing.bin"), "1234")
    const foreign = seedReservation({
      pid: 999_999,
      machineId: "ffffffff-ffff-4fff-8fff-ffffffffffff",
    })
    const result = await write("foreign-owner.bin", "x", {
      limits: limits({ runMaxBytes: 5, projectMaxBytes: 5 }),
      now: () => new Date(RACE_STARTED_AT + 1_000),
      pidAlive: () => false,
    })

    expect(result).toEqual({ ok: false, error: "over-limit", detail: YIELDED_DETAIL })
    expect(existsSync(foreign)).toBe(true)
    expect(existsSync(target("foreign-owner.bin"))).toBe(false)
  })

  test("mistaken peer cleanup is harmless because the owner rechecks its reservation before rename", async () => {
    let scanned!: () => void
    let resume!: () => void
    const reachedScan = new Promise<void>((resolve) => (scanned = resolve))
    const resumeCommit = new Promise<void>((resolve) => (resume = resolve))
    const victim = write("victim.bin", "v", {
      limits: limits({ runMaxBytes: 100, projectMaxBytes: 100 }),
      now: () => new Date(RACE_STARTED_AT),
      testHooks: {
        async afterQuotaScan() {
          scanned()
          await resumeCommit
        },
      },
    })
    await reachedScan

    const cleaner = await write("cleaner.bin", "c", {
      limits: limits({ runMaxBytes: 100, projectMaxBytes: 100 }),
      now: () => new Date(RACE_STARTED_AT + 1_000),
      pidAlive: () => false,
    })
    expect(cleaner.ok).toBe(true)
    resume()
    const result = await victim

    expect(result).toEqual({
      ok: false,
      error: "retryable",
      detail: "artifact quota admission retry required (own reservation changed)",
    })
    expect(existsSync(target("victim.bin"))).toBe(false)
    expect(existsSync(target("cleaner.bin"))).toBe(true)
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test("reservation content drift is retryable and the changed path is not unlinked as owned", async () => {
    let reservationFile = ""
    const result = await write("changed-reservation.bin", "x", {
      limits: limits(),
      testHooks: {
        afterReservationCreated(file) {
          reservationFile = file
        },
        afterQuotaScan() {
          appendFileSync(reservationFile, " ")
        },
      },
    })

    expect(result).toEqual({
      ok: false,
      error: "retryable",
      detail: "artifact quota admission retry required (own reservation changed)",
    })
    expect(existsSync(reservationFile)).toBe(true)
    expect(existsSync(target("changed-reservation.bin"))).toBe(false)
    expect(stagingResidue()).toEqual([])
  })

  test("staged growth after reservation is rejected at the rename boundary", async () => {
    const result = await write("growing.bin", "x", {
      limits: limits(),
      testHooks: {
        afterQuotaScan() {
          const [part] = stagingResidue()
          if (!part) throw new Error("test setup: staged file missing")
          appendFileSync(join(artifactsDir(), part), "growth")
        },
      },
    })

    expect(result).toEqual({
      ok: false,
      error: "staging-changed",
      detail: "artifact staging identity or byte count changed",
    })
    expect(existsSync(target("growing.bin"))).toBe(false)
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test("same-sized staged inode replacement is rejected at the rename boundary", async () => {
    const result = await write("replaced-stage.bin", "x", {
      limits: limits(),
      testHooks: {
        afterQuotaScan() {
          const [part] = stagingResidue()
          if (!part) throw new Error("test setup: staged file missing")
          const staged = join(artifactsDir(), part)
          const replacement = `${staged}.replacement`
          writeFileSync(replacement, "y")
          renameSync(replacement, staged)
        },
      },
    })

    expect(result).toEqual({
      ok: false,
      error: "staging-changed",
      detail: "artifact staging identity or byte count changed",
    })
    expect(existsSync(target("replaced-stage.bin"))).toBe(false)
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test("reservation convergence has deadline and round bounds without blocking the event loop", async () => {
    seedReservation({
      declaredBytes: 1,
      startedAt: String((RACE_STARTED_AT + 1_000) * 1_000),
    })
    let timerFired = false
    setTimeout(() => (timerFired = true), 0)
    const result = await write("bounded-wait.bin", "x", {
      limits: limits({ runMaxBytes: 1, projectMaxBytes: 1 }),
      now: () => new Date(RACE_STARTED_AT),
      pidAlive: () => true,
      // The rounds end it, not the clock: a deadline of 100 ms came first on a busy machine.
      testHooks: { waitPolicy: { deadlineMs: 60_000, maxRounds: 3, intervalMs: 5 } },
    })

    expect(result).toEqual({
      ok: false,
      error: "retryable",
      detail: "artifact quota admission retry required (reservation convergence round limit reached)",
    })
    expect(timerFired).toBe(true)
    expect(existsSync(target("bounded-wait.bin"))).toBe(false)
    expect(reservations()).toHaveLength(1)
    expect(stagingResidue()).toEqual([])
  })

  test("reservation convergence deadline returns the stable retryable error", async () => {
    seedReservation({
      declaredBytes: 1,
      startedAt: String((RACE_STARTED_AT + 1_000) * 1_000),
    })
    const result = await write("deadline.bin", "x", {
      limits: limits({ runMaxBytes: 1, projectMaxBytes: 1 }),
      now: () => new Date(RACE_STARTED_AT),
      pidAlive: () => true,
      testHooks: { waitPolicy: { deadlineMs: 8, maxRounds: 250, intervalMs: 5 } },
    })

    expect(result).toEqual({
      ok: false,
      error: "retryable",
      detail: "artifact quota admission retry required (reservation convergence timed out)",
    })
    expect(existsSync(target("deadline.bin"))).toBe(false)
    expect(reservations()).toHaveLength(1)
    expect(stagingResidue()).toEqual([])
  })

  test("a slow wait scan obeys the global deadline while the event loop keeps turning", async () => {
    Array.from({ length: 48 }, (_, index) => writeFileSync(target(`slow-${index}.bin`), "x"))
    seedReservation({
      declaredBytes: 1,
      startedAt: String((RACE_STARTED_AT + 1_000) * 1_000),
    })
    let slowScan = false
    let slowEntries = 0
    let yieldedChunks = 0
    // 事件循环转过没有:比扫描先排队的一个 0ms 计时器。扫描每处理一条就 `delay(0)` 让出一次,
    // 一让出,这个更早排队的计时器必然先跑 —— 与机器快慢无关(原判据是 1ms ticker 的计数)。
    let loopTurned = false
    setTimeout(() => {
      loopTurned = true
    }, 0)
    const result = await withFrozenClock((advance) =>
      write("slow-deadline.bin", "x", {
        limits: limits({ runMaxBytes: 49, runMaxCount: 100, projectMaxBytes: 49 }),
        now: () => new Date(RACE_STARTED_AT),
        pidAlive: () => true,
        testHooks: {
          afterQuotaScan() {
            slowScan = true
          },
          // 期限取大:真计时器不许先于钩子收尾;到期由第二条慢条目把冻结的时钟拨过去触发。
          waitPolicy: { deadlineMs: 5_000, maxRounds: 250, intervalMs: 1 },
          scanPolicy: { maxEntries: 1_000, yieldEvery: 1 },
          async beforeScanEntry() {
            if (!slowScan) return
            slowEntries += 1
            if (slowEntries === 2) advance(60_000)
          },
          afterScanYield() {
            if (slowScan) yieldedChunks += 1
          },
        },
      }),
    )

    expect(result).toEqual({
      ok: false,
      error: "retryable",
      detail: "artifact quota admission retry required (reservation convergence timed out)",
    })
    // 慢扫描恰好在第二条上被预算掐断(不是把 48 条扫完);第一条之后让出过至少一次事件循环。
    expect(slowEntries).toBe(2)
    expect(yieldedChunks).toBeGreaterThanOrEqual(1)
    expect(loopTurned).toBe(true)
    expect(existsSync(target("slow-deadline.bin"))).toBe(false)
    expect(reservations()).toHaveLength(1)
    expect(stagingResidue()).toEqual([])
  })

  test("slow asynchronous reservation I/O cannot overrun the wait deadline or block the event loop", async () => {
    seedReservation({
      declaredBytes: 1,
      startedAt: String((RACE_STARTED_AT + 1_000) * 1_000),
    })
    let eventLoopTicks = 0
    const ticker = setInterval(() => (eventLoopTicks += 1), 1)
    let readEntered = false
    const result = await withFrozenClock(() =>
      write("slow-reservation-read.bin", "x", {
        limits: limits({ runMaxBytes: 1, projectMaxBytes: 1 }),
        now: () => new Date(RACE_STARTED_AT),
        pidAlive: () => true,
        testHooks: {
          waitPolicy: { deadlineMs: 20, maxRounds: 250, intervalMs: 1 },
          // 读永不返回 ⇒ 唯一能收尾的是 20ms 的期限计时器;时钟冻住 ⇒ 循环不会在触到这里之前先到期。
          beforeOwnReservationRead: hang(() => {
            readEntered = true
          }),
        },
      }),
    )
    clearInterval(ticker)

    expect(result).toEqual({
      ok: false,
      error: "retryable",
      detail: "artifact quota admission retry required (reservation convergence timed out)",
    })
    expect(readEntered).toBe(true)
    expect(eventLoopTicks).toBeGreaterThan(0)
    expect(existsSync(target("slow-reservation-read.bin"))).toBe(false)
    expect(reservations()).toHaveLength(1)
    expect(stagingResidue()).toEqual([])
  })

  test("timed-out reservation reread and staged handle close cannot extend the retryable return path", async () => {
    seedReservation({
      declaredBytes: 1,
      startedAt: String((RACE_STARTED_AT + 1_000) * 1_000),
    })
    let rereadEntered = false
    let closeEntered = false
    let releaseClose = () => {}
    const result = await write("bounded-return.bin", "x", {
      limits: limits({ runMaxBytes: 1, projectMaxBytes: 1 }),
      now: () => new Date(RACE_STARTED_AT),
      pidAlive: () => true,
      testHooks: {
        waitPolicy: { deadlineMs: 10, maxRounds: 250, intervalMs: 1 },
        returnPolicy: { reservationDeadlineMs: 10, stagedCloseDeadlineMs: 10 },
        // 两个钩子在 write 返回之前都不返回:返回路径若真的等它们,本用例不会结束(由套件超时判红);
        // 它结束了 ⇒ 两段各自的期限计时器收了尾,而且是在钩子被触到之后。这里不冻时钟:
        // 两段各自在武装计时器之后第一件事就是触钩子,中间没有能先到期的复核。
        beforeReservationCleanupRead: hang(() => {
          rereadEntered = true
        }),
        // close 钩子在断言之后放行,让被放弃的那次 close 真的关掉 staged fd。永不放行 ⇒ 这个 FileHandle
        // 只能被 GC 关;bun 1.4 起那是一个未捕获错误,落在之后正好赶上 GC 的那条用例头上(10,000 条那条)。
        beforeStagedHandleClose: () => {
          closeEntered = true
          return new Promise<void>((resolve) => {
            releaseClose = resolve
          })
        },
      },
    })

    expect(result).toEqual({
      ok: false,
      error: "retryable",
      detail: "artifact quota admission retry required (reservation convergence timed out)",
    })
    expect(rereadEntered).toBe(true)
    expect(closeEntered).toBe(true)
    expect(existsSync(target("bounded-return.bin"))).toBe(false)
    expect(reservations()).toHaveLength(2)
    expect(stagingResidue()).toEqual([])
    releaseClose()
    // 一个宏任务之后,钩子之后的 `staged.handle.close()` 已经发出。
    await new Promise((resolve) => setTimeout(resolve, 0))
  })

  test("timed-out reservation deletion is abandoned without changing the retryable error", async () => {
    seedReservation({
      declaredBytes: 1,
      startedAt: String((RACE_STARTED_AT + 1_000) * 1_000),
    })
    let deleteEntered = false
    let clock: ReturnType<typeof freezeClock> | undefined
    let expire: (() => void) | undefined
    // 清理期限是一个真 setTimeout,在调读钩子之前同步武装(resolveArtifactQuotaBeforeDeadline:武装 → 调 work → 读钩子)。
    // 冻住时钟管不到它:到删除钩子之前还有一次真的异步重读(open / stat / readFile / lstat / close),满载时超过 10ms,
    // 计时器先到期,删除钩子还没被触到(PR 门满载时红过一次)。所以在读钩子里把它扣下 —— 清掉真计时器、留着它的回调 ——
    // 删除钩子一进来就触发它:期限恰好在删除悬着的时候到,与机器闲忙无关。
    const timers = spyOn(globalThis, "setTimeout")
    let result: Awaited<ReturnType<typeof write>>
    try {
      result = await write("bounded-delete.bin", "x", {
        limits: limits({ runMaxBytes: 1, projectMaxBytes: 1 }),
        now: () => new Date(RACE_STARTED_AT),
        pidAlive: () => true,
        testHooks: {
          waitPolicy: { deadlineMs: 10, maxRounds: 250, intervalMs: 1 },
          returnPolicy: { reservationDeadlineMs: 10, stagedCloseDeadlineMs: 10 },
          // 等待段仍走真时钟 —— 它是前置,满载只会让它更早到期。清理段一进来冻住时钟:重读与删除之间的到期复核不会先于删除钩子。
          beforeReservationCleanupRead() {
            clock = freezeClock()
            const last = timers.mock.calls.length - 1
            clearTimeout(timers.mock.results[last]!.value as ReturnType<typeof setTimeout>)
            expire = timers.mock.calls[last]![0] as () => void
            timers.mockRestore()
          },
          // 删除永不返回 ⇒ 只能由清理期限收尾。
          beforeReservationCleanupDelete: hang(() => {
            deleteEntered = true
            expire?.()
          }),
        },
      })
    } finally {
      timers.mockRestore()
      clock?.restore()
    }

    expect(result).toEqual({
      ok: false,
      error: "retryable",
      detail: "artifact quota admission retry required (reservation convergence timed out)",
    })
    expect(deleteEntered).toBe(true)
    expect(existsSync(target("bounded-delete.bin"))).toBe(false)
    expect(reservations()).toHaveLength(2)
    expect(stagingResidue()).toEqual([])
  })

  test("initial admission scan has a retryable wall-clock deadline", async () => {
    Array.from({ length: 48 }, (_, index) => writeFileSync(target(`initial-slow-${index}.bin`), "x"))
    let entries = 0
    let loopTurned = false
    setTimeout(() => {
      loopTurned = true
    }, 0)
    const result = await withFrozenClock((advance) =>
      write("initial-deadline.bin", "x", {
        limits: limits({ runMaxBytes: 100, runMaxCount: 100, projectMaxBytes: 100 }),
        testHooks: {
          // 期限取大:真计时器不许先收尾;到期由第三条条目把冻结的时钟拨过去触发。
          initialScanDeadlineMs: 60_000,
          scanPolicy: { maxEntries: 1_000, yieldEvery: 1 },
          async beforeScanEntry() {
            entries += 1
            if (entries === 3) advance(120_000)
          },
        },
      }),
    )

    expect(result).toEqual({
      ok: false,
      error: "retryable",
      detail: "artifact quota admission retry required (quota scan timed out)",
    })
    // 恰好扫到第三条就停(预算在每条之后复核),没有把 48 条扫完;前两条之间让出过事件循环。
    expect(entries).toBe(3)
    expect(loopTurned).toBe(true)
    expect(existsSync(target("initial-deadline.bin"))).toBe(false)
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test("a legal project above the 10,000-entry scan slice completes admission", async () => {
    const runCount = 41
    const artifactsPerRun = 245
    expect(runCount * artifactsPerRun).toBeGreaterThan(10_000)
    Array.from({ length: runCount }, (_, runIndex) => {
      const dir = join(projectDir, PROJECT_HIDDEN_DIR, "runs", `job-large-${runIndex}`, "artifacts")
      mkdirSync(dir, { recursive: true })
      Array.from({ length: artifactsPerRun }, (_, artifactIndex) =>
        writeFileSync(join(dir, `artifact-${artifactIndex}.bin`), ""),
      )
    })
    const result = await write("large-project.bin", "x", {
      limits: limits({ runMaxCount: 256, projectMaxBytes: 5 * 1024 * 1024 * 1024 }),
    })

    expect(result.ok).toBe(true)
    expect(existsSync(target("large-project.bin"))).toBe(true)
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })

  test("malformed reservations fail closed and are not mutated", async () => {
    const dir = artifactQuotaReservationsPath(projectDir, RUN)
    if (!dir) throw new Error("test setup: reservation path unavailable")
    mkdirSync(dir, { recursive: true })
    const malformed = join(dir, "0000000000000000-00000000-0000-4000-8000-000000000999.json")
    writeFileSync(malformed, "{ malformed reservation")
    const result = await write("malformed.bin", "x", { limits: limits() })

    expect(result).toEqual({
      ok: false,
      error: "disk",
      detail: "artifact quota admission unavailable (committed usage unavailable)",
    })
    expect(readFileSync(malformed, "utf8")).toBe("{ malformed reservation")
    expect(existsSync(target("malformed.bin"))).toBe(false)
    expect(reservations()).toEqual([malformed.split("/").at(-1)!])
    expect(stagingResidue()).toEqual([])
  })

  test("over-limit error is visible but omits paths and hostile metadata", async () => {
    writeFileSync(target("existing.bin"), "1234567890")
    const result = await write(`${SECRET}.bin`, "x", { limits: limits() })
    expect(result).toMatchObject({ ok: false, error: "over-limit" })
    if (result.ok) return
    expect(result.detail).toBe("artifact quota exceeded (run bytes: next 11, limit 10)")
    expect(result.detail).not.toContain(projectDir)
    expect(result.detail).not.toContain(SECRET)
    expect(result.detail.toLowerCase()).not.toContain("bearer")
    expect(reservations()).toEqual([])
    expect(stagingResidue()).toEqual([])
  })
})
