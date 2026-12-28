import { afterAll, expect, test } from "bun:test"
import { Client, InMemoryTransport } from "@modelcontextprotocol/client"
import { mkdtemp, rm, mkdir, copyFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { cachePath, publish, writeJson, digest, readPublished } from "../../../ext/resources/video-mcp/cache"
import { callVideoTool } from "../../../ext/resources/video-mcp/tools"
import { createVideoServer } from "../../../ext/resources/video-mcp/server"
import { sourceOf } from "../../../ext/resources/video-mcp/source"
import { preparedVideoPath } from "../../../ext/resources/video-mcp/prepare"
import { transcriptRecipe } from "../../../ext/resources/video-mcp/transcript"
import { fail, type VideoRuntime } from "../../../ext/resources/video-mcp/runtime"

const root = await mkdtemp(path.join(tmpdir(), "video-tools-"))
afterAll(() => rm(root, { recursive: true, force: true }))
const runtime: VideoRuntime = {
  directory: root,
  cacheRoot: root,
  recipe: {speech:"test",frames:"test",media:"test"},
  signal: new AbortController().signal,
  platform: "darwin-arm64",
  progress: () => {},
  component: async () => fail("component_download_failed", "No components prepared for cached tool replay"),
}

test("tool errors are typed, strict input is enforced before preparation and cancellation cannot succeed", async () => {
  for (const [name, args, context, code] of [
    ["info", { source: { kind: "path", path: "missing.wav" } }, undefined, "component_download_failed"],
    ["transcript", { source: { kind: "id", id: "1" }, cacheRoot: "/injected" }, undefined, "range_invalid"],
    ["info", { source: { kind: "path", path: "missing.wav" } }, runtime, "source_missing"],
    [
      "info",
      { source: { kind: "path", path: "missing.wav" } },
      { ...runtime, signal: AbortSignal.abort() },
      "cancelled",
    ],
    ["download", { url: "https://example.invalid/video" }, runtime, "network_denied"],
  ] as const) {
    const result = await callVideoTool(name, args, context)
    expect(result.isError).toBe(true)
    expect(result.content[0]?.type).toBe("text")
    if (result.content[0]?.type === "text")
      expect(JSON.parse(result.content[0].text)).toMatchObject({
        code,
        action: expect.any(String),
        message: expect.any(String),
      })
    expect(result.structuredContent).toBeUndefined()
  }
})

test("actual MCP tools replay persistent info, transcript, search and project export without calling ASR", async () => {
  const source = await sourceOf(
    { kind: "path", path: path.join(import.meta.dir, "fixtures/video/speech-en.wav") },
    runtime,
  )
  source.info = {
    durationMs: 10140,
    startMs: 0,
    audioStartMs: 0,
    videoStartMs: 0,
    streams: [{ kind: "audio", codec: "pcm_s16le" }],
  }
  await writeJson(cachePath(runtime, "sources", `${source.sourceId}.json`), source)
  const segments = [
    { id: "one", startMs: 1000, endMs: 1900, text: "The Olympic gold medalist", language: "en", speaker: "speaker-1" },
  ]
  await publish(cachePath(runtime, "transcripts", source.sourceId, `${transcriptRecipe(source.info, runtime)}.json`), {
    segments,
    assets: [],
  })
  const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair()
  const server = createVideoServer(runtime)
  const client = new Client({ name: "video-tool-replay", version: "1" })
  await server.connect(serverTransport)
  await client.connect(clientTransport)
  try {
    const ref = { kind: "id", id: source.sourceId }
    expect((await client.callTool({ name: "info", arguments: { source: ref } })).structuredContent).toMatchObject({
      sourceId: source.sourceId,
      cached: { transcript: true, frames: false },
    })
    expect((await client.callTool({ name: "transcript", arguments: { source: ref } })).structuredContent).toMatchObject(
      { segments, cached: true },
    )
    expect(
      (await client.callTool({ name: "search", arguments: { source: ref, text: "Olympic" } })).structuredContent,
    ).toMatchObject({ hits: [{ match: segments[0], before: [], after: [] }] })
    const exported = await client.callTool({
      name: "export",
      arguments: { source: ref, destination: "captions.srt", output: { kind: "subtitles", format: "srt" } },
    })
    expect(exported.isError).not.toBe(true)
    expect(exported.structuredContent).toMatchObject({
      files: [{ path: path.join(root, "captions.srt"), mime: "application/x-subrip", bytes: expect.any(Number) }],
    })
  } finally {
    await client.close()
    await server.close()
  }
})


test("understand's real MCP executor publishes its local prepared clip without a cloud answer", async () => {
  const source = await sourceOf({kind:"path",path:path.join(import.meta.dir,"fixtures/video/platform-sample.mp4")},runtime)
  // Own normalized cache data; media bytes and provenance are the platform's real 25fps one-frame sample.
  source.info={durationMs:40,startMs:0,audioStartMs:0,videoStartMs:0,streams:[{kind:"video",codec:"mpeg4"}]}
  await writeJson(cachePath(runtime,"sources",`${source.sourceId}.json`),source)
  const range={startMs:0,endMs:40}
  const key=digest(`${runtime.recipe.media}:${JSON.stringify(range)}:${JSON.stringify({kind:"clip"})}`)
  const directory=cachePath(runtime,"clips",source.sourceId,key)
  await mkdir(directory,{recursive:true})
  const target=path.join(directory,"cached.mp4")
  await copyFile(source.path!,target)
  await publish(path.join(directory,"complete.json"),{path:target,mime:"video/mp4",durationMs:40},[target])
  const actual=await callVideoTool("understand",{source:{kind:"id",id:source.sourceId},question:"Explain the actions"},runtime)
  expect(actual.isError).not.toBe(true)
  expect(actual.structuredContent).toMatchObject({sourceId:source.sourceId,sourceRange:range,clip:{bytes:1019,mime:"video/mp4"}})
  expect(actual.structuredContent).not.toHaveProperty("text")
  const prepared=actual.structuredContent as {clip:{sha256:string}}
  expect(await readPublished(preparedVideoPath(root,source.sourceId,range,prepared.clip.sha256))).toEqual(actual.structuredContent)
})

test("site download keeps yt-dlp cache inside the trusted persistent root",async()=>{
 const {videoDownloadArgs}=await import("../../../ext/resources/video-mcp/download")
 const args=videoDownloadArgs("https://example.invalid/video",{ytdlp:"wheel",ejs:"ejs",node:"node",ffmpeg:"ffmpeg",directory:"output",proxy:"http://proxy.invalid",cacheRoot:root})
 expect(args.slice(args.indexOf("--cache-dir"),args.indexOf("--cache-dir")+2)).toEqual(["--cache-dir",path.join(root,"yt-dlp")])
})

test("site download prefers a codec supported by the pinned software decoder",async()=>{
 const {videoDownloadArgs}=await import("../../../ext/resources/video-mcp/download")
 const args=videoDownloadArgs("https://example.invalid/video",{ytdlp:"wheel",ejs:"ejs",node:"node",ffmpeg:"ffmpeg",directory:"output",proxy:"http://proxy.invalid",cacheRoot:root})
 expect(args.slice(args.indexOf("-S"),args.indexOf("-S")+2)).toEqual(["-S","vcodec:h264"])
})
