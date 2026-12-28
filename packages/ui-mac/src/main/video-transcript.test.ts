import { afterAll, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdtemp, readFile, rm, unlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { cachePath, publish } from "../../../ext/resources/video-mcp/cache"
import { transcriptOf, transcriptRecipe } from "../../../ext/resources/video-mcp/transcript"
import { sourceOf } from "../../../ext/resources/video-mcp/source"
import { fail, type VideoRuntime } from "../../../ext/resources/video-mcp/runtime"

const root = await mkdtemp(path.join(tmpdir(), "video-transcript-"))
afterAll(() => rm(root, { recursive: true, force: true }))
const runtime: VideoRuntime = { directory: root, cacheRoot: root, recipe: {speech:"verified-assets-recipe",frames:"verified-assets-recipe",media:"verified-assets-recipe"}, signal: new AbortController().signal, platform: "darwin-arm64", progress: () => {}, component: async () => fail("component_download_failed", "No models in cache projection test") }

test("cached complete transcript is projected by overlap without recognizing again or requiring the moved source", async () => {
  const source = await sourceOf({ kind: "path", path: path.join(import.meta.dir, "fixtures/video/speech-en.wav") }, runtime)
  // Internal published result, not an invented sherpa response or accuracy fixture.
  source.info = { durationMs: 10140, startMs: 0, audioStartMs: 0, videoStartMs: 0, streams: [{ kind: "audio", codec: "pcm_s16le" }] }
  const segments = [{ id: "one", startMs: 1000, endMs: 1900, text: "The Olympic gold medalist", language: "en", speaker: "speaker-1" }, { id: "two", startMs: 3000, endMs: 5000, text: "was due to swim", language: "en", speaker: null }]
  await publish(cachePath(runtime, "transcripts", source.sourceId, `${transcriptRecipe(source.info, runtime)}.json`), { segments, assets: [] })
  source.aliases = []
  expect(await transcriptOf(source, { startMs: 1800, endMs: 2500 }, runtime)).toEqual({ sourceId: source.sourceId, range: { startMs: 1800, endMs: 2500 }, segments: [segments[0]], cached: true })
  expect((await transcriptOf(source, undefined, runtime)).segments).toEqual(segments)
  await expect(transcriptOf(source, undefined, { ...runtime, recipe: {speech:"changed-assets-recipe",frames:"changed-assets-recipe",media:"changed-assets-recipe"} })).rejects.toThrow("no longer available")
})

test("worker routes speechless covered chunks through SenseVoice without calling LID",async()=>{
 const {chunkLanguage}=await import("../../../ext/resources/video-mcp/speech-worker")
 let calls=0
 const identify=()=>{calls++;return "fr"}
 expect(chunkLanguage([],0,16000,identify)).toBeUndefined()
 expect(chunkLanguage([{start:16000,end:17000}],0,16000,identify)).toBeUndefined()
 expect(calls).toBe(0)
 expect(chunkLanguage([{start:15999,end:17000}],0,16000,identify)).toBe("fr")
 expect(calls).toBe(1)
})


test("worker reads the complete PCM cache across bounded file reads",async()=>{
 const {readAudioSamples}=await import("../../../ext/resources/video-mcp/speech-worker")
 // Our own Float32 PCM cache format, with deterministic sample values across a read boundary.
 const samples=Float32Array.from({length:17000},(_,index)=>index/17000)
 const file=path.join(root,"cache.f32")
 await writeFile(file,new Uint8Array(samples.buffer))
 const {spyOn}=await import("bun:test")
 const fs=await import("node:fs/promises")
 // Exercise the same whole-Buffer API refusal without a capacity run or a multi-GiB allocation.
 const whole=spyOn(fs,"readFile").mockRejectedValue(Object.assign(new RangeError("File size is greater than 2 GiB"),{code:"ERR_FS_FILE_TOO_LARGE"}))
 try{const actual=await readAudioSamples(file,samples.length).catch(error=>error);expect(actual).toEqual(samples)}finally{whole.mockRestore()}
})

test("#2021 recognized text of a window whose recorded samples are all digital zero is dropped; any non-zero sample keeps it",async()=>{
 const {heardParts}=await import("../../../ext/resources/video-mcp/speech-worker")
 // speech-en.wav is already the decoded PCM format (f32le, 16 kHz, mono; FLEURS en_us/dev 1626, fixtures/video/provenance.json).
 // Its first 173 samples are exact zeros, the 174th is 2^-24 and the whole sentence peaks at 0.0059: a real silent lead-in
 // followed by a weak recording. The phantom is what 0.3.9 returned for each silent half-minute of the alpha-work#233
 // search sample, whose silent stretches decode to exact zeros as well.
 const wav=await readFile(path.join(import.meta.dir,"fixtures/video/speech-en.wav"))
 const data=wav.indexOf("data")
 const samples=new Float32Array(wav.buffer.slice(wav.byteOffset+data+8,wav.byteOffset+data+8+wav.readUInt32LE(data+4)))
 const phantom=[{text:"我.",startMs:360,endMs:29940,language:"<|en|>"}]
 // A short window like this is zero-padded up to the recognizer's minimum; only the 173 recorded samples decide.
 expect(heardParts(samples,0,173,phantom)).toEqual([])
 // One recorded sample at 2^-24 keeps whatever the recognizer said: no level threshold, no text filter.
 expect(heardParts(samples,0,174,phantom)).toEqual(phantom)
 const speech=[{text:"The Olympic gold medalist",startMs:1000,endMs:1900,language:"en"}]
 expect(heardParts(samples,0,samples.length,speech)).toEqual(speech)
})

// Synthetic voice embeddings for the pure clustering math: `bias` is a recording-wide channel component shared by every
// window, `axis` the speaker's own direction, and a small deterministic per-window jitter.
function voice(speaker:number,cleanMs:number,axis:number,{bias=0,windows=12,seed=speaker+1}={}){
 let state=seed*7919
 const jitter=()=>((state=(state*1103515245+12345)%2147483648)/2147483648-0.5)*0.2
 return {speaker,cleanMs,embeddings:Array.from({length:windows},()=>{
  const vector=Float32Array.from({length:16},(_,index)=>(index===axis?1:0)+(index===15?bias:0)+jitter())
  const length=Math.hypot(...vector)
  return {vector:vector.map(value=>value/length),weight:1}
 })}
}
const turns=(speakers:number[])=>speakers.map((speaker,index)=>({startMs:index*10000,endMs:index*10000+9000,speaker}))
const labels=(spans:{speaker:number}[])=>new Set(spans.map(span=>span.speaker)).size

test("speaker clustering merges one person's split clusters even under a strong channel bias",async()=>{
 const {clusterSpeakers}=await import("../../../ext/resources/video-mcp/speech-worker")
 const spans=turns([0,1,2,0,1,2])
 const merged=clusterSpeakers(spans,[voice(0,18000,0,{bias:2}),voice(1,18000,0,{bias:2,seed:9}),voice(2,18000,0,{bias:2,seed:17})])
 expect(merged.map(span=>span.speaker)).toEqual([0,0,0,0,0,0])
})

test("speaker clustering keeps two people apart when a common-mode bias makes their voices look alike",async()=>{
 const {clusterSpeakers}=await import("../../../ext/resources/video-mcp/speech-worker")
 const a=voice(0,30000,0,{bias:1.5}),b=voice(1,30000,1,{bias:1.5})
 // The raw cosine between the two people is high: a fixed cosine threshold would merge them.
 expect(a.embeddings[0]!.vector.reduce((sum,value,index)=>sum+value*b.embeddings[0]!.vector[index]!,0)).toBeGreaterThan(0.55)
 const spans=turns([0,1,0,1,0,1])
 expect(clusterSpeakers(spans,[a,b]).map(span=>span.speaker)).toEqual([0,1,0,1,0,1])
 expect(labels(clusterSpeakers(turns([0,1,2]),[voice(0,30000,0),voice(1,30000,0,{seed:5}),voice(2,1500,0,{seed:8,windows:1})]))).toBe(1)
})

test("a short distinct speaker of at least 3 s keeps its own label while shorter unrelated cross-talk gets none",async()=>{
 const {clusterSpeakers}=await import("../../../ext/resources/video-mcp/speech-worker")
 // Two people talk for 100 s each; a third (5 s) speaks once; 1 s of unrelated cross-talk and 1 s of person A's
 // back-channel were diarized as their own clusters.
 const spans=[...turns([0,1,0,1]),{startMs:40000,endMs:45000,speaker:2},{startMs:46000,endMs:47000,speaker:3},{startMs:48000,endMs:49000,speaker:4}]
 const result=clusterSpeakers(spans,[voice(0,100000,0),voice(1,100000,1),voice(2,5000,2,{windows:2}),voice(3,1000,3,{windows:1}),voice(4,1000,0,{windows:1,seed:11})])
 expect(result.map(span=>[span.startMs,span.speaker])).toEqual([[0,0],[10000,1],[20000,0],[30000,1],[40000,2],[48000,0]])
})

test("speech worker runs in its own process: progress and saves cross IPC, a silent track never reaches diarization and a worker failure rejects",async()=>{
 const {recognizeAudio}=await import("../../../ext/resources/video-mcp/audio")
 // Our own f32 PCM cache format: 3 s of exact digital zero. No model exists, so the first model the worker loads fails.
 const file=path.join(root,"silent.f32")
 await writeFile(file,new Uint8Array(new Float32Array(48000).buffer))
 const events:unknown[]=[]
 const saved:unknown[]=[]
 const models={...runtime,progress:(update:unknown)=>{events.push(update)},component:async(name:unknown)=>({path:path.join(root,`missing-${String(name)}`),digest:String(name)})}
 const source={sourceId:"silent"} as Parameters<typeof recognizeAudio>[0]
 await expect(recognizeAudio(source,{file,samples:48000,offsetMs:0},models,{chunks:[],save:async(kind,value)=>{saved.push([kind,value])}})).rejects.toThrow()
 expect(saved).toEqual([["speakers",[]]])
 expect(events).toEqual([{phase:"diarizing",completed:0,total:3000,unit:"ms"},{phase:"diarizing",completed:3000,total:3000,unit:"ms"},{phase:"transcribing",completed:0,total:3000,unit:"ms"}])
})

test("cancelling a transcript kills the speech worker process and settles only after it has exited",async()=>{
 const {recognizeAudio}=await import("../../../ext/resources/video-mcp/audio")
 const file=path.join(root,"tone.f32")
 await writeFile(file,new Uint8Array(Float32Array.from({length:48000},(_,index)=>Math.sin(index/10)*0.1).buffer))
 const controller=new AbortController()
 const models={...runtime,signal:controller.signal,progress:()=>controller.abort(),component:async(name:unknown)=>({path:path.join(root,`missing-${String(name)}`),digest:String(name)})}
 const source={sourceId:"tone"} as Parameters<typeof recognizeAudio>[0]
 const error=await recognizeAudio(source,{file,samples:48000,offsetMs:0},models,{chunks:[],save:async()=>{}}).catch((error:unknown)=>error)
 expect(error).toMatchObject({name:"AbortError"})
 // Settling waits for the worker's exit: the decoded audio can be removed at once (Windows refuses while a handle is
 // open) and no worker process of this test remains.
 await unlink(file)
 if(process.platform!=="win32")expect(workers().status).toBe(1)
})

// pgrep exits 0 when a child of this test still runs the worker, 1 when none does (2 would be a usage error).
const workers=()=>spawnSync("pgrep",["-P",String(process.pid),"-f","--","--speech-worker"])

test.skipIf(process.platform==="win32")("a worker that dies while its result is being saved rejects the transcript without an unhandled IPC error",async()=>{
 const {recognizeAudio}=await import("../../../ext/resources/video-mcp/audio")
 const file=path.join(root,"silent-crash.f32")
 await writeFile(file,new Uint8Array(new Float32Array(48000).buffer))
 const models={...runtime,component:async(name:unknown)=>({path:path.join(root,`missing-${String(name)}`),digest:String(name)})}
 const source={sourceId:"silent-crash"} as Parameters<typeof recognizeAudio>[0]
 const outcome=recognizeAudio(source,{file,samples:48000,offsetMs:0},models,{chunks:[],save:async()=>{
  // The worker is waiting for this save's reply; it disappears before the reply can be sent.
  spawnSync("pkill",["-KILL","-P",String(process.pid),"-f","--","--speech-worker"])
  while(workers().status===0)await Bun.sleep(10)
 }})
 await expect(outcome).rejects.toThrow("Speech worker exited")
})

test("digital-silence regions: only runs of at least 2 s of exact zero split the track, with 0.25 s kept on each side",async()=>{
 const {nonZeroRegions}=await import("../../../ext/resources/video-mcp/speech-worker")
 const samples=new Float32Array(16000*10)
 samples.fill(0.1,0,16000)
 // A 1.5 s exact-zero pause stays inside the region; a single 2^-24 sample after 3 s of zero is still a region.
 samples.fill(0.1,40000,48000)
 samples[96000]=2**-24
 expect(nonZeroRegions(samples)).toEqual([[0,52000],[92000,100001]])
 expect(nonZeroRegions(new Float32Array(64000))).toEqual([])
})

test("speaker clustering attributes nobody when no cluster has a measurable voice",async()=>{
 const {clusterSpeakers}=await import("../../../ext/resources/video-mcp/speech-worker")
 // Every turn was too short to embed (and one embedding is not finite): diarization cluster numbers are not people.
 const broken={vector:Float32Array.from({length:16},()=>Number.NaN),weight:1}
 expect(clusterSpeakers(turns([0,1,2]),[{speaker:0,cleanMs:300,embeddings:[]},{speaker:1,cleanMs:300,embeddings:[broken]},{speaker:2,cleanMs:300,embeddings:[]}])).toEqual([])
})

test("words spoken while an unattributed voice overlaps a person get no speaker; the rest of that person's turn keeps it",async()=>{
 const {clusterSpeakers}=await import("../../../ext/resources/video-mcp/speech-worker")
 const {composeSegments}=await import("../../../ext/resources/video-mcp/audio")
 // B talks over A for one second and has no clean (non-overlapped) audio to embed.
 const spans=[{startMs:0,endMs:10000,speaker:0},{startMs:5000,endMs:6000,speaker:1}]
 const speakers=clusterSpeakers(spans,[voice(0,9000,0),{speaker:1,cleanMs:0,embeddings:[]}])
 expect(speakers).toEqual([{startMs:0,endMs:5000,speaker:0},{startMs:6000,endMs:10000,speaker:0}])
 const parts=[{text:"One.",startMs:1000,endMs:2000,language:"en"},{text:"Two.",startMs:5200,endMs:5800,language:"en"},{text:"Three.",startMs:7000,endMs:8000,language:"en"}]
 expect(composeSegments(parts,speakers,"source").map(segment=>[segment.text,segment.speaker])).toEqual([["One.","speaker-1"],["Two.",null],["Three.","speaker-1"]])
})

test("under a strong channel bias a short third speaker keeps a label, cross-talk gets none and one person's short turns join up",async()=>{
 const {clusterSpeakers}=await import("../../../ext/resources/video-mcp/speech-worker")
 const {composeSegments}=await import("../../../ext/resources/video-mcp/audio")
 const bias=1.5
 // A talks for 100 s; B speaks four 1.8 s turns, each its own diarization cluster between digital silences;
 // C announces for 5 s; D is 1 s of unrelated cross-talk. Every raw cosine between them is above 0.55.
 const spans=[
  {startMs:0,endMs:9000,speaker:0},
  ...[10000,13000,16000,19000].map((startMs,index)=>({startMs,endMs:startMs+1800,speaker:1+index})),
  {startMs:22000,endMs:27000,speaker:5},
  {startMs:28000,endMs:29000,speaker:6},
 ]
 const voices=[voice(0,100000,0,{bias}),...[1,2,3,4].map(speaker=>voice(speaker,1800,1,{bias,windows:1,seed:speaker*13})),voice(5,5000,2,{bias,windows:2}),voice(6,1000,3,{bias,windows:1})]
 const parts=[0,10000,13000,16000,19000,22000,28000].map((startMs,index)=>({text:`Turn ${index}.`,startMs:startMs+100,endMs:startMs+900,language:"en"}))
 expect(composeSegments(parts,clusterSpeakers(spans,voices),"source").map(segment=>segment.speaker)).toEqual(["speaker-1","speaker-2","speaker-2","speaker-2","speaker-2","speaker-3",null])
})
