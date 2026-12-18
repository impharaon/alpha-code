/**
 * #2000: one memory sample a minute into the startup timeline (`main.memory.sample`), so a long run shows where resident
 * memory goes: Electron's own processes by kind, and the processes the engine started (connectors and their helpers),
 * found as descendants of the engine's utility process in the process table. Observation only: a failed read skips the
 * engine part of that sample.
 */
import { execFile } from "node:child_process"

/** `name` carries a utilityProcess.fork's `serviceName` option; the metric's own `serviceName` is the mojo service. */
export type MemoryMetric = { pid: number; type: string; name?: string; memory: { workingSetSize: number } }

const MB = 1024 // workingSetSize and ps rss are KiB

/** `ps -A -o pid=,ppid=,rss=` rows: pid, parent pid, resident KiB. */
function parseProcessTable(table: string) {
  return table.split("\n").flatMap((line) => {
    const [pid, ppid, rss] = line.trim().split(/\s+/).map(Number)
    return Number.isInteger(pid) && Number.isInteger(ppid) && Number.isFinite(rss) ? [{ pid: pid!, ppid: ppid!, rss: rss! }] : []
  })
}

export function memorySample(metrics: ReadonlyArray<MemoryMetric>, engineServiceName: string, table: string | undefined) {
  const byKind = (match: (metric: MemoryMetric) => boolean) =>
    Math.round(metrics.filter(match).reduce((sum, metric) => sum + metric.memory.workingSetSize, 0) / MB)
  const engines = metrics.filter((metric) => metric.type === "Utility" && metric.name?.startsWith(engineServiceName))
  const sample: Record<string, number> = {
    mainMb: byKind((metric) => metric.type === "Browser"),
    rendererMb: byKind((metric) => metric.type === "Tab"),
    gpuMb: byKind((metric) => metric.type === "GPU"),
    engineMb: byKind((metric) => engines.includes(metric)),
    otherMb: byKind((metric) => !["Browser", "Tab", "GPU"].includes(metric.type) && !engines.includes(metric)),
  }
  if (table === undefined) return sample
  const rows = parseProcessTable(table)
  const children = new Map<number, typeof rows>()
  for (const row of rows) children.set(row.ppid, [...(children.get(row.ppid) ?? []), row])
  const started: typeof rows = []
  const queue = engines.map((metric) => metric.pid)
  while (queue.length) for (const child of children.get(queue.shift()!) ?? []) started.push(child), queue.push(child.pid)
  sample.engineChildren = started.length
  sample.engineChildrenMb = Math.round(started.reduce((sum, row) => sum + row.rss, 0) / MB)
  return sample
}

export function startMemorySampler(input: {
  metrics: () => ReadonlyArray<MemoryMetric>
  engineServiceName: string
  mark: (name: string, extra: Record<string, unknown>) => void
  processTable?: () => Promise<string>
  every?: (ms: number, run: () => void) => () => void
}) {
  const table =
    input.processTable ??
    (() =>
      new Promise<string>((resolve, reject) =>
        execFile("ps", ["-A", "-o", "pid=,ppid=,rss="], { maxBuffer: 8 * 1024 * 1024 }, (error, stdout) => (error ? reject(error) : resolve(stdout))),
      ))
  const sample = async () => {
    const metrics = input.metrics()
    const rows = process.platform === "win32" ? undefined : await table().catch(() => undefined)
    input.mark("main.memory.sample", memorySample(metrics, input.engineServiceName, rows))
  }
  const every =
    input.every ??
    ((ms, run) => {
      const timer = setInterval(run, ms)
      timer.unref?.()
      return () => clearInterval(timer)
    })
  return every(60_000, () => void sample().catch(() => {}))
}
