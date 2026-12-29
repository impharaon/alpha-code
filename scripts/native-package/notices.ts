#!/usr/bin/env bun
// What the notice of a package says of the desktop program: the licence of every crate that is linked into it, whether it came from a
// registry or out of a repository, of the fonts, drawings and data they build in, and of the library of Rust. Each text is there once,
// under the names of all it covers. The way is that of upstream's `packages/cli-rs/script/notices.ts`, which is bound to its own program.
//
//   bun scripts/native-package/notices.ts --out <file>
//
// writes it to a file, for whoever wants to read it without building a candidate.
//
// The texts are those of what cargo has unpacked to build from, and no other place is asked: a crate that comes without its text, or
// under a licence that asks for more than to be named, ends the build with its name.
import { execFileSync } from "node:child_process"
import { readFileSync, writeFileSync } from "node:fs"
import { basename, dirname, join } from "node:path"
import { parseArgs } from "node:util"
import { DESKTOP_CRATE, PROGRAM_NOTICES } from "./candidate"

const workspace = join(import.meta.dir, "../../codepuppy-desktop")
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
  "BSD-2-Clause": /Redistribution and use in source and binary forms/,
  "BSD-3-Clause": /Redistribution and use in source and binary forms.*endorse or promote/,
  "BSL-1.0": /Boost Software License/,
  "CC0-1.0": /CC0 1\.0 Universal/,
  "CDLA-Permissive-2.0": /Community Data License Agreement/,
  ISC: /Permission to use, copy, modify/,
  MIT: /Permission is hereby granted, free of charge/,
  "OFL-1.1": /SIL OPEN FONT LICENSE Version 1\.1/,
  "Unicode-3.0": /UNICODE LICENSE V3/,
  Unlicense: /This is free and unencumbered software/,
  Zlib: /provided ['‘]as-is['’]/,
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
  return files
    .filter((file) => /(^|[-_.])(un)?licen[sc]e|^copying|^copyright|^notice|^third[-_]party/i.test(basename(file)) && !/\.(rs|json|toml)$/.test(file))
    .sort()
    .map((file) => readFileSync(file, "utf8"))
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

/** The part of the notice about a program that is made of `crates` by the compiler in `toolchain`. */
export function programNotices(crates: readonly Crate[], toolchain: string) {
  const documents = join(toolchain, "share/doc/rust")
  const licence = (name: string) => readFileSync(join(documents, "licenses", `${name}.txt`), "utf8")
  /** Every text by its words, however its lines are broken, with the names of what it covers. */
  const covers = new Map<string, { text: string; names: Set<string> }>()
  const add = (name: string, text: string) => {
    const words = text.replace(/\s+/g, " ").trim()
    covers.set(words, covers.get(words) ?? { text: text.replaceAll("\r\n", "\n").trim(), names: new Set() })
    covers.get(words)!.names.add(name)
    return words
  }

  const problems = crates.flatMap((crate) => {
    const name = `${crate.name} ${crate.version}`
    const texts = licenceTexts(crate).map((text) => add(name, text))
    for (const { what, ...of } of BUILT_IN.filter((built) => built.crate === crate.name)) add(`${what}, in ${name}`, "words" in of ? of.words : licence(of.licence))
    // Our own come without one, and what they include has its own.
    if (crate.source === null) return []
    if (!crate.license) return [`${name} does not say what its licence is`]
    if (!met(crate.license, (id) => Object.hasOwn(NOTICE_ONLY, id))) return [`${name} is under ${crate.license}, which is not known to ask for a notice only`]
    return met(crate.license, (id) => texts.some((text) => NOTICE_ONLY[id]?.test(text))) ? [] : [`${name} is under ${crate.license}, and comes without the text of it`]
  })
  if (problems.length > 0) throw new Error(`the licences of the program do not hold:\n${problems.join("\n")}`)

  const library = libraryNotices(readFileSync(join(documents, "COPYRIGHT-library.html"), "utf8"))
  add("The Rust standard library", library.whole)
  for (const name of ["Apache-2.0", "MIT", "Unicode-3.0"]) add("The Rust standard library", licence(name))
  for (const { name, license, texts } of library.crates) for (const text of texts.length > 0 ? texts : [`Under ${license}.`]) add(`${name}, in the Rust standard library`, text)

  const rule = "-".repeat(80)
  const sections = [...covers.values()].map(({ text, names }) => `${[...names].sort().join("\n")}\n\n${text}\n`).sort()
  return [
    `\n${rule}\n${PROGRAM_NOTICES}\n${rule}\nEach section names what it covers, and gives the text of its licence.\n`,
    ...sections,
  ].join(`\n${"=".repeat(80)}\n`)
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

/** The part of the notice about the desktop program as this tree releases it. */
export const desktopNotices = () =>
  programNotices(linkedCrates(workspace, DESKTOP_CRATE, TARGET), execFileSync("rustc", ["--print", "sysroot"], { cwd: workspace, encoding: "utf8" }).trim())

if (import.meta.main) {
  const { values } = parseArgs({ options: { out: { type: "string" } } })
  if (!values.out) throw new Error("--out names the file to write")
  writeFileSync(values.out, desktopNotices())
}
