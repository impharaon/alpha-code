import { canonicalJson, pluginTreeDigest, sha256Hex, type PluginPackageV2, type TreeNode } from "@codepuppy/kernel"
import { reifyRuntimeDependencies, RuntimeDependencyEscape } from "@opencode/util/codepuppy-npm-reify"
import { Host } from "@opencode/plugin/host"
import {
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  statSync,
  writeFileSync,
  symlinkSync,
  unlinkSync,
} from "node:fs"
import { dirname, isAbsolute, join, relative, sep } from "node:path"
import { fileURLToPath } from "node:url"
import type { PackageInstall } from "./packages-store/packages"
import type { HostCodeError } from "../../../ext/host/shared/host-code"

export class HostCodeFailure extends Error {
  constructor(readonly code: HostCodeError) {
    super(code)
  }
}

export function hostCodeSourceKey(manifest: PluginPackageV2) {
  if (manifest.materialization === "link") return realpathSync(manifest.source.locator)
  if (manifest.source.kind === "listing" || manifest.source.kind === "bundled")
    return "catalog:" + manifest.source.locator
  if (manifest.source.kind === "npm") return "npm:" + manifest.source.locator
  if (manifest.source.kind === "git" || manifest.source.kind === "marketplace")
    return canonicalJson({
      repository: manifest.source.repository ?? manifest.source.locator,
      path: manifest.source.pluginPath ?? "",
    })
  return realpathSync(manifest.source.locator)
}

/** The transaction owns both this preparation directory and the final sealed runtime tree. No module is evaluated. */
export async function prepareHostCode(
  input: Pick<PackageInstall, "manifest" | "readFile">,
  dir: string,
): Promise<NonNullable<PackageInstall["hostCode"]>> {
  const entries = input.manifest.entries.filter((entry) => entry.kind === "opencode-plugin")
  const sourceKey = hostCodeSourceKey(input.manifest)
  const policyResources = new Map(
    entries.map((entry) => [
      entry.id,
      [input.manifest.source.locator, ...(entry.target.kind === "npm" ? [entry.target.package] : [])],
    ]),
  )
  if (input.manifest.materialization === "link") return { sourceKey, policyResources }
  mkdirSync(dir, { recursive: true, mode: 0o700 })
  // Materialize every symlink from its real, in-tree target before deriving the digest.
  dir = realpathSync(dir)
  const root = dir
  const copy = (source: string, destination: string, ancestry: readonly string[]) => {
    const actual = realpathSync(source)
    if (!within(root, actual) || ancestry.includes(actual)) throw new HostCodeFailure("path-escape")
    if (statSync(actual).isDirectory()) {
      mkdirSync(destination, { recursive: true })
      for (const name of readdirSync(actual)) copy(join(actual, name), join(destination, name), [...ancestry, actual])
      return
    }
    writeFileSync(destination, readFileSync(actual))
  }
  const materialize = (directory: string, ancestry: readonly string[] = [root]) => {
    for (const item of readdirSync(directory, { withFileTypes: true })) {
      const file = join(directory, item.name)
      const actual = realpathSync(file)
      if (!within(root, actual) || ancestry.includes(actual)) throw new HostCodeFailure("path-escape")
      if (item.isSymbolicLink()) {
        unlinkSync(file)
        copy(actual, file, ancestry)
      }
      if (statSync(file).isDirectory()) materialize(file, [...ancestry, actual])
    }
  }
  const npm = entries.flatMap((entry) => (entry.target.kind === "npm" ? [entry.target] : []))
  if (!npm.length) {
    for (const node of input.manifest.tree) {
      if (
        (node.kind === "symlink" && node.path.split("/").includes("node_modules")) ||
        (node.path === "node_modules" && node.kind !== "directory")
      ) throw new HostCodeFailure("path-escape")
    }
    // Write links last: captured child files must never be written through a link.
    for (const node of [...input.manifest.tree.filter(node => node.kind !== "symlink"), ...input.manifest.tree.filter(node => node.kind === "symlink")]) {
      const file = join(dir, node.path)
      mkdirSync(dirname(file), { recursive: true })
      if (node.kind === "directory") mkdirSync(file, { recursive: true })
      if (node.kind === "file") {
        const bytes = await input.readFile(node.path)
        if (bytes.length !== node.bytes || "sha256:" + sha256Hex(bytes) !== node.digest)
          throw new HostCodeFailure("integrity-mismatch")
        writeFileSync(file, bytes)
      }
      if (node.kind === "symlink") {
        symlinkSync(node.target, file)
      }
    }
  }
  if (!input.manifest.tree.some((node) => node.path === "package.json") || npm.length)
    writeFileSync(join(dir, "package.json"), '{"private":true,"type":"module"}')
  materialize(dir)
  await reifyRuntimeDependencies({ dir, add: [...new Set(npm.map((target) => `${target.package}@${target.version}`))] }).catch(
    (error) => {
      throw error instanceof RuntimeDependencyEscape ? new HostCodeFailure("path-escape") : error
    },
  )
  if (npm.length) {
    const lock = JSON.parse(readFileSync(join(dir, "package-lock.json"), "utf8")) as {
      packages: Record<string, { version?: string; integrity?: string }>
    }
    for (const target of npm) {
      const installed = lock.packages["node_modules/" + target.package]
      if (installed?.version !== target.version || installed.integrity !== target.integrity)
        throw new HostCodeFailure("integrity-mismatch")
    }
  }
  materialize(dir)
  for (const entry of entries) {
    const resolved =
      entry.target.kind === "npm"
        ? Host.resolve({ directory: dir, name: entry.target.package }).server
        : join(dir, entry.target.entry)
    if (!resolved) throw new HostCodeFailure("abi-incompatible")
    const file = realpathSync(resolved.startsWith("file:") ? fileURLToPath(resolved) : resolved)
    if (!within(root, file)) throw new HostCodeFailure("path-escape")
    if (
      relative(root, file).split(sep).includes("node_modules") &&
      /\.(?:tsx?|mts|cts|jsx)$/i.test(file) &&
      !/\.d\.(?:ts|mts|cts)$/i.test(file)
    )
      throw new HostCodeFailure("abi-incompatible")
    const shim = join(dir, ".entries", sha256Hex(new TextEncoder().encode(entry.id)).slice(0, 32), "server.mjs")
    mkdirSync(dirname(shim), { recursive: true })
    const specifier = relative(dirname(shim), file).split(sep).join("/")
    writeFileSync(
      shim,
      `export * from ${JSON.stringify(specifier.startsWith(".") ? specifier : "./" + specifier)}\nexport { default } from ${JSON.stringify(specifier.startsWith(".") ? specifier : "./" + specifier)}\n`,
    )
  }
  const ts = await import("typescript")
  const tree: TreeNode[] = []
  const visit = (directory: string) => {
    for (const item of readdirSync(directory, { withFileTypes: true })) {
      const file = join(directory, item.name)
      const path = relative(dir, file).split(sep).join("/")
      if (item.isDirectory()) {
        tree.push({ kind: "directory", path, mode: 0o555 })
        visit(file)
        continue
      }
      const bytes = readFileSync(file)
      if (
        !path.split("/").includes("node_modules") &&
        /\.(?:tsx?|mts|cts|jsx)$/.test(path) &&
        !/\.d\.(?:ts|mts|cts)$/i.test(path)
      ) {
        if (/\.(?:tsx|jsx)$/.test(path)) throw new HostCodeFailure("abi-incompatible")
        const source = ts.createSourceFile(path, bytes.toString(), ts.ScriptTarget.Latest, true)
        const scan = (node: import("typescript").Node) => {
          if (
            ts.isEnumDeclaration(node) ||
            ts.isModuleDeclaration(node) ||
            (ts.isParameter(node) &&
              node.modifiers?.some((modifier) =>
                [
                  ts.SyntaxKind.PublicKeyword,
                  ts.SyntaxKind.PrivateKeyword,
                  ts.SyntaxKind.ProtectedKeyword,
                  ts.SyntaxKind.ReadonlyKeyword,
                ].includes(modifier.kind),
              ))
          )
            throw new HostCodeFailure("abi-incompatible")
          ts.forEachChild(node, scan)
        }
        scan(source)
      }
      if (!path.split("/").includes("node_modules") && /\btsconfig[^/]*\.json$/.test(path)) {
        const parsed = ts.parseConfigFileTextToJson(path, bytes.toString())
        if (parsed.error || parsed.config?.compilerOptions?.paths) throw new HostCodeFailure("abi-incompatible")
      }
      tree.push({ kind: "file", path, mode: 0o444, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` })
    }
  }
  visit(dir)
  // The store seals, fsyncs and records these exact nodes under this content address.
  pluginTreeDigest(tree)
  return { sourceKey, policyResources, runtime: { tree, readFile: async (path) => readFileSync(join(dir, path)) } }
}

function within(root: string, file: string) {
  const rel = relative(root, file)
  return rel === "" || (!isAbsolute(rel) && rel !== ".." && !rel.startsWith(".." + sep))
}
