#!/usr/bin/env bun
import { resolve } from "node:path"
import { gzipSync } from "node:zlib"

const root = resolve(import.meta.dir, "../packages/codepuppy-kernel")

/** Fixed ustar metadata and gzip header make identical inputs produce identical vendored bytes. */
export async function buildKernelTarball(outputPath?: string): Promise<string> {
  const manifest = await Bun.file(resolve(root, "package.json")).json()
  const built = await Bun.build({ entrypoints: [resolve(root, "src/index.ts")], target: "browser", format: "esm", minify: true })
  if (!built.success) throw new AggregateError(built.logs, "Kernel must bundle without Node or external modules")
  const files = new Map<string, Uint8Array>([
    ["package/package.json", new TextEncoder().encode(JSON.stringify({ name: manifest.name, version: manifest.version, type: "module", license: manifest.license,
      exports: { ".": { types: "./src/index.ts", default: "./dist/index.js" } } }, null, 2) + "\n")],
    ["package/dist/index.js", new Uint8Array(await built.outputs[0]!.arrayBuffer())],
    ["package/LICENSE", await Bun.file(resolve(root, "../../LICENSE")).bytes()],
    ["package/THIRD-PARTY-NOTICES", await Bun.file(resolve(root, "THIRD-PARTY-NOTICES")).bytes()],
  ])
  for await (const path of new Bun.Glob("*.ts").scan(resolve(root, "src"))) {
    if (path.endsWith(".test.ts")) continue
    files.set("package/src/" + path, await Bun.file(resolve(root, "src", path)).bytes())
  }
  const parts: Uint8Array[] = []
  for (const [name, bytes] of [...files].sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0)) {
    const header = new Uint8Array(512)
    const write = (offset: number, value: string) => header.set(new TextEncoder().encode(value), offset)
    write(0, name)
    write(100, "0000644\0")
    write(108, "0000000\0")
    write(116, "0000000\0")
    write(124, bytes.length.toString(8).padStart(11, "0") + "\0")
    write(136, "00000000000\0")
    header.fill(32, 148, 156)
    write(156, "0")
    write(257, "ustar\0")
    write(263, "00")
    write(148, header.reduce((sum, byte) => sum + byte, 0).toString(8).padStart(6, "0") + "\0 ")
    parts.push(header, bytes, new Uint8Array((512 - bytes.length % 512) % 512))
  }
  parts.push(new Uint8Array(1024))
  const tar = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0))
  let offset = 0
  for (const part of parts) { tar.set(part, offset); offset += part.length }
  const target = resolve(outputPath ?? resolve(root, "dist", "codepuppy-kernel-" + manifest.version + ".tgz"))
  const gzip = gzipSync(tar, { level: 9 })
  gzip[9] = 0xff // RFC 1952: unknown OS; do not encode the build machine's platform.
  await Bun.write(target, gzip)
  return target
}

if (import.meta.main) console.log(await buildKernelTarball(process.argv[2]))
