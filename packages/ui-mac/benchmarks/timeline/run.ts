import { createHash } from "node:crypto"
import { execFileSync, spawn } from "node:child_process"
import { access, mkdir, readFile, rm, writeFile } from "node:fs/promises"
import { cpus, arch, platform, release, totalmem } from "node:os"
import { fileURLToPath, URL } from "node:url"
import { chromium, type CDPSession } from "playwright-core"
import { build, preview } from "vite"
import { materializeTimelineBenchmarkFixture, timelineBenchmarkFixture } from "./fixture"
import type { TimelineHistoryResult, TimelineReadyResult, TimelineStreamResult } from "./types"

type RendererMemory = {
  jsHeapUsedBytes: number
  jsHeapTotalBytes: number
  documents: number
  nodes: number
  eventListeners: number
}

type BenchmarkRun = {
  run: number
  coldOpen: TimelineReadyResult
  stream: TimelineStreamResult
  history: TimelineHistoryResult
  rendererMemory: {
    afterColdOpen: RendererMemory
    afterStreaming: RendererMemory
    afterHistoryLoad: RendererMemory
  }
  network: {
    loopbackRequests: number
    blockedExternalRequests: string[]
  }
  diagnostics: {
    pageErrors: string[]
  }
}

/**
 * 子进程每完成一个阶段就把已量到的写进 rawPath;失败时追加 failedPhase / error 并以非零退出(§4.18,`#1939`)。
 * 全部阶段完成且没有失败的记录就是一轮完整的 BenchmarkRun。
 */
type RunRecord = {
  run: number
  completedPhases: string[]
  coldOpen?: TimelineReadyResult
  stream?: TimelineStreamResult
  history?: TimelineHistoryResult
  rendererMemory: Partial<BenchmarkRun["rendererMemory"]>
  network?: BenchmarkRun["network"]
  diagnostics?: BenchmarkRun["diagnostics"]
  failedPhase?: string
  error?: string
}

type RunFailure = { run: number; phase: string; error: string }

const here = fileURLToPath(new URL(".", import.meta.url))
const repo = fileURLToPath(new URL("../../../..", import.meta.url))
const config = fileURLToPath(new URL("./vite.config.ts", import.meta.url))
const script = fileURLToPath(import.meta.url)
const output = process.env.CODEPUPPY_TIMELINE_BENCH_OUTPUT ?? `/tmp/codepuppy-timeline-benchmark-${Date.now()}`
const chrome = process.env.CHROME_PATH ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
const commit = execFileSync("git", ["rev-parse", "HEAD"], { cwd: repo, encoding: "utf8" }).trim()
const tree = execFileSync("git", ["rev-parse", "HEAD^{tree}"], { cwd: repo, encoding: "utf8" }).trim()
const dirty = execFileSync("git", ["status", "--porcelain"], { cwd: repo, encoding: "utf8" }).trim()

if (dirty && process.env.CODEPUPPY_TIMELINE_BENCH_ALLOW_DIRTY !== "1")
  throw new Error("Refusing to record a baseline from a dirty worktree")

await access(chrome).catch(() => {
  throw new Error(`Chrome executable not found: ${chrome}`)
})
const fixture = materializeTimelineBenchmarkFixture()
const fixtureSha256 = createHash("sha256").update(JSON.stringify(fixture)).digest("hex")
const childRun = process.env.CODEPUPPY_TIMELINE_BENCH_CHILD_RUN
/** 正在跑的阶段;失败时记进结果,指得到是哪一段坏的。 */
let activePhase = "launch"

if (childRun) {
  const run = Number(childRun)
  const baseURL = process.env.CODEPUPPY_TIMELINE_BENCH_CHILD_BASE_URL
  const rawPath = process.env.CODEPUPPY_TIMELINE_BENCH_CHILD_OUTPUT
  if (![1, 2, 3].includes(run) || !baseURL || !rawPath) throw new Error("Invalid timeline benchmark child input")
  const record: RunRecord = { run, completedPhases: [], rendererMemory: {} }
  const save = () => writeFile(rawPath, `${JSON.stringify(record, null, 2)}\n`)
  try {
    await benchmarkRun(run, baseURL, record, save)
    const pageErrors = record.diagnostics?.pageErrors.length ?? 0
    if (pageErrors > 0) {
      activePhase = "page-errors"
      throw new Error(`Run ${run} captured ${pageErrors} page error(s)`)
    }
  } catch (error) {
    record.failedPhase ??= activePhase
    record.error = error instanceof Error ? error.message : String(error)
    await save()
    process.stderr.write(`run ${run}/3 failed in ${record.failedPhase}: ${record.error}\n`)
    process.exit(1)
  }
  process.stdout.write(`run ${run}/3 complete\n`)
  process.exit(0)
}

await mkdir(output, { recursive: true })
await build({ configFile: config, logLevel: "warn", mode: "production" })
const server = await preview({ configFile: config, logLevel: "warn" })
const baseURL = server.resolvedUrls?.local[0] ?? "http://127.0.0.1:4175/"
const runs: BenchmarkRun[] = []
const failures: RunFailure[] = []
const rawRuns: { file: string; sha256: string }[] = []

try {
  // 三轮都跑完:一轮失败不丢别的轮已量到的结果;失败轮记下轮次、阶段与错误,最后统一以非零退出。
  for (const run of [1, 2, 3]) {
    const file = `run-${run}.json`
    const rawPath = `${output}/${file}`
    await rm(rawPath, { force: true })
    const exit = await runWorker(run, baseURL, rawPath)
    const raw = await readFile(rawPath, "utf8").catch(() => undefined)
    if (raw !== undefined) rawRuns.push({ file, sha256: createHash("sha256").update(raw).digest("hex") })
    const record = parseRunRecord(raw)
    if (exit === undefined && record && record.failedPhase === undefined) runs.push(record as BenchmarkRun)
    // 子进程被杀或没留下可读的结果 ⇒ 阶段记 unknown。
    else failures.push({ run, phase: record?.failedPhase ?? "unknown", error: record?.error ?? exit ?? "no complete result" })
  }

  const summary = {
    schemaVersion: 1,
    measuredCommit: commit,
    measuredTree: tree,
    dirtyWorktreeAllowed: dirty.length > 0,
    fixtureSha256,
    fixture: timelineBenchmarkFixture,
    command: `CHROME_PATH=${chrome} CODEPUPPY_TIMELINE_BENCH_OUTPUT=<evidence>/raw bun run bench:timeline (from packages/ui-mac; three serial runs)`,
    productionBuild: "Vite production build + loopback preview",
    browser: {
      executable: chrome,
      version: execFileSync(chrome, ["--version"], { encoding: "utf8" }).trim(),
      headless: true,
    },
    runtime: {
      bun: process.versions.bun ?? "unknown",
      platform: platform(),
      release: release(),
      arch: arch(),
      cpu: cpus()[0]?.model ?? "unknown",
      logicalCpus: cpus().length,
      totalMemoryBytes: totalmem(),
    },
    isolation: {
      serialRuns: true,
      freshWorkerProcessPerRun: true,
      freshBrowserPerRun: true,
      viewport: timelineBenchmarkFixture.viewport,
      electronStarted: false,
      credentialsUsed: false,
      realApiKeysUsed: false,
      network: "loopback-only; every non-loopback page request is aborted",
    },
    successfulRuns: runs.map((run) => run.run),
    failures,
    medians: runs.length === 0 ? null : {
      coldOpenMs: median(runs.map((run) => run.coldOpen.coldOpenMs)),
      streamP95RafGapMs: median(runs.map((run) => run.stream.p95RafGapMs)),
      streamMaxRafGapMs: median(runs.map((run) => run.stream.maxRafGapMs)),
      streamEstimatedFrameLossRatio: median(runs.map((run) => run.stream.estimatedFrameLossRatio)),
      streamLongTaskCount: median(runs.map((run) => run.stream.longTasks.length)),
      streamLongTaskDurationMs: median(
        runs.map((run) => run.stream.longTasks.reduce((sum, task) => sum + task.durationMs, 0)),
      ),
      scrollToTopLatencyMs: median(runs.map((run) => run.history.scrollToTopLatencyMs)),
      historyPrependLatencyMs: median(runs.map((run) => run.history.historyPrependLatencyMs)),
      historyAnchorOffsetDeltaPx: median(runs.map((run) => run.history.anchorOffsetDeltaPx!)),
      rendererHeapAfterColdOpenBytes: median(runs.map((run) => run.rendererMemory.afterColdOpen.jsHeapUsedBytes)),
      rendererHeapAfterStreamingBytes: median(runs.map((run) => run.rendererMemory.afterStreaming.jsHeapUsedBytes)),
      rendererHeapAfterHistoryLoadBytes: median(runs.map((run) => run.rendererMemory.afterHistoryLoad.jsHeapUsedBytes)),
      rendererHeapHistoryDeltaBytes: median(
        runs.map(
          (run) =>
            run.rendererMemory.afterHistoryLoad.jsHeapUsedBytes - run.rendererMemory.afterStreaming.jsHeapUsedBytes,
        ),
      ),
    },
    rawRuns,
  }
  await writeFile(`${output}/summary.json`, `${JSON.stringify(summary, null, 2)}\n`)
  process.stdout.write(`${output}/summary.json\n`)
} finally {
  await server.close()
}

if (failures.length > 0) {
  process.stderr.write(
    `timeline benchmark: ${failures.length}/3 run(s) failed: ${failures.map((failure) => `run ${failure.run} in ${failure.phase}`).join(", ")}\n`,
  )
  process.exit(1)
}

/** 子进程正常退出 ⇒ undefined;否则是退出原因。 */
async function runWorker(run: number, baseURL: string, rawPath: string) {
  return new Promise<string | undefined>((resolve) => {
    const child = spawn(process.execPath, [script], {
      cwd: process.cwd(),
      env: {
        ...process.env,
        CODEPUPPY_TIMELINE_BENCH_CHILD_RUN: String(run),
        CODEPUPPY_TIMELINE_BENCH_CHILD_BASE_URL: baseURL,
        CODEPUPPY_TIMELINE_BENCH_CHILD_OUTPUT: rawPath,
      },
      stdio: "inherit",
    })
    child.once("error", (error) => resolve(`Timeline benchmark run ${run} failed to start: ${error.message}`))
    child.once("exit", (code, signal) =>
      resolve(code === 0 ? undefined : `Timeline benchmark run ${run} exited with ${code ?? signal ?? "unknown"}`),
    )
  })
}

function parseRunRecord(raw: string | undefined): RunRecord | undefined {
  if (raw === undefined) return undefined
  try {
    return JSON.parse(raw) as RunRecord
  } catch {
    return undefined
  }
}

async function benchmarkRun(run: number, baseURL: string, record: RunRecord, save: () => Promise<void>) {
  const browser = await chromium.launch({
    executablePath: chrome,
    headless: true,
    args: [
      "--headless=new",
      "--disable-background-networking",
      "--disable-background-timer-throttling",
      "--disable-backgrounding-occluded-windows",
      "--disable-renderer-backgrounding",
      "--no-first-run",
    ],
  })
  const blockedExternalRequests: string[] = []
  const pageErrors: string[] = []
  let loopbackRequests = 0
  let completed = false
  const done = async (name: string) => {
    record.completedPhases.push(name)
    record.network = { loopbackRequests, blockedExternalRequests: [...blockedExternalRequests] }
    record.diagnostics = { pageErrors: [...pageErrors] }
    await save()
  }
  try {
    const context = await browser.newContext({
      viewport: {
        width: timelineBenchmarkFixture.viewport.width,
        height: timelineBenchmarkFixture.viewport.height,
      },
      deviceScaleFactor: timelineBenchmarkFixture.viewport.deviceScaleFactor,
      serviceWorkers: "block",
    })
    await context.route("**/*", async (route) => {
      const url = new URL(route.request().url())
      if (url.hostname === "127.0.0.1") {
        loopbackRequests += 1
        await route.continue()
        return
      }
      blockedExternalRequests.push(route.request().url())
      await route.abort("blockedbyclient")
    })
    const page = await context.newPage()
    page.on("pageerror", (error) => {
      pageErrors.push(error.stack ?? error.message)
      process.stderr.write(`run ${run} page error: ${error.message}\n`)
    })
    const cdp = await context.newCDPSession(page)
    await cdp.send("Network.enable")
    await cdp.send("Network.setCacheDisabled", { cacheDisabled: true })
    await cdp.send("Performance.enable")
    await phase(run, "navigation", page.goto(`${baseURL}?run=${run}`, { waitUntil: "load" }), 30_000)
    await done("navigation")
    const coldOpen = await phase(
      run,
      "cold-open",
      page.evaluate(() => window.__codepuppyTimelineBenchmark.ready),
      30_000,
    )
    assertColdOpen(coldOpen)
    record.coldOpen = coldOpen
    record.rendererMemory.afterColdOpen = await rendererMemory(cdp)
    await done("cold-open")
    const stream = await phase(
      run,
      "streaming",
      page.evaluate(
        (durationMs) => window.__codepuppyTimelineBenchmark.runStreaming(durationMs),
        timelineBenchmarkFixture.streamDurationMs,
      ),
      timelineBenchmarkFixture.streamDurationMs + 30_000,
    )
    assertStream(stream)
    record.stream = stream
    record.rendererMemory.afterStreaming = await rendererMemory(cdp)
    await done("streaming")
    const history = await phase(
      run,
      "history-load",
      page.evaluate(() => window.__codepuppyTimelineBenchmark.runHistoryLoad()),
      30_000,
    )
    assertHistory(history)
    record.history = history
    record.rendererMemory.afterHistoryLoad = await rendererMemory(cdp)
    await done("history-load")
    await phase(run, "context-close", context.close(), 10_000)
    await done("context-close")
    completed = true
  } catch (error) {
    // 记下出错那一刻的阶段;下面的 browser-close 还会改写 activePhase。
    record.failedPhase ??= activePhase
    throw error
  } finally {
    try {
      await phase(run, "browser-close", browser.close(), 10_000)
    } catch (error) {
      if (completed) throw error
      process.stderr.write(`run ${run}/3 browser-close failed after primary failure: ${String(error)}\n`)
    }
  }
}

async function phase<T>(run: number, name: string, task: Promise<T>, timeoutMs: number): Promise<T> {
  activePhase = name
  process.stdout.write(`run ${run}/3 ${name} start\n`)
  let timer: ReturnType<typeof setTimeout> | undefined
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`Run ${run} ${name} exceeded ${timeoutMs}ms`)), timeoutMs)
  })
  try {
    const result = await Promise.race([task, timeout])
    process.stdout.write(`run ${run}/3 ${name} complete\n`)
    return result
  } finally {
    if (timer !== undefined) clearTimeout(timer)
  }
}

async function rendererMemory(cdp: CDPSession): Promise<RendererMemory> {
  await cdp.send("HeapProfiler.collectGarbage")
  const result = (await cdp.send("Performance.getMetrics")) as {
    metrics: { name: string; value: number }[]
  }
  const dom = (await cdp.send("Memory.getDOMCounters")) as {
    documents: number
    nodes: number
    jsEventListeners: number
  }
  const metrics = Object.fromEntries(result.metrics.map((metric) => [metric.name, metric.value]))
  return {
    jsHeapUsedBytes: metrics.JSHeapUsedSize ?? 0,
    jsHeapTotalBytes: metrics.JSHeapTotalSize ?? 0,
    documents: dom.documents,
    nodes: dom.nodes,
    eventListeners: dom.jsEventListeners,
  }
}

function assertColdOpen(result: TimelineReadyResult) {
  if (result.mountedRows !== result.expectedRows)
    throw new Error(`Cold-open row mismatch: ${result.mountedRows}/${result.expectedRows}`)
  if (result.scrollHeight <= result.clientHeight) throw new Error("Large-session fixture did not overflow the viewport")
}

function assertStream(result: TimelineStreamResult) {
  if (result.observedDurationMs < timelineBenchmarkFixture.streamDurationMs)
    throw new Error(`Streaming window was too short: ${result.observedDurationMs}ms`)
  if (result.updates < timelineBenchmarkFixture.streamDurationMs / timelineBenchmarkFixture.streamIntervalMs - 5)
    throw new Error(`Streaming updates were incomplete: ${result.updates}`)
  if (result.rafGapsMs.length === 0) throw new Error("Streaming RAF diagnostics are empty")
}

function assertHistory(result: TimelineHistoryResult) {
  if (result.rowsAfter - result.rowsBefore !== result.insertedRows)
    throw new Error(`History row mismatch: ${result.rowsBefore} -> ${result.rowsAfter}`)
  if (result.anchorOffsetDeltaPx === null) throw new Error("History anchor diagnostic is unavailable")
}

function median(values: number[]) {
  const sorted = [...values].sort((a, b) => a - b)
  return sorted[Math.floor(sorted.length / 2)]!
}
