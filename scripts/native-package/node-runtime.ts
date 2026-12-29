#!/usr/bin/env bun
// The one Node a native candidate carries: the release, and the digests its publisher signed for the archives of it. A build takes
// it from here or not at all. The Node of a developer and the one inside Electron are other programs, so no script looks for them.
//
//   bun scripts/native-package/node-runtime.ts --out <empty folder> [--platform darwin-arm64|win32-x64]
//
// puts the verified program and its licence into that folder, for whoever runs an engine without building a candidate.
import { createHash } from "node:crypto"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { parseArgs } from "node:util"

/** Another version is a change of the product, made here together with the digests of `SHASUMS256.txt` of that release. */
export const NODE_VERSION = "24.24.0"
const PUBLISHED = `https://nodejs.org/dist/v${NODE_VERSION}`

/** By `process.platform` and `process.arch`. `program` is its place in the archive and in the packaged engine's `node/`. */
export const NODE_ARCHIVES = {
  "darwin-arm64": {
    archive: `node-v${NODE_VERSION}-darwin-arm64.tar.gz`,
    sha256: "a729e07b7a04780eaf657544ab0a6d6c25a64a06f835cbc4caf50d9fe4126e14",
    program: "bin/node",
  },
  "win32-x64": {
    archive: `node-v${NODE_VERSION}-win-x64.zip`,
    sha256: "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc",
    program: "node.exe",
  },
} as const
export type NodePlatform = keyof typeof NODE_ARCHIVES

/**
 * Archives stay here between builds. Nothing in it is believed: every use reads the digest again. A build that runs below another home,
 * as those of the tests do, is told where the store is (`scripts/test-isolation/preload.ts`).
 */
const CACHE = process.env.CODEPUPPY_NATIVE_STORE ?? join(homedir(), ".cache/codepuppy-native/node")

/** What `url` answers with. A connection that breaks is tried once more; an answer that refuses is an answer. */
export const download = async (url: string) => {
  const load = async () => {
    const answer = await fetch(url)
    return { status: answer.status, bytes: answer.ok ? Buffer.from(await answer.arrayBuffer()) : undefined }
  }
  const { status, bytes } = await load().catch(load)
  if (!bytes) throw new Error(`${url} answered ${status}`)
  return bytes
}

/** The bytes of the archive, from the cache or from its publisher. Bytes with another digest are neither kept nor returned. */
async function verifiedArchive(platform: NodePlatform, cache: string, fetched: typeof download) {
  const { archive, sha256 } = NODE_ARCHIVES[platform]
  const holds = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex") === sha256
  const kept = join(cache, archive)
  if (existsSync(kept) && holds(readFileSync(kept))) return kept
  const bytes = await fetched(`${PUBLISHED}/${archive}`)
  if (!holds(bytes)) throw new Error(`${archive} is not the file its publisher signed for`)
  mkdirSync(cache, { recursive: true })
  const partial = `${kept}.${process.pid}`
  writeFileSync(partial, bytes)
  renameSync(partial, kept)
  return kept
}

export interface PlacedNode {
  path: string
  version: string
}

/** Puts the files `names` of the archive of `platform` into `out`, under the names they have in it. */
async function unpack(platform: NodePlatform, names: string[], out: string, cache = CACHE, fetched = download) {
  const { archive } = NODE_ARCHIVES[platform]
  const kept = await verifiedArchive(platform, cache, fetched)
  const folder = mkdtempSync(join(tmpdir(), "native-node-"))
  try {
    const inside = archive.replace(/\.(tar\.gz|zip)$/, "")
    // The `tar` of macOS and of Windows reads both kinds of archive.
    const { exitCode, stderr } = Bun.spawnSync(["tar", "-xf", kept, "-C", folder, ...names.map((name) => `${inside}/${name}`)])
    if (exitCode !== 0) throw new Error(`${archive} was not unpacked: ${stderr}`)
    for (const name of names) {
      mkdirSync(dirname(join(out, name)), { recursive: true })
      cpSync(join(folder, inside, name), join(out, name))
    }
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

/** Puts the Node of `platform` and its licence into `out`. */
export async function placeNode(platform: NodePlatform, out: string, { cache = CACHE, fetched = download } = {}): Promise<PlacedNode> {
  const { program } = NODE_ARCHIVES[platform]
  await unpack(platform, [program, "LICENSE"], out, cache, fetched)
  return { path: join(out, program), version: NODE_VERSION }
}

/** Puts what a native module of this Node is compiled against into `out` and returns its folder. The archive for Windows has none. */
export async function placeNodeHeaders(out: string) {
  const headers = "include/node"
  await unpack("darwin-arm64", ["js_native_api.h", "js_native_api_types.h", "node_api.h", "node_api_types.h"].map((name) => `${headers}/${name}`), out)
  return join(out, headers)
}

/** What the placed Node says of itself. Its digest says who made it, and not that it runs here or which modules are its own. */
export function askNode({ path, version }: PlacedNode) {
  const question = "JSON.stringify([process.versions, require('node:module').builtinModules])"
  const { exitCode, stdout, stderr } = Bun.spawnSync([path, "-p", question], { cwd: "/" })
  if (exitCode !== 0) throw new Error(`${path} does not run: ${stderr}`)
  const [versions, modules] = JSON.parse(stdout.toString()) as [Record<string, string>, string[]]
  if (versions.electron) throw new Error(`${path} is Electron ${versions.electron}`)
  if (versions.node !== version) throw new Error(`${path} is Node ${versions.node}, and not Node ${version}`)
  return { path, modules: new Set(modules) as ReadonlySet<string> }
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { out: { type: "string" }, platform: { type: "string", default: `${process.platform}-${process.arch}` } } })
  if (!values.out) throw new Error("--out names the folder to put the program into")
  if (!(values.platform in NODE_ARCHIVES)) throw new Error(`--platform is one of ${Object.keys(NODE_ARCHIVES).join(", ")}`)
  const { path, version } = await placeNode(values.platform as NodePlatform, resolve(values.out))
  console.log(`Node ${version} for ${values.platform}: ${path}`)
}
