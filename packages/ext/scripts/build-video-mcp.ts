import { mkdir } from "node:fs/promises"
import path from "node:path"
import { packedByBun, writeComponents } from "./packed"

export async function buildVideoMcp(outdir = path.join(import.meta.dir, "../dist-video")) {
  await mkdir(outdir, { recursive: true })
  const result = await Bun.build({
    entrypoints: [
      path.join(import.meta.dir, "../resources/video-mcp/server.ts"),
      path.join(import.meta.dir, "../resources/video-mcp/speech-worker.ts"),
    ],
    outdir,
    naming: "[name].js",
    target: "node",
    format: "esm",
    external: ["sherpa-onnx-node", "@fugood/whisper.node"],
    metafile: true,
  })
  if (!result.success) throw new AggregateError(result.logs, "Video MCP build failed")
  writeComponents(outdir, packedByBun(result.metafile!))
  return path.join(outdir, "server.js")
}

if (import.meta.main) await buildVideoMcp()
