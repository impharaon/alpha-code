import { spawn } from "node:child_process"
import { randomUUID } from "node:crypto"
import { mkdir, rm, stat } from "node:fs/promises"
import { fileURLToPath } from "node:url"
import { cachePath, digest } from "./cache"
import { runComponent } from "./process"
import { mediaInfo, sourceFile, verifySourceFile, type Source } from "./source"
import { fail, type PreparedComponent, type VideoRuntime } from "./runtime"
import type { TranscriptSegment } from "../../../ext/host/video-mcp/contracts"

export const SAMPLE_RATE = 16000
export type SpeechSpan = { start: number; end: number }
export type SpeakerSpan = { startMs: number; endMs: number; speaker: number }
export type TimedText = { text: string; startMs: number; endMs: number; language: string }

/** VAD chooses cuts, never the sample domain to recognize. */
export function coverAudio(samples: number, speech: readonly SpeechSpan[]) {
  const cuts = speech
    .slice(1)
    .map((span, index) => Math.round((speech[index]!.end + span.start) / 2))
    .filter((value) => value > 0 && value < samples)
  const chunks: [number, number][] = []
  let start = 0
  while (start < samples) {
    const maximum = Math.min(samples, start + 30 * SAMPLE_RATE)
    const target = Math.min(samples, start + 20 * SAMPLE_RATE)
    const candidates = cuts.filter((cut) => cut > start && cut <= maximum)
    const end =
      maximum === samples
        ? samples
        : candidates.reduce((best, cut) => (Math.abs(cut - target) < Math.abs(best - target) ? cut : best), maximum)
    chunks.push([start, end])
    start = end
  }
  return chunks
}

export function speakerAt(startMs: number, endMs: number, spans: readonly SpeakerSpan[]) {
  const active = spans.filter((span) => span.endMs > startMs && span.startMs < endMs)
  if (
    active.some((left, index) =>
      active
        .slice(index + 1)
        .some(
          (right) =>
            right.speaker !== left.speaker &&
            Math.max(startMs, left.startMs, right.startMs) < Math.min(endMs, left.endMs, right.endMs),
        ),
    )
  )
    return null
  const totals = new Map<number, number>()
  for (const span of active)
    totals.set(
      span.speaker,
      (totals.get(span.speaker) ?? 0) + Math.max(0, Math.min(endMs, span.endMs) - Math.max(startMs, span.startMs)),
    )
  const overlap = [...totals]
    .map(([speaker, amount]) => ({ speaker, amount }))
    .sort((left, right) => right.amount - left.amount)
  if (!overlap.length || overlap[1]?.amount === overlap[0]!.amount) return null
  return overlap[0]!.speaker
}

export function composeSegments(
  parts: readonly TimedText[],
  speakers: readonly SpeakerSpan[],
  sourceId: string,
): TranscriptSegment[] {
  const groups: (Omit<TranscriptSegment, "speaker"> & { rawSpeaker: number | null })[] = []
  for (const part of parts) {
    const endMs = spokenEnd(part, speakers)
    const rawSpeaker = speakerAt(part.startMs, endMs, speakers)
    const previous = groups.at(-1)
    if (previous && /^[\s\p{P}\p{S}]+$/u.test(part.text)) {
      previous.text += part.text
      continue
    }
    if (
      previous &&
      previous.rawSpeaker === rawSpeaker &&
      previous.language === part.language &&
      !/[。！？.!?]\s*$/.test(previous.text) &&
      part.startMs - previous.endMs < 1500
    ) {
      previous.text += part.text
      previous.endMs = Math.max(previous.endMs, endMs)
      continue
    }
    groups.push({ id: digest(`${sourceId}:${part.startMs}:${groups.length}`), ...part, endMs, rawSpeaker })
  }
  const trimmed = groups
    .map((segment) => ({ ...segment, text: segment.text.trim() }))
    .filter((segment) => segment.text.length > 0)
  // Labels follow who is first heard in the transcript, so a cluster that owns no words never takes a number.
  const order = [...new Set(trimmed.flatMap((segment) => (segment.rawSpeaker === null ? [] : [segment.rawSpeaker])))]
  return trimmed.map(({ rawSpeaker, ...segment }) => ({
    ...segment,
    speaker: rawSpeaker === null ? null : `speaker-${order.indexOf(rawSpeaker) + 1}`,
  }))
}

/** A token's end is only the next token's start, so it can run into the next person's turn; the diarized turn
 * that contains the token's start bounds it when another speaker follows. */
function spokenEnd(part: TimedText, speakers: readonly SpeakerSpan[]) {
  const cover = speakers.filter((span) => span.startMs <= part.startMs && part.startMs < span.endMs)
  if (!cover.length || new Set(cover.map((span) => span.speaker)).size !== 1) return part.endMs
  const coverEnd = Math.max(...cover.map((span) => span.endMs))
  const crosses =
    part.endMs > coverEnd &&
    speakers.some((span) => span.speaker !== cover[0]!.speaker && span.startMs < part.endMs && span.endMs > coverEnd)
  return crosses ? coverEnd : part.endMs
}

/** Align visible text to actual token starts. Inserted punctuation follows its
 * neighboring token; no character-count interpolation creates timestamps. */
export function timedText(
  text: string,
  tokens: readonly string[],
  starts: readonly number[],
  endMs: number,
  language: string,
): TimedText[] {
  if (!text.trim()) return []
  if (
    !tokens.length ||
    tokens.length !== starts.length ||
    starts.some((value, index) => !Number.isFinite(value) || value < 0 || (index > 0 && value < starts[index - 1]!))
  )
    fail("processing_failed", "The recognizer did not provide valid token timestamps.")
  const characters = [...text]
  const observed = tokens.flatMap((token, index) =>
    [...token.replace(/<\|[^>]*\|>/g, "").replaceAll("▁", " ")].map((character) => ({ character, index })),
  )
  const rows = Array.from({ length: characters.length + 1 }, () => new Uint32Array(observed.length + 1))
  for (let i = characters.length - 1; i >= 0; i--)
    for (let j = observed.length - 1; j >= 0; j--)
      rows[i]![j] =
        characters[i] === observed[j]!.character
          ? rows[i + 1]![j + 1]! + 1
          : Math.max(rows[i + 1]![j]!, rows[i]![j + 1]!)
  const aligned = new Map<number, number>()
  let i = 0
  let j = 0
  while (i < characters.length && j < observed.length) {
    if (characters[i] === observed[j]!.character) {
      aligned.set(i, observed[j]!.index)
      i++
      j++
      continue
    }
    if (rows[i + 1]![j]! >= rows[i]![j + 1]!) {
      i++
      continue
    }
    j++
  }
  let token = aligned.values().next().value ?? 0
  const result: TimedText[] = []
  for (let index = 0; index < characters.length; index++) {
    token = aligned.get(index) ?? token
    const startMs = starts[token]!
    const next = starts[token + 1] ?? endMs
    const previous = result.at(-1)
    if (previous?.startMs === startMs) {
      previous.text += characters[index]
      continue
    }
    result.push({ text: characters[index]!, startMs, endMs: Math.max(startMs, Math.min(endMs, next)), language })
  }
  return result
}

export async function decodeAudio(source: Source, runtime: VideoRuntime) {
  const info = await mediaInfo(source, runtime)
  const ffmpeg = await runtime.component("ffmpeg")
  const input = await sourceFile(source)
  const directory = cachePath(runtime, "audio", source.sourceId)
  await mkdir(directory, { recursive: true })
  const file = `${directory}/${randomUUID()}.f32`
  try {
    await runComponent(
      ffmpeg.path,
      [
        "-nostdin",
        "-v",
        "error",
        "-i",
        input,
        "-map",
        "0:a:0",
        "-vn",
        "-ac",
        "1",
        "-ar",
        String(SAMPLE_RATE),
        "-f",
        "f32le",
        "pipe:1",
      ],
      runtime,
      file,
    )
    await verifySourceFile(source, input)
    await runtime.progress({ phase: "decoding", completed: info.durationMs, total: info.durationMs, unit: "ms" })
    return { file, samples: (await stat(file)).size / 4, offsetMs: info.audioStartMs }
  } catch (error) {
    await rm(file, { force: true })
    throw error
  }
}

export async function recognizeAudio(
  source: Source,
  audio: Awaited<ReturnType<typeof decodeAudio>>,
  runtime: VideoRuntime,
  recovery: {
    chunks: { key: string; parts: TimedText[]; assets: string[] }[]
    speakers?: SpeakerSpan[]
    save: (kind: "chunk" | "speakers", value: unknown) => Promise<void>
  },
) {
  const names = [
    "sensevoice",
    "sensevoice-tokens",
    "vad",
    "lid-encoder",
    "lid-decoder",
    "diarization-segmentation",
    "speaker-embedding",
  ] as const
  const components = Object.fromEntries(
    await Promise.all(names.map(async (name) => [name, await runtime.component(name)])),
  ) as Record<(typeof names)[number], PreparedComponent>
  runtime.signal.throwIfAborted()
  // A separate process, not a worker thread: terminating a thread while sherpa's native diarization runs on its
  // own ONNX thread aborts the whole server. The bundle ships speech-worker.js; source runs use the .ts file.
  const workerFile = fileURLToPath(
    new URL(import.meta.url.endsWith(".ts") ? "./speech-worker.ts" : "./speech-worker.js", import.meta.url),
  )
  const child = spawn(process.execPath, [workerFile, "--speech-worker"], {
    stdio: ["ignore", "ignore", "pipe", "ipc"],
    windowsHide: true,
  })
  const ended = Promise.withResolvers<{ code: number | null; signal: NodeJS.Signals | null }>()
  child.once("close", (code, signal) => ended.resolve({ code, signal }))
  const closed = ended.promise
  let stderr = ""
  // stderr is null when the process could not be created at all.
  child.stderr?.on("data", (data: Buffer) => (stderr = (stderr + data.toString("utf8")).slice(-2000)))
  let settled = false
  // A reply that completes after the worker was killed or went away is dropped; a send error is never thrown.
  const send = (message: unknown) => {
    if (!settled && child.connected) child.send(message as Parameters<typeof child.send>[0], () => {})
  }
  return new Promise<{ segments: TranscriptSegment[]; assets: string[] }>((resolve, reject) => {
    // Every outcome waits for the process to be gone, so its handle on audio.file is closed before the caller removes it.
    const settle = (outcome: () => void) => {
      if (settled) return
      settled = true
      runtime.signal.removeEventListener("abort", cancel)
      child.kill("SIGKILL")
      void closed.then(outcome)
    }
    const cancel = () => settle(() => reject(new DOMException("Media processing cancelled", "AbortError")))
    runtime.signal.addEventListener("abort", cancel, { once: true })
    // Persistent: a later IPC error must not become an unhandled "error" event in the resident service.
    child.on("error", (error) => {
      // A process that was never created may never emit "close".
      if (child.pid === undefined) ended.resolve({ code: null, signal: null })
      settle(() => reject(error))
    })
    void closed.then((exit) =>
      settle(() => reject(new Error(`Speech worker exited ${exit.code ?? exit.signal}${stderr ? `: ${stderr.trim()}` : ""}`))),
    )
    child.on("message", async (message: { kind: string; value?: unknown }) => {
      try {
        runtime.signal.throwIfAborted()
        if (message.kind === "chunk" || message.kind === "speakers") {
          await recovery.save(message.kind, message.value)
          send({ kind: "saved" })
        }
        if (message.kind === "progress")
          await runtime.progress(message.value as Parameters<VideoRuntime["progress"]>[0])
        if (message.kind === "whisper") send({ kind: "whisper", value: await runtime.component("whisper") })
        if (message.kind === "result") settle(() => resolve(message.value as { segments: TranscriptSegment[]; assets: string[] }))
        if (message.kind === "error") settle(() => reject(new Error(String(message.value))))
      } catch (error) {
        settle(() => reject(error))
      }
    })
    send({
      kind: "init",
      value: {
        sourceId: source.sourceId,
        audio,
        components,
        platform: runtime.platform,
        chunks: recovery.chunks,
        speakers: recovery.speakers,
      },
    })
  })
}
