// Whose packages are in what a bundler made. Once their code is one file nobody sees any more where it came from, so whoever packs says
// it then, in a `components.json` beside what was made. The bill of the native package and its notice are made from these lists
// (`scripts/native-package/services.ts`, `scripts/native-package/notices.ts`).
import { existsSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs"
import { basename, dirname, join, resolve } from "node:path"

export const COMPONENTS_FILE = "components.json"

/** A package of npm, as its manifest names it. */
export interface PackedPackage {
  name: string
  version: string
  license?: string
  /** The version that is installed, and has the text of the licence, when the file its publisher packed has another (`asPackedIn`). */
  installed?: string
}

interface Manifest extends PackedPackage {
  dependencies?: Record<string, string>
}
const manifestIn = (folder: string) => JSON.parse(readFileSync(join(folder, "package.json"), "utf8")) as Manifest

/** The package in `folder`. The manifest of khroma says nothing of its licence, and the text beside it is that of MIT. */
function named({ name, version, license }: Manifest, folder: string): PackedPackage {
  if (typeof license === "string") return { name, version, license }
  const text = readdirSync(folder).find((file) => /^(licen[cs]e|copying)/i.test(file))
  return { name, version, ...(text && readFileSync(join(folder, text), "utf8").includes("Permission is hereby granted, free of charge") ? { license: "MIT" } : {}) }
}

/** The package of npm that has `file`: the nearest folder above it that names itself, for a folder inside of one may have a manifest that does not. */
function packageOf(file: string): PackedPackage | undefined {
  // Windows writes a path with the other stroke, and reads either.
  for (let at = dirname(file.replaceAll("\\", "/")); at.includes("/node_modules/"); at = dirname(at)) {
    if (!existsSync(join(at, "package.json"))) continue
    const manifest = manifestIn(at)
    if (manifest.name && manifest.version) return named(manifest, at)
  }
}

const sorted = (packages: Iterable<PackedPackage>) =>
  [...new Map([...packages].map((one) => [`${one.name}@${one.version}`, one])).entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, one]) => one)

/** The packages of npm that `files` are of, each once. Files of our own are of none, and neither is what a bundler made up. */
export const packagesOf = (files: Iterable<string>) => sorted([...files].flatMap((file) => packageOf(file) ?? []))

/** What Bun says of the files it wrote, and of how much of each source is in them. */
interface Metafile {
  outputs: Record<string, { inputs: Record<string, { bytesInOutput: number }> }>
}
/** The packages in what Bun made. A module of which nothing is left in it is not in it. Its paths are those of the folder it ran in. */
export const packedByBun = (metafile: Metafile, cwd = process.cwd()) =>
  packagesOf(Object.values(metafile.outputs).flatMap(({ inputs }) => Object.entries(inputs).filter(([, { bytesInOutput }]) => bytesInOutput > 0).map(([file]) => resolve(cwd, file))))

/** What Rollup says of the modules in a file it is about to write, by their ids: the paths, some with a mark in front or a question behind. */
export const packedByRollup = (chunks: readonly { modules: Record<string, { renderedLength: number }> }[]) =>
  packagesOf(chunks.flatMap(({ modules }) => Object.entries(modules).filter(([, { renderedLength }]) => renderedLength > 0).map(([id]) => id.replace(/^\0+/, "").replace(/\?.*$/, ""))))

/** `names` and every package they need, as they are found from `from`: what is in a file its publisher had packed before. A package of types has no code. */
export function closureOf(names: readonly string[], from: string): PackedPackage[] {
  const found = new Map<string, PackedPackage>()
  const visit = (name: string, from: string) => {
    const folder = name.startsWith("@types/") ? undefined : installedFrom(name, from)
    if (!folder || found.has(folder)) return
    const manifest = manifestIn(folder)
    found.set(folder, named(manifest, folder))
    for (const dependency of Object.keys(manifest.dependencies ?? {})) visit(dependency, folder)
  }
  for (const name of names) visit(name, from)
  return sorted(found.values())
}

/**
 * `packages` as they are in `file`, which its publisher had packed before we got it. Of those he took in, others may be installed by now, so a
 * library that writes its version into the file is of that one: `says` finds it there as `version`, by the name of the library. A file that does
 * not say it any more ends the build, for nobody can tell then what is in it.
 */
export function asPackedIn(file: string, packages: readonly PackedPackage[], says: Readonly<Record<string, RegExp>>): PackedPackage[] {
  const text = readFileSync(file, "utf8")
  const versions = new Map(Object.entries(says).map(([name, words]) => {
    const version = text.match(words)?.groups?.version
    if (!version) throw new Error(`${basename(file)} does not say any more which ${name} is in it`)
    return [name, version]
  }))
  return packages.map((one) => {
    const version = versions.get(one.name) ?? one.version
    return version === one.version ? one : { ...one, version, installed: one.version }
  })
}

/** A source of a package in the folder pnpm unpacked it into, whose name has the version. */
const UNPACKED = /\/\.pnpm\/[^/]+?@(\d[^/_(]*)[^/]*\/node_modules\/((?:@[^/]+\/)?[^/]+)\//

/**
 * The packages `sources` are of, which a publisher names in the source map of a file he packed. What he asks for is `installed` here, maybe in
 * another version by now, and that one has the text of the licence. What he had for himself alone is in `others`, with its licence. What lies
 * in a `src` is his own, and a source of nobody ends the build.
 */
export function packedBySources(sources: readonly string[], installed: readonly PackedPackage[], others: Readonly<Record<string, string>>): PackedPackage[] {
  return sorted(sources.filter((source) => !/^(\.\.\/)+src\//.test(source)).map((source): PackedPackage => {
    const [, version = "", name = ""] = source.match(UNPACKED) ?? []
    const here = installed.filter((one) => one.name === name)
    const one = here.find((one) => one.version === version) ?? here.at(-1)
    if (one) return one.version === version ? one : { ...one, version, installed: one.version }
    if (!Object.hasOwn(others, name)) throw new Error(`${source} was packed before, and nobody says whose it is and under what licence`)
    return { name, version, license: others[name]! }
  }))
}

/** The folder of `name` as whatever lies in `from` finds it when it runs. */
function installedFrom(name: string, from: string) {
  for (let at = realpathSync(from); ; at = dirname(at)) {
    const folder = join(at, "node_modules", name)
    if (existsSync(join(folder, "package.json"))) return realpathSync(folder)
    if (at === dirname(at)) return
  }
}

export const writeComponents = (folder: string, packages: Iterable<PackedPackage>) => writeFileSync(join(folder, COMPONENTS_FILE), `${JSON.stringify(sorted(packages), null, 2)}\n`)
export const readComponents = (folder: string) => JSON.parse(readFileSync(join(folder, COMPONENTS_FILE), "utf8")) as PackedPackage[]
