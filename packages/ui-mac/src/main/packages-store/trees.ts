import { chmodSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, readlinkSync, symlinkSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { pluginRelativePath, pluginTreeDigest, sha256Hex, validPluginTree, type Sha256, type TreeNode } from "@codepuppy/kernel"
import { fsyncDirSync, fsyncDirTreeSync, fsyncFileSync, renameAtomicSync } from "../../../../ext/host/main/ext-atomic-fs"
import { PackagesStoreError, type Staging, type Writer } from "./index"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"

/** Files are verified before publication; executable modes survive the sealed copy. */
export async function materializePackageTree(input: {
  tx: Staging
  userDataPath: string
  kind: "packages" | "runtime"
  tree: readonly TreeNode[]
  readFile(path: string): Promise<Uint8Array>
}) {
  if (!validPluginTree(input.tree) || input.kind === "runtime" && input.tree.some((node) => node.kind === "symlink")) throw new PackagesStoreError("integrity", "Invalid package tree")
  const digest = pluginTreeDigest(input.tree)
  const root = join(layoutPaths(input.userDataPath)[input.kind], digest.slice(7))
  // Reuse only a complete, still sealed tree; never silently repair installed content.
  if (existsSync(root)) {
    verifyPackageTree(root, input.tree)
    return { digest, root, tree: input.tree }
  }
  const stage = join(input.tx.dir, input.kind)
  mkdirSync(stage, { recursive: true, mode: 0o700 })
  for (const node of [...input.tree].sort((a, b) => a.path.split("/").length - b.path.split("/").length)) {
    const file = join(stage, node.path)
    mkdirSync(dirname(file), { recursive: true, mode: 0o700 })
    if (node.kind === "directory") mkdirSync(file, { recursive: true, mode: 0o700 })
    if (node.kind === "symlink") symlinkSync(node.target, file)
    if (node.kind === "file") {
      const bytes = await input.readFile(node.path)
      if (bytes.length !== node.bytes || `sha256:${sha256Hex(bytes)}` !== node.digest) throw new PackagesStoreError("integrity", `Package file failed verification: ${node.path}`)
      writeFileSync(file, bytes, { mode: node.mode & 0o111 ? 0o555 : 0o444 })
      chmodSync(file, node.mode & 0o111 ? 0o555 : 0o444)
      fsyncFileSync(file)
    }
  }
  sealDirectories(stage)
  fsyncDirTreeSync(stage)
  verifyPackageTree(stage, input.tree)
  // Darwin requires a writable directory for rename. Reseal before the ledger can reference it.
  chmodSync(stage, 0o755)
  renameAtomicSync(stage, root)
  chmodSync(root, 0o555)
  fsyncDirSync(root)
  return { digest, root, tree: input.tree }
}

export function recordPackageFiles(db: Writer, digest: Sha256, tree: readonly TreeNode[]) {
  const insert = db.prepare("INSERT OR IGNORE INTO package_files (content_digest,path,kind,mode,bytes,digest,target) VALUES (?,?,?,?,?,?,?)")
  for (const node of tree) insert.run(digest, node.path, node.kind, node.kind === "symlink" ? null : node.mode, node.kind === "file" ? node.bytes : null, node.kind === "file" ? node.digest : null, node.kind === "symlink" ? node.target : null)
}

export function verifyPackageTree(root: string, tree: readonly TreeNode[]) {
  if (process.platform !== "win32" && (lstatSync(root).mode & 0o777) !== 0o555) throw new PackagesStoreError("integrity", "Package root permissions changed")
  const expected = new Map(tree.map((node) => [node.path, node]))
  const visit = (dir: string, prefix: string) => {
    for (const name of readdirSync(dir)) {
      const rel = prefix + name
      const node = expected.get(rel)
      const file = join(root, rel)
      const stat = lstatSync(file)
      // Captures may omit directory nodes; their parents are implicit, never extra payload.
      if (!node && stat.isDirectory() && tree.some((entry) => entry.path.startsWith(rel + "/"))) {
        if (process.platform !== "win32" && (stat.mode & 0o777) !== 0o555) throw new PackagesStoreError("integrity", `Package permissions changed: ${rel}`)
        visit(file, rel + "/")
        continue
      }
      if (!node || !pluginRelativePath(rel)) throw new PackagesStoreError("integrity", `Unexpected package node: ${rel}`)
      if (node.kind === "symlink" ? !stat.isSymbolicLink() || readlinkSync(file) !== node.target : node.kind === "directory" ? !stat.isDirectory() : !stat.isFile() || stat.size !== node.bytes || `sha256:${sha256Hex(readFileSync(file))}` !== node.digest) throw new PackagesStoreError("integrity", `Package node failed verification: ${rel}`)
      if (process.platform !== "win32" && node.kind !== "symlink" && (stat.mode & 0o777) !== (node.kind === "directory" || node.mode & 0o111 ? 0o555 : 0o444)) throw new PackagesStoreError("integrity", `Package permissions changed: ${rel}`)
      expected.delete(rel)
      if (node.kind === "directory") visit(file, rel + "/")
    }
  }
  visit(root, "")
  if (expected.size) throw new PackagesStoreError("integrity", `Missing package node: ${expected.keys().next().value}`)
}

function sealDirectories(dir: string) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) if (entry.isDirectory()) sealDirectories(join(dir, entry.name))
  chmodSync(dir, 0o555)
}
