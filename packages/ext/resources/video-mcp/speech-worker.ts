import { createRequire } from "node:module"
import { open } from "node:fs/promises"
import { availableParallelism } from "node:os"
import { composeSegments, coverAudio, SAMPLE_RATE, timedText, type TimedText, type SpeakerSpan } from "./audio"
import type { PreparedComponent } from "./runtime"

// Narrow types describe the actual sherpa 2.0.3 JS surface (non-streaming-asr.js, spoken-language-identification.js,
// non-streaming-speaker-diarization.js, speaker-identification.js and addon.js).
type Stream = { acceptWaveform: (input: { samples: Float32Array; sampleRate: number }) => void }
type NativeRecognizer = {
  createStream: () => Stream
  decode: (stream: Stream) => void
  getResult: (stream: Stream) => { text: string; lang: string; tokens: string[]; timestamps: number[] }
}
type NativeVad = {
  acceptWaveform: (samples: Float32Array) => void
  flush: () => void
  isEmpty: () => boolean
  front: (copy: boolean) => { start: number; samples: Float32Array }
  pop: () => void
}
type DiarizedSpan = { start: number; end: number; speaker: number }
type EmbeddingStream = Stream & { inputFinished: () => void }
type Sherpa = {
  OfflineRecognizer: new (config: unknown) => NativeRecognizer
  Vad: new (config: unknown, seconds: number) => NativeVad
  SpokenLanguageIdentification: new (config: unknown) => {
    createStream: () => Stream
    compute: (stream: Stream) => string
  }
  OfflineSpeakerDiarization: new (config: unknown) => {
    handle: unknown
    process: (samples: Float32Array) => DiarizedSpan[]
  }
  SpeakerEmbeddingExtractor: new (config: unknown) => {
    createStream: () => EmbeddingStream
    isReady: (stream: EmbeddingStream) => boolean
    compute: (stream: EmbeddingStream) => Float32Array
  }
}
type DiarizationAddon = {
  offlineSpeakerDiarizationProcessAsync?: (
    handle: unknown,
    samples: Float32Array,
    progress: (processed: number, total: number) => number,
  ) => Promise<DiarizedSpan[]>
}
type Whisper = {
  initWhisper: (config: {
    filePath: string
    useGpu: boolean
  }) => Promise<{
    transcribeData: (
      data: ArrayBuffer,
      options: { language: string; translate: boolean; temperature: number; maxThreads: number },
    ) => { promise: Promise<{ segments: { t0: number; t1: number; text: string }[] }> }
    release: () => Promise<void>
  }>
}
type WorkerInput = {
  sourceId: string
  audio: { file: string; samples: number; offsetMs: number }
  components: Record<string, PreparedComponent>
  platform: string
  chunks: { key: string; parts: TimedText[]; assets: string[] }[]
  speakers?: SpeakerSpan[]
}
/** One diarized cluster's clean (single-speaker) duration and its unit-length voice embeddings. */
export type SpeakerVoice = { speaker: number; cleanMs: number; embeddings: { vector: Float32Array; weight: number }[] }

/** Merge threshold of the two-stage speaker clustering, frozen on the speaker calibration recordings (#2023). */
const MERGE_THRESHOLD = 0.175
/** Looser distance within which a below-support cluster still joins its nearest dominant speaker. */
const SUPPORT_THRESHOLD = 0.55

/** The PCM cache is ours; bounded reads avoid readFile's whole-Buffer size limit. */
export async function readAudioSamples(file:string,count:number){
  const samples=new Float32Array(count)
  const handle=await open(file,"r")
  try{
    let offset=0
    while(offset < samples.byteLength){
      const block=Buffer.from(samples.buffer,offset,Math.min(65536,samples.byteLength-offset))
      const {bytesRead}=await handle.read(block,0,block.byteLength,offset)
      if(!bytesRead)throw new Error("The decoded audio cache is incomplete")
      offset+=bytesRead
    }
    return samples
  }finally{await handle.close()}
}

/** Design §4.3: every covered window is still recognized (no VAD-only path). A window whose recorded samples
 * `[start,end)` are all exactly zero is digital silence, so nothing said there can be in the transcript: what the
 * recognizer returned for it is dropped. Any non-zero sample, however weak, keeps the text unchanged; the zero
 * padding added after `end` for a short window is never part of this decision. */
export function heardParts(samples: Float32Array, start: number, end: number, recognized: TimedText[]): TimedText[] {
  for (let index = start; index < end; index++) if (samples[index] !== 0) return recognized
  return []
}

export function chunkLanguage(speech: readonly {start:number;end:number}[], start:number,end:number, identify:()=>string): string | undefined {
  return speech.some(span=>span.end > start && span.start < end) ? identify() : undefined
}

/** Groups diarized clusters into speakers with the channel-invariant distance: each cluster's own Empirical-Bayes
 * cohesion against the cross-cluster similarity, with an upper confidence bound, so a recording-wide channel bias that
 * raises every cosine alike neither merges different people nor splits one person.
 * 1. Clusters under 3 s first merge among themselves (one person's short turns between digital silences).
 * 2. Clusters with at least 3 s of clean speech merge agglomeratively within the frozen threshold.
 * 3. Speakers below the minimum support join their nearest dominant speaker within the looser support threshold;
 *    otherwise a >= 3 s cluster stays its own speaker and shorter cross-talk is left unattributed.
 * Where an unattributed or different speaker overlaps a span, that stretch is removed, so words spoken there get no
 * speaker (design §4.3: overlap stays unknown). */
export function clusterSpeakers(spans: readonly SpeakerSpan[], voices: readonly SpeakerVoice[]): SpeakerSpan[] {
  if (!spans.length || voices.length <= 1) return [...spans]
  const nodes = voices.map((voice) => {
    const embeddings = voice.embeddings.filter(
      (embedding) => embedding.weight > 0 && embedding.vector.every((value) => Number.isFinite(value)),
    )
    const sum = new Float32Array(embeddings[0]?.vector.length ?? 0)
    for (const embedding of embeddings)
      for (let index = 0; index < sum.length; index++) sum[index]! += embedding.weight * embedding.vector[index]!
    return {
      members: [voice.speaker],
      cleanMs: voice.cleanMs,
      w1: embeddings.reduce((total, embedding) => total + embedding.weight, 0),
      w2: embeddings.reduce((total, embedding) => total + embedding.weight * embedding.weight, 0),
      sum,
      unit: embeddings.length ? unit(sum) : undefined,
    }
  })
  const totalCleanMs = voices.reduce((total, voice) => total + voice.cleanMs, 0)
  const cohesive = nodes.filter((node) => node.w1 * node.w1 - node.w2 > 0.5)
  const pairs = cohesive.reduce((total, node) => total + node.w1 * node.w1 - node.w2, 0)
  // Prior within-speaker similarity of this recording: recording-wide channel bias raises every cosine alike.
  const prior =
    pairs > 0
      ? Math.min(
          0.75,
          Math.max(0.25, cohesive.reduce((total, node) => total + Math.max(0, dot(node.sum, node.sum) - node.w2), 0) / pairs),
        )
      : 0.45
  const embedded = nodes.flatMap((node) => (node.unit ? [{ ...node, unit: node.unit }] : []))
  // No voice could be measured: nobody is attributed rather than numbering diarization clusters as people.
  if (!embedded.length) return []
  type Cluster = (typeof embedded)[number]
  const cohesion = (node: Cluster) =>
    (Math.max(0, dot(node.sum, node.sum) - node.w2) + 2 * prior) / (Math.max(0, node.w1 * node.w1 - node.w2) + 2)
  const distance = (left: Cluster, right: Cluster) => {
    const leftCohesion = cohesion(left)
    const rightCohesion = cohesion(right)
    const within = 0.5 * (leftCohesion + rightCohesion)
    const across = dot(left.sum, right.sum) / (left.w1 * right.w1)
    const leftSquare = leftCohesion + (1 - leftCohesion) / Math.max(0.5, left.w1)
    const rightSquare = rightCohesion + (1 - rightCohesion) / Math.max(0.5, right.w1)
    const bound = 0.05 * Math.sqrt(Math.max(0, leftSquare * rightSquare - leftCohesion * rightCohesion))
    return (within - across + bound) / Math.max(0.05, 1 - within)
  }
  const agglomerate = (initial: Cluster[]) => {
    const clusters = [...initial]
    while (clusters.length > 1) {
      const best = clusters
        .flatMap((left, i) => clusters.slice(i + 1).map((right, offset) => ({ i, j: i + 1 + offset, value: distance(left, right) })))
        .reduce((winner, pair) => (pair.value < winner.value ? pair : winner))
      // NaN never merges.
      if (!(best.value <= MERGE_THRESHOLD)) break
      const left = clusters[best.i]!
      const right = clusters[best.j]!
      const sum = left.sum.map((value, index) => value + right.sum[index]!)
      clusters[best.i] = {
        members: [...left.members, ...right.members],
        cleanMs: left.cleanMs + right.cleanMs,
        w1: left.w1 + right.w1,
        w2: left.w2 + right.w2,
        sum,
        unit: unit(sum),
      }
      clusters.splice(best.j, 1)
    }
    return clusters
  }
  const coalesced = [
    ...embedded.filter((node) => node.cleanMs >= 3000),
    ...agglomerate(embedded.filter((node) => node.cleanMs < 3000)),
  ]
  const hasMajor = coalesced.some((node) => node.cleanMs >= 3000)
  const clusters = agglomerate(hasMajor ? coalesced.filter((node) => node.cleanMs >= 3000) : coalesced)
  const minor = hasMajor ? coalesced.filter((node) => node.cleanMs < 3000) : []
  const minimumMs = Math.min(10000, 0.05 * totalCleanMs)
  const hasDominant = clusters.some((cluster) => cluster.cleanMs >= minimumMs)
  const dominant = hasDominant ? clusters.filter((cluster) => cluster.cleanMs >= minimumMs) : clusters
  const supported = hasDominant ? clusters.filter((cluster) => cluster.cleanMs < minimumMs) : []
  const mapping = new Map(dominant.flatMap((cluster, index) => cluster.members.map((member) => [member, index] as const)))
  const nearest = (candidate: Cluster) =>
    dominant
      .map((cluster, index) => ({ index, distance: distance(candidate, cluster) }))
      .reduce((winner, other) => (other.distance < winner.distance ? other : winner))
  let independent = dominant.length
  for (const cluster of supported) {
    const match = nearest(cluster)
    const target = match.distance <= SUPPORT_THRESHOLD ? match.index : independent++
    for (const member of cluster.members) mapping.set(member, target)
  }
  for (const cluster of minor) {
    const match = nearest(cluster)
    if (match.distance <= SUPPORT_THRESHOLD) for (const member of cluster.members) mapping.set(member, match.index)
  }
  const conflicts = spans.flatMap((left, index) =>
    spans.slice(index + 1).flatMap((right) => {
      const startMs = Math.max(left.startMs, right.startMs)
      const endMs = Math.min(left.endMs, right.endMs)
      const conflicting = left.speaker !== right.speaker && mapping.get(left.speaker) !== mapping.get(right.speaker)
      return conflicting && endMs > startMs ? [[startMs, endMs] as const] : []
    }),
  )
  return spans.flatMap((span) => {
    const speaker = mapping.get(span.speaker)
    if (speaker === undefined) return []
    return conflicts
      .reduce<[number, number][]>(
        (kept, [startMs, endMs]) =>
          kept.flatMap(([start, end]) =>
            endMs <= start || startMs >= end
              ? [[start, end]]
              : ([[start, Math.min(end, startMs)], [Math.max(start, endMs), end]] as [number, number][]).filter(
                  (piece) => piece[1] > piece[0],
                ),
          ),
        [[span.startMs, span.endMs]],
      )
      .map(([startMs, endMs]) => ({ startMs, endMs, speaker }))
  })
}

async function recognize(input: WorkerInput) {
  const component = (name: string) => input.components[name]!.path
  const require = createRequire(import.meta.url)
  const sherpa = require("sherpa-onnx-node") as Sherpa
  const numThreads = Math.min(8, Math.max(4, availableParallelism() - 2))
  const samples = await readAudioSamples(input.audio.file, input.audio.samples)
  const totalMs = Math.round((samples.length / SAMPLE_RATE) * 1000)
  const progress = (phase: "diarizing" | "transcribing", completed: number) =>
    process.send!({
      kind: "progress",
      value: { phase, completed: Math.min(totalMs, Math.max(0, Math.round(completed))), total: totalMs, unit: "ms" },
    })
  const speakers = input.speakers ?? (await diarize())
  progress("transcribing", 0)
  const vad = new sherpa.Vad(
    {
      sileroVad: {
        model: component("vad"),
        threshold: 0.3,
        minSilenceDuration: 0.5,
        minSpeechDuration: 0.25,
        maxSpeechDuration: 15,
        windowSize: 512,
      },
      sampleRate: SAMPLE_RATE,
      numThreads: 1,
    },
    60,
  )
  const speech: { start: number; end: number }[] = []
  const drain = () => {
    while (!vad.isEmpty()) {
      const span = vad.front(false)
      speech.push({ start: span.start, end: span.start + span.samples.length })
      vad.pop()
    }
  }
  const remainder = new Float32Array(512)
  for (let start = 0; start < samples.length; start += 512) {
    const window = samples.subarray(start, start + 512)
    if (window.length < 512) remainder.set(window)
    vad.acceptWaveform(window.length === 512 ? window : remainder)
    drain()
  }
  vad.flush()
  drain()
  const recognizer = new sherpa.OfflineRecognizer({
    featConfig: { sampleRate: SAMPLE_RATE, featureDim: 80 },
    modelConfig: {
      senseVoice: { model: component("sensevoice"), language: "", useInverseTextNormalization: 1 },
      tokens: component("sensevoice-tokens"),
      numThreads,
      provider: "cpu",
    },
  })
  const lid = new sherpa.SpokenLanguageIdentification({
    whisper: { encoder: component("lid-encoder"), decoder: component("lid-decoder") },
    numThreads,
    provider: "cpu",
  })
  const parts: TimedText[] = []
  const assets = Object.values(input.components).map((entry) => entry.digest)
  let whisper: Awaited<ReturnType<Whisper["initWhisper"]>> | undefined
  try {
    for (const [start, end] of coverAudio(samples.length, speech)) {
      const existing = input.chunks.find((chunk) => chunk.key === `${start}-${end}`)
      if (existing) {
        parts.push(...existing.parts)
        assets.push(...existing.assets)
        progress("transcribing", (end / SAMPLE_RATE) * 1000)
        continue
      }
      let recognized: TimedText[]
      const block = new Float32Array(Math.max(1600, end - start))
      block.set(samples.subarray(start, end))
      const language = chunkLanguage(speech,start,end,() => {
        const stream = lid.createStream()
        stream.acceptWaveform({samples:block,sampleRate:SAMPLE_RATE})
        try {
          const code = new Intl.Locale(lid.compute(stream).replaceAll("_", "-")).baseName
          if (code !== "und") return code
        } catch {
          /* Retry the same covered audio after collecting the actual local diagnostic. */
        }
        const diagnostic = recognizer.createStream()
        diagnostic.acceptWaveform({ samples: block, sampleRate: SAMPLE_RATE })
        recognizer.decode(diagnostic)
        const detected = recognizer.getResult(diagnostic).lang
        const retry = lid.createStream()
        retry.acceptWaveform({ samples: block, sampleRate: SAMPLE_RATE })
        const code = new Intl.Locale(lid.compute(retry).replaceAll("_", "-")).baseName
        if (code === "und") throw new Error(`Local language identification failed (SenseVoice language: ${detected})`)
        return code
      })
      const offset = Math.round((start / SAMPLE_RATE) * 1000) + input.audio.offsetMs
      const tail = Math.round((end / SAMPLE_RATE) * 1000) + input.audio.offsetMs
      if (!language || ["zh", "en", "ja", "ko", "yue"].includes(language.split("-")[0]!)) {
        const speechStream = recognizer.createStream()
        speechStream.acceptWaveform({ samples: block, sampleRate: SAMPLE_RATE })
        recognizer.decode(speechStream)
        const result = recognizer.getResult(speechStream)
        recognized = timedText(
          result.text,
          result.tokens,
          result.timestamps.map((time) => Math.min(tail, Math.max(0, offset + Math.round(time * 1000)))),
          tail,
          language ?? (result.lang || "und"),
        ).filter((part) => part.endMs > part.startMs)
      } else {
        if (!whisper) {
          const model = await new Promise<PreparedComponent>((resolve) => {
            process.once("message", (message: { value: PreparedComponent }) => resolve(message.value))
            process.send!({ kind: "whisper" })
          })
          assets.push(model.digest)
          whisper = await (require("@fugood/whisper.node") as Whisper).initWhisper({
            filePath: model.path,
            useGpu: input.platform === "darwin-arm64",
          })
        }
        const pcm = Buffer.alloc(block.length * 2)
        block.forEach((value, index) =>
          pcm.writeInt16LE(Math.max(-32768, Math.min(32767, Math.round(value * 32767))), index * 2),
        )
        const result = await whisper.transcribeData(pcm.buffer.slice(pcm.byteOffset, pcm.byteOffset + pcm.byteLength), {
          language,
          translate: false,
          temperature: 0,
          maxThreads: numThreads,
        }).promise
        recognized = result.segments
          .map((segment) => ({
            text: segment.text,
            startMs: Math.min(tail, Math.max(0, offset + segment.t0)),
            endMs: Math.min(tail, offset + segment.t1),
            language,
          }))
          .filter((part) => part.endMs > part.startMs)
      }
      const heard = heardParts(samples, start, end, recognized)
      parts.push(...heard)
      await save("chunk", { key: `${start}-${end}`, parts: heard, assets: [...new Set(assets)] })
      progress("transcribing", (end / SAMPLE_RATE) * 1000)
    }
  } finally {
    await whisper?.release()
  }
  process.send!({
    kind: "result",
    value: { segments: composeSegments(parts, speakers, input.sourceId), assets },
  })

  /** Diarization runs first and reports real progress from the native segmentation callback. Digital-silence runs
   * never reach pyannote, so a silent track loads no diarization model. */
  async function diarize() {
    progress("diarizing", 0)
    const regions = nonZeroRegions(samples)
    const spans: SpeakerSpan[] = []
    if (regions.length) {
      const diarization = new sherpa.OfflineSpeakerDiarization({
        segmentation: { pyannote: { model: component("diarization-segmentation"), windowShiftRatio: 0.4 }, numThreads, provider: "cpu" },
        embedding: { model: component("speaker-embedding"), numThreads, provider: "cpu" },
        clustering: { numClusters: -1, threshold: 0.5 },
      })
      const addon = require("sherpa-onnx-node/addon.js") as DiarizationAddon
      const voiced = regions.reduce((total, [start, end]) => total + end - start, 0)
      let done = 0
      let lastReportAt = performance.now()
      for (const [start, end] of regions) {
        const region = samples.subarray(start, end)
        const raw =
          typeof addon?.offlineSpeakerDiarizationProcessAsync === "function"
            ? await addon.offlineSpeakerDiarizationProcessAsync(diarization.handle, region, (processed, total) => {
                if (performance.now() - lastReportAt < 400) return 0
                lastReportAt = performance.now()
                progress("diarizing", (totalMs * (done + (processed / Math.max(1, total)) * (end - start))) / voiced)
                return 0
              })
            : diarization.process(region)
        // Region-local cluster numbers become recording-wide cluster numbers before speaker clustering.
        const regionMs = Math.round((start / SAMPLE_RATE) * 1000) + input.audio.offsetMs
        const timed = raw
          .map((span) => ({ startMs: Math.round(span.start * 1000) + regionMs, endMs: Math.round(span.end * 1000) + regionMs, cluster: span.speaker }))
          .filter((span) => span.endMs > span.startMs)
        const base = new Set(spans.map((span) => span.speaker)).size
        const local = [...new Set(timed.map((span) => span.cluster))]
        spans.push(...timed.map((span) => ({ startMs: span.startMs, endMs: span.endMs, speaker: base + local.indexOf(span.cluster) })))
        done += end - start
      }
    }
    const clustered = new Set(spans.map((span) => span.speaker)).size > 1 ? clusterSpeakers(spans, voicesOf(spans)) : spans
    await save("speakers", clustered)
    progress("diarizing", totalMs)
    return clustered
  }

  /** Up to 24 clean (no other cluster overlapping) windows of about 2.5 s per cluster, embedded on their own. */
  function voicesOf(spans: readonly SpeakerSpan[]): SpeakerVoice[] {
    const extractor = new sherpa.SpeakerEmbeddingExtractor({ model: component("speaker-embedding"), numThreads, provider: "cpu" })
    const embed = (startMs: number, endMs: number) => {
      const start = Math.max(0, Math.round(((startMs - input.audio.offsetMs) / 1000) * SAMPLE_RATE))
      const end = Math.min(samples.length, Math.round(((endMs - input.audio.offsetMs) / 1000) * SAMPLE_RATE))
      if (end - start < Math.round(0.4 * SAMPLE_RATE)) return []
      const stream = extractor.createStream()
      stream.acceptWaveform({ samples: samples.subarray(start, end), sampleRate: SAMPLE_RATE })
      stream.inputFinished()
      if (!extractor.isReady(stream)) return []
      return [{ vector: unit(Float32Array.from(extractor.compute(stream))), weight: Math.min(1, (endMs - startMs) / 2500) }]
    }
    return [...new Set(spans.map((span) => span.speaker))].map((speaker) => {
      const pieces = spans
        .filter((span) => span.speaker === speaker)
        .flatMap((span) =>
          spans
            .filter((other) => other.speaker !== speaker)
            .reduce<[number, number][]>(
              (kept, other) =>
                kept.flatMap(([start, end]) =>
                  other.endMs <= start || other.startMs >= end
                    ? [[start, end]]
                    : ([[start, Math.min(end, other.startMs)], [Math.max(start, other.endMs), end]] as [number, number][]).filter(
                        (piece) => piece[1] - piece[0] > 0,
                      ),
                ),
              [[span.startMs, span.endMs]],
            ),
        )
      const long = pieces.filter((piece) => piece[1] - piece[0] >= 800)
      const windows = (long.length ? long : pieces.filter((piece) => piece[1] - piece[0] >= 400)).flatMap(([start, end]) => {
        const length = end - start
        if (length <= 3200) return [[start, end] as const]
        const count = Math.floor(length / 2500)
        const step = (length - 2500) / Math.max(1, count - 1)
        return Array.from({ length: count }, (_, index) => {
          const from = Math.round(start + (count === 1 ? (length - 2500) / 2 : index * step))
          return [from, from + 2500] as const
        })
      })
      const selected =
        windows.length <= 24
          ? windows
          : Array.from({ length: 24 }, (_, index) => windows[Math.floor((index * windows.length) / 24)]!)
      return {
        speaker,
        cleanMs: pieces.reduce((total, piece) => total + piece[1] - piece[0], 0),
        embeddings: selected.flatMap(([start, end]) => embed(start, end)),
      }
    })
  }
}

/** Runs of at least 2 s of exact digital zero split the track; each kept region retains 0.25 s of padding on both
 * sides, so any non-zero sample, however weak, stays in a region. */
export function nonZeroRegions(samples: Float32Array) {
  const minimumRun = 2 * SAMPLE_RATE
  const pad = Math.round(0.25 * SAMPLE_RATE)
  const regions: [number, number][] = []
  let index = 0
  while (index < samples.length) {
    while (index < samples.length && samples[index] === 0) index++
    if (index >= samples.length) break
    const start = index
    let last = index
    while (index < samples.length) {
      if (samples[index] !== 0) {
        last = index++
        continue
      }
      let zero = index
      while (zero < samples.length && samples[zero] === 0) zero++
      const silent = zero - index >= minimumRun || zero >= samples.length
      index = zero
      if (silent) break
      last = zero - 1
    }
    const region: [number, number] = [Math.max(0, start - pad), Math.min(samples.length, last + 1 + pad)]
    const previous = regions.at(-1)
    if (previous && region[0] <= previous[1]) previous[1] = Math.max(previous[1], region[1])
    if (!previous || region[0] > previous[1]) regions.push(region)
  }
  return regions
}

function unit(vector: Float32Array) {
  const length = Math.sqrt(dot(vector, vector)) || 1
  return vector.map((value) => value / length)
}

function dot(left: Float32Array, right: Float32Array) {
  let total = 0
  for (let index = 0; index < left.length; index++) total += left[index]! * right[index]!
  return total
}

async function save(kind: "chunk" | "speakers", value: unknown) {
  await new Promise<void>((resolve) => {
    process.once("message", () => resolve())
    process.send!({ kind, value })
  })
}

if (process.argv.includes("--speech-worker")) {
  // The server owns this process; it must never outlive a server that went away without killing it.
  process.once("disconnect", () => process.exit(1))
  process.once("message", (message: { kind: "init"; value: WorkerInput }) =>
    void recognize(message.value).catch((error: unknown) =>
      process.send!({
        kind: "error",
        value: error instanceof Error ? error.message : "Speech recognition failed",
      }),
    ),
  )
}
