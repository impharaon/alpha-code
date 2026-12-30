#!/usr/bin/env bun
// The notice of a package: whose work is in it, and under what licence. What became a part of a program or of a script has its text here:
// every crate that is linked into the desktop program and into the Rust AI SDK, whether it came from a registry or out of a repository,
// the fonts, drawings and data they build in, the library of Rust, and every package of npm that was packed into a file of the engine or
// of a page. Each text is there once, under the names of all it covers. What lies in the application as its publisher made it brings its
// text along, and the notice names the place. The way is that of upstream's `packages/cli-rs/script/notices.ts`, which is bound to its
// own program.
//
//   bun scripts/native-package/notices.ts --out <file> [--build native267RustAi] [--engine <a folder `engine` as a candidate has it>]
//
// writes it to a file, for whoever wants to read it without building a candidate; without an engine, the part about the crates.
//
// The texts are those of what was unpacked to build from, and no other place is asked: what comes without its text ends the build with its
// name, and so does a crate under a licence that asks for more than to be named. A package or a program under such a one is told by name to
// whoever builds, for the owner decides what becomes of it.
import { execFileSync } from "node:child_process"
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { basename, dirname, join, posix, relative } from "node:path"
import { parseArgs } from "node:util"
import { classes } from "../native-architecture/baseline/rust-workspaces.json"
import { bundleFiles } from "./bundle-files"
import { BUILDS, ENGINE_VERSION, SHIPPED, type BuildId } from "./builds"
import { DESKTOP_CRATE, ENGINE_DIRECTORY, NOTICE_FILE } from "./candidate"
import { NODE_VERSION } from "./node-runtime"
import type { Component, License, RuntimeManifest } from "./sbom"
import { engineParts, type Part } from "./services"

const repository = join(import.meta.dir, "../..")
const workspace = join(repository, "codepuppy-desktop")
/** Where bun unpacks what it installs, each version of a package in a folder of its own. */
const STORE = join(repository, "node_modules/.bun")
/** What the program of a macOS candidate is built for. */
const TARGET = "aarch64-apple-darwin"

/** A crate as `cargo metadata` speaks of it. */
export interface Crate {
  name: string
  version: string
  /** An SPDX expression; `null` when the crate names a file in its place. */
  license: string | null
  /** Where it was taken from; `null` for one of the workspace itself. */
  source: string | null
  manifest_path: string
}

/** The licences that ask for nothing but that their text goes along, each by words of that text. */
const NOTICE_ONLY: Readonly<Record<string, RegExp>> = {
  "0BSD": /Permission to use, copy, modify, and\/or distribute/,
  "Apache-2.0": /TERMS AND CONDITIONS FOR USE, REPRODUCTION/,
  // It asks for more of whoever changes the work. npm is the one that has it, and it goes along as it was released.
  "Artistic-2.0": /The Artistic License 2\.0/,
  "BSD-2-Clause": /Redistribution and use in source and binary forms/,
  "BSD-3-Clause": /Redistribution and use in source and binary forms.*endorse or promote/,
  "BSL-1.0": /Boost Software License/,
  "BlueOak-1.0.0": /Blue Oak Model License/,
  "CC-BY-3.0": /creativecommons\.org\/licenses\/by\/3\.0/,
  "CC0-1.0": /CC0 1\.0 Universal|creativecommons\.org\/publicdomain\/zero\/1\.0/,
  "CDLA-Permissive-2.0": /Community Data License Agreement/,
  ISC: /Permission to use, copy, modify/,
  MIT: /Permission is hereby granted, free of charge/,
  "MIT-CMU": /Permission to use, copy, modify,? and distribute this software and its documentation for any purpose and without fee/,
  "OFL-1.1": /SIL OPEN FONT LICENSE Version 1\.1/,
  "PSF-2.0": /PYTHON SOFTWARE FOUNDATION LICENSE VERSION 2/,
  "Unicode-3.0": /UNICODE LICENSE V3/,
  Unlicense: /This is free and unencumbered software/,
  Zlib: /provided ['‘]as-is['’]/,
}
/** The texts that name nobody, and are the same whoever brings them along. Of the last two their own words take the address for the text. */
const STANDARD: Readonly<Record<string, (toolchain: string) => string>> = {
  "Apache-2.0": (toolchain) => standard(toolchain, "Apache-2.0"),
  "CC-BY-3.0": () => "Under the licence Creative Commons Attribution 3.0: https://creativecommons.org/licenses/by/3.0/legalcode",
  "CC0-1.0": () => "Under Creative Commons Zero 1.0: https://creativecommons.org/publicdomain/zero/1.0/legalcode",
}
/** The licences that packages of Python and older ones of npm call by another name than SPDX does. */
const ALSO_CALLED: Readonly<Record<string, string>> = {
  "Apache 2.0": "Apache-2.0",
  "Apache Software License": "Apache-2.0",
  "BSD License": "BSD-2-Clause",
  "BSD-3-Clause, Apache-2.0, dependency licenses": "BSD-3-Clause AND Apache-2.0",
  "MIT License": "MIT",
  "Python Software Foundation License": "PSF-2.0",
}

/** What a crate builds in and none of its licence files speaks of. No tool finds these, so whoever reads of one names it here. */
const BUILT_IN: readonly ({ crate: string; what: string } & ({ licence: string } | { words: string }))[] = [
  {
    crate: "psl",
    what: "The Public Suffix List",
    words: "Under the Mozilla Public License, version 2.0: https://mozilla.org/MPL/2.0/\nIts source: https://publicsuffix.org/list/ and https://github.com/publicsuffix/list",
  },
  ...["rune-font", "rune-unicode"].map((crate) => ({ crate, what: "Tables made from the Unicode Character Database, Copyright © 1991-2025 Unicode, Inc.", licence: "Unicode-3.0" })),
  ...["rune-paint", "rune-render-core", "rune-text-raster"].map((crate) => ({ crate, what: "The outlines of glyphs, after texel-org/windfoil-algorithm", licence: "Apache-2.0" })),
]

/** Whether the SPDX `expression` can be met by licences that `holds`: of a choice one is enough. What is no expression cannot. */
function met(expression: string, holds: (licence: string) => boolean) {
  // Older crates write a choice with a stroke.
  const words = expression.replaceAll("/", " OR ").match(/[()]|[^\s()]+/g) ?? []
  const one = () => {
    const word = words.shift()
    if (word === "(") {
      const inside = choice()
      return words.shift() === ")" && inside
    }
    // An exception takes away from what a licence asks for.
    if (words[0] === "WITH") words.splice(0, 2)
    return word !== undefined && holds(word)
  }
  const joined = (by: string, part: () => boolean, both: (a: boolean, b: boolean) => boolean) => {
    let found = part()
    while (words[0] === by) {
      words.shift()
      found = both(part(), found)
    }
    return found
  }
  const choice = (): boolean => joined("OR", () => joined("AND", one, (a, b) => a && b), (a, b) => a || b)
  return choice() && words.length === 0
}

/** Why a licence that is said in these words lets nobody pass the work on with a notice only, and nothing when it does. */
function asked(name: string, expression: string | null | undefined) {
  if (!expression) return `${name} does not say what its licence is`
  if (!met(expression, (id) => Object.hasOwn(NOTICE_ONLY, id))) return `${name} is under ${expression}, which is not known to ask for a notice only`
}
const without = (name: string, expression: string) => `${name} is under ${expression}, and comes without the text of it`
/** What a text says, however its lines are broken. */
const wordsOf = (text: string) => text.replace(/\s+/g, " ").trim()
/** Whether the licence `expression` can be met by what `texts` say. */
const heldBy = (expression: string, texts: readonly string[]) => met(expression, (id) => texts.some((text) => NOTICE_ONLY[id]?.test(wordsOf(text))))

/** Whether a file is there for its words about a licence, and is no code or data that speaks of one. */
const isLicence = (file: string) => /(^|[-_.])(un)?licen[sc]e|^copying|^copyright|^notice|^third[-_]party/i.test(basename(file)) && !/\.(rs|json|toml|[cm]?[jt]sx?|py)$/.test(file)
/** The files below `folder`, without those of the packages that are installed in it. */
const filesOf = (folder: string) => [...new Bun.Glob("**/*").scanSync({ cwd: folder, dot: true })].filter((file) => !file.includes("node_modules/")).sort().map((file) => join(folder, file))

/**
 * The texts of the licence files of a crate: those anywhere in its folder, some of which are of what it includes, and those in the folders
 * around it when it is a part of a repository, which has them once for all of its crates.
 */
function licenceTexts({ manifest_path }: Crate) {
  const folder = dirname(manifest_path)
  const files = [...new Bun.Glob("**/*").scanSync({ cwd: folder })].map((file) => join(folder, file))
  const [checkout] = manifest_path.match(/^.*\/git\/checkouts\/[^/]+\/[^/]+(?=\/)/) ?? []
  for (let at = folder; checkout && at !== checkout; ) {
    at = dirname(at)
    files.push(...[...new Bun.Glob("*").scanSync({ cwd: at })].map((file) => join(at, file)))
  }
  return files.filter(isLicence).sort().map((file) => readFileSync(file, "utf8"))
}

/**
 * What the page about the library of Rust says, which comes with the compiler: what is said of the whole, and the texts of each crate in
 * it. Those of other systems are among them.
 */
function libraryNotices(page: string) {
  const plain = (html: string) => html.replace(/<[^>]*>/g, "").replace(/&#(\d+);/g, (_, code) => String.fromCodePoint(Number(code)))
  const [start, end] = [page.indexOf(`<h2 id="short-version">`), page.indexOf("<h3>")]
  if (start < 0 || end < start) throw new Error("the notices of the library of Rust are not written as they were: no part of them is found")
  const crates = page.slice(end).split("<h3>").slice(1).map((part) => ({
    name: plain(part.slice(0, part.indexOf("</h3>"))).replace(/^\W+/, ""),
    license: plain(part.match(/<b>License:<\/b>(.*)/)?.[1] ?? "").trim(),
    texts: [...part.matchAll(/<pre>([^]*?)<\/pre>/g)].map((found) => plain(found[1]!)),
  }))
  return { whole: plain(page.slice(start, end)).replace(/[ \t]+$/gm, "").replace(/\n{3,}/g, "\n\n"), crates }
}

/** The text of a licence as the compiler in `toolchain` brings it along. */
const standard = (toolchain: string, name: string) => readFileSync(join(toolchain, "share/doc/rust/licenses", `${name}.txt`), "utf8")

/** Every text by its words, however its lines are broken, with the names of what it covers. */
export class Texts {
  private readonly covers = new Map<string, { text: string; names: Set<string> }>()

  add(name: string, text: string) {
    const words = wordsOf(text)
    this.covers.set(words, this.covers.get(words) ?? { text: text.replaceAll("\r\n", "\n").trim(), names: new Set() })
    this.covers.get(words)!.names.add(name)
    return words
  }

  /** Each text once, under the names of all it covers. */
  toString() {
    return [...this.covers.values()].map(({ text, names }) => `\n${"=".repeat(80)}\n${[...names].sort().join("\n")}\n\n${text}\n`).sort().join("")
  }
}

/** Adds to `texts` those about a program that is made of `crates` by the compiler in `toolchain`. */
export function programNotices(crates: readonly Crate[], toolchain: string, texts = new Texts()) {
  const problems = crates.flatMap((crate) => {
    const name = `${crate.name} ${crate.version}`
    const found = licenceTexts(crate).map((text) => texts.add(name, text))
    for (const { what, ...of } of BUILT_IN.filter((built) => built.crate === crate.name)) texts.add(`${what}, in ${name}`, "words" in of ? of.words : standard(toolchain, of.licence))
    // Our own come without one, and what they include has its own.
    if (crate.source === null) return []
    return asked(name, crate.license) ?? (heldBy(crate.license!, found) ? [] : without(name, crate.license!))
  })
  if (problems.length > 0) throw new Error(`the licences of the program do not hold:\n${problems.join("\n")}`)

  const library = libraryNotices(readFileSync(join(toolchain, "share/doc/rust/COPYRIGHT-library.html"), "utf8"))
  texts.add("The Rust standard library", library.whole)
  for (const name of ["Apache-2.0", "MIT", "Unicode-3.0"]) texts.add("The Rust standard library", standard(toolchain, name))
  for (const { name, license, texts: told } of library.crates) for (const text of told.length > 0 ? told : [`Under ${license}.`]) texts.add(`${name}, in the Rust standard library`, text)
  return texts
}

/** The crates that are linked into `program` of the workspace in `folder` when it is built for `target` as it is released. */
export function linkedCrates(folder: string, program: string, target: string): Crate[] {
  const cargo = (...args: string[]) => execFileSync("cargo", [...args, "--locked"], { cwd: folder, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], maxBuffer: 1 << 28 })
  const linked = new Set(cargo("tree", "-p", program, "-e", "normal", "--target", target, "--prefix", "none", "-f", "{p}").trim().split("\n").map((line) => line.split(" (")[0]!))
  const { packages } = JSON.parse(cargo("metadata", "--format-version", "1", "--filter-platform", target)) as { packages: Crate[] }
  const crates = Map.groupBy(packages, ({ name, version }) => `${name} v${version}`)
  return [...linked].flatMap((name) => {
    const found = crates.get(name)
    if (!found) throw new Error(`cargo links ${name}, and does not say where it is`)
    return found
  })
}

/** Where the compiler lies that builds what is in `folder`. */
const compilerOf = (folder: string) => execFileSync("rustc", ["--print", "sysroot"], { cwd: folder, encoding: "utf8" }).trim()

/** The texts about the crates of all that `buildId` has of Rust, as this tree releases it: the desktop program, and the Rust AI SDK of an engine that holds one. */
export function desktopNotices(buildId: BuildId = SHIPPED) {
  const { candidateManifest, candidatePackage } = classes.engineNative
  const programs: [folder: string, crate: string][] = [[workspace, DESKTOP_CRATE]]
  if (BUILDS[buildId] === "rust") programs.push([join(repository, dirname(candidateManifest)), candidatePackage])
  const texts = new Texts()
  for (const [folder, crate] of programs) programNotices(linkedCrates(folder, crate, TARGET), compilerOf(folder), texts)
  return texts
}

/** A part by the name the notice gives it, as npm writes one: nobody takes it for a crate. */
const partName = ({ name, version }: Pick<Component, "name" | "version">) => (version ? `${name}@${version}` : name)
/** The licence of a part as one expression, and in its own words what is none. Of several each is to be met. */
const licenceOf = ({ licenses = [] }: Component) =>
  licenses.map((said: License) => ("expression" in said ? said.expression : "id" in said.license ? said.license.id : (ALSO_CALLED[said.license.name] ?? said.license.name)))
    .map((said, _, all) => (all.length > 1 ? `(${said})` : said)).join(" AND ")

/** What a package says of its licence in the file everybody reads first, from the heading of that on. Some have no other text of it. */
function saidInReadme(file: string) {
  const text = readFileSync(file, "utf8")
  const heading = [...text.matchAll(/^[^\w\n]*(copyright and )?licen[sc](e|ing)[^\w\n]*$/gim)].at(-1)
  return { file, headed: heading !== undefined, text: text.slice(heading?.index ?? 0) }
}

/** Which parts come without a text, which are under a licence that asks for more, and where in the application each text lies that is not one of `texts`. */
function partNotices(texts: Texts, engine: string, parts: readonly Part[], toolchain: string, store: string) {
  const installed = readdirSync(store)
  /** Where a package lies: in the application, or where it was unpacked before it became a part of a file. */
  const folderOf = ({ component: { name, version }, at }: Part) => {
    if (typeof at === "string") return join(engine, at)
    const kept = `${name.replace("/", "+")}@${version}`
    const entry = installed.find((entry) => entry === kept || entry.startsWith(`${kept}+`))
    return entry && join(store, entry, "node_modules", name)
  }
  type Said = { text: string; file?: string }
  const said = (part: Part, licence: string, ofWhole = false): Said[] => {
    if (Array.isArray(part.at)) return part.at.map((file) => join(engine, file)).filter((file) => existsSync(file)).map((file) => ({ file, text: readFileSync(file, "utf8") }))
    const folder = folderOf(part)
    if (!folder) return []
    const files = filesOf(folder)
    const found: Said[] = files.filter((file) => isLicence(file) || /(^|\/)licen[sc]es\//i.test(relative(folder, file))).map((file) => ({ file, text: readFileSync(file, "utf8") }))
    const ids = licence.match(/[\w.-]+/g) ?? []
    const more: (() => Said[])[] = [
      () => files.filter((file) => /^readme(\.\w+)*$/i.test(basename(file))).map(saidInReadme)
        .filter(({ text, headed }) => ids.some((id) => NOTICE_ONLY[id]?.test(wordsOf(text)) || (headed && Object.hasOwn(STANDARD, id)))),
      // What a package has for one system only is a package of its own, and some leave its text to the whole.
      () => (ofWhole ? [] : parts.filter((whole) => {
        const manifest = whole !== part && !Array.isArray(whole.at) && join(folderOf(whole) ?? "", "package.json")
        return manifest && existsSync(manifest) && Object.hasOwn(JSON.parse(readFileSync(manifest, "utf8")).optionalDependencies ?? {}, part.component.name)
      }).slice(0, 1).flatMap((whole) => said(whole, licence, true))),
      () => ids.flatMap((id) => (Object.hasOwn(STANDARD, id) ? [{ text: STANDARD[id]!(toolchain) }] : [])),
    ]
    for (const look of more) if (!heldBy(licence, found.map(({ text }) => text))) found.push(...look())
    return found
  }

  const places = new Map<string, { later: boolean; files: Set<string> }>()
  const askMore = new Set<string>()
  const problems = parts.flatMap((part) => {
    const [name, licence] = [partName(part.component), licenceOf(part.component)]
    const found = said(part, licence)
    for (const { file, text } of found) {
      if (part.at === undefined || !file?.startsWith(`${engine}/`)) texts.add(name, text)
      else {
        if (!places.has(name)) places.set(name, { later: part.component.scope === "optional", files: new Set() })
        places.get(name)!.files.add(posix.join("runtimes/engine", relative(engine, file)))
      }
    }
    // The bill names the file itself where the text is under no name of SPDX.
    if (Array.isArray(part.at) && part.at.includes(licence)) return found.length > 0 ? [] : [without(name, licence)]
    const more = asked(name, licence)
    if (more && licence && found.length > 0) {
      askMore.add(more)
      return []
    }
    // Some say one of these licences in their manifest and bring the text of another. It is what they bring that is passed on.
    const [brought, one] = [found.map(({ text }) => text), Object.hasOwn(NOTICE_ONLY, licence)]
    if (!licence) return more ?? []
    return heldBy(licence, brought) || (one && Object.keys(NOTICE_ONLY).some((id) => heldBy(id, brought))) ? [] : [without(name, licence)]
  })
  const lines = (later: boolean) => [...places].filter(([, place]) => place.later === later).map(([name, { files }]) => `${name}: ${[...files].sort().join(", ")}`).sort().join("\n")
  return { problems: [...new Set(problems)].sort(), askMore: [...askMore].sort(), here: lines(false), later: lines(true) }
}

/** What of the engine is not its own, and stands in no list: the words are in the file that was made from it. */
const ADAPTED = { what: "partial-json", file: "packages/ai/src/protocols/utils/partial-json.ts" }

/**
 * The notice of the application whose engine lies in `engine` and is made of `parts`. To the `texts` about its crates come those of what
 * became a part of a file.
 */
export function applicationNotice(texts: Texts, engine: string, runtime: Pick<RuntimeManifest, "node" | "engine">, parts: readonly Part[], { toolchain = compilerOf(workspace), store = STORE } = {}) {
  const opencode = partName({ name: "opencode", version: runtime.engine })
  texts.add(opencode, readFileSync(join(repository, "LICENSE"), "utf8"))
  texts.add(`${ADAPTED.what}, in ${opencode}`, readFileSync(join(repository, ADAPTED.file), "utf8").match(/^\/\*\n([^]*?) \*\//)![1]!.replace(/^ \* ?/gm, ""))
  const node: Part = { component: { type: "application", "bom-ref": "engine:node", name: "node", version: runtime.node, licenses: [{ license: { id: "MIT" } }] }, at: ["node/LICENSE"] }
  const { problems, askMore, here, later } = partNotices(texts, engine, [node, ...parts], toolchain, store)
  const rule = "-".repeat(80)
  const chapter = (heading: string, ...paragraphs: string[]) => `\n${rule}\n${heading}\n${rule}\n${paragraphs.join("\n\n")}\n`
  const notice = [
    `Code Puppy
==========

Code Puppy is made from OpenCode (https://github.com/anomalyco/opencode) and carries the work of many others. This notice names it, with
the text of its licence or with the place where that text lies. The places are those below the folder this file is in.
`,
    chapter("What lies in the application as its publishers made it", here),
    chapter("What the application fetches when it is asked for it the first time", `None of this is in the application. The texts of the licences are.\n\n${later}`,
      `FFmpeg is built without GPL or nonfree libraries, and uses OpenH264 for H.264 and libdav1d for software AV1 decoding. What is fetched holds
its licences and a SOURCE.json. The release that names has the original source archives, the locked build tools, the configuration and
BUILD.sh, on the same public page as the programs.`),
    chapter("Skills in the catalogue", `The archives of the catalogue lie in runtimes/engine/catalog-v2/packages/. Two of them hold work of Anthropic under the Apache License 2.0,
with its whole text in them:

package.core-skills-*.zip: skills/skill-creator/, with its LICENSE.txt. From the official plugins and skills of Claude.

package.office-*.zip: docx, xlsx, pptx, pdf and theme-factory below skills/office-docs/, each with its LICENSE.txt. From
https://github.com/anthropics/skills/tree/e4bb5d960d87126ff3b3a8af1a104b7db67560ba/skills
Adapted by Code Puppy, 2026-11-26: local runtime paths, Chinese typography, template priority, local rendering and one-round visual
review. skills/office-docs/document-skills.lock.json records every source hash, shipped hash, modification and exclusion.`),
    chapter("What the programs and the scripts of the application are made of", "Each section names what it covers, and gives the text of its licence. A name with an @ is a package of npm, and one without is a crate of Rust."),
    texts,
  ].join("")
  return { notice, problems, askMore }
}

/** Why `notice` does not tell of all an application is made of, whose files are `paths`, or tells of something it does not hold. */
export function noticeProblems(notice: string, { node, engine, components = [] }: Pick<RuntimeManifest, "node" | "engine" | "components">, paths: ReadonlySet<string>) {
  const [resources, file] = [posix.dirname(posix.dirname(ENGINE_DIRECTORY)), NOTICE_FILE]
  const said = (reason: string) => `${resources}/${file}: ${reason}`
  /** Every line by what it names, with the places it gives. */
  const told = new Map(notice.split("\n").map((line) => {
    const [name, places] = line.split(/: (?=runtimes\/engine\/)/)
    return [name!, places?.split(", ") ?? []] as const
  }))
  const billed = new Set([{ name: "node", version: node }, { name: "opencode", version: engine }, ...components].map(partName))
  return [
    ...(told.has("The Rust standard library") ? [] : [said("names no crate of the program")]),
    ...[...billed].filter((name) => !told.has(name)).map((name) => said(`does not name ${name}`)),
    ...[...told].flatMap(([name, places]) => [
      ...((places.length > 0 || /^(@[\w.-]+\/)?[\w.-]+@\d+\.\d+\.\d[\w.+-]*$/.test(name)) && !billed.has(name) ? [said(`names ${name}, which is not in the application`)] : []),
      ...places.filter((place) => !paths.has(`${resources}/${place}`)).map((place) => said(`says that the licence of ${name} lies in ${place}, and nothing does`)),
    ]),
  ]
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { out: { type: "string" }, build: { type: "string", default: SHIPPED }, engine: { type: "string" } } })
  if (!values.out) throw new Error("--out names the file to write")
  if (!Object.hasOwn(BUILDS, values.build)) throw new Error(`--build is one of ${Object.keys(BUILDS).join(", ")}`)
  const texts = desktopNotices(values.build as BuildId)
  if (values.engine) {
    const parts = engineParts(bundleFiles(values.engine), (path) => readFileSync(join(repository, path), "utf8"))
    const { notice, problems, askMore } = applicationNotice(texts, values.engine, { node: NODE_VERSION, engine: ENGINE_VERSION }, parts)
    writeFileSync(values.out, notice)
    for (const line of askMore) console.log(`for the owner to decide: ${line}`)
    if (problems.length > 0) throw new Error(`the licences of the application do not hold:\n${problems.join("\n")}`)
  } else writeFileSync(values.out, `${texts}`)
}
