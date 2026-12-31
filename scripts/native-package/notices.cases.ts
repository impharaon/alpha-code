// What the notice of a package says of what is in it, over crates, packages and a compiler that are made up here and lie as cargo, bun and
// rustup put theirs. `scripts/native-architecture/gates.test.ts` runs it. The stores of whoever runs it are not read, and no network is asked.
import { afterAll, expect, test } from "bun:test"
import { execFileSync, spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { realEnv } from "../test-isolation/env"
import { asPackedIn, packagesOf, packedByBun, packedByRollup, packedBySources } from "../../packages/ext/scripts/packed"
import { ENGINE_DIRECTORY } from "./candidate"
import { applicationNotice, INSIDE, KEPT, noticeProblems, otherCrates, programNotices, WITH_SOURCE, type Crate, type Filled } from "./notices"
import type { Component, License } from "./sbom"
import type { Part } from "./services"

const folder = realpathSync(mkdtempSync(join(tmpdir(), "notices-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))
const write = (file: string, text: string | Uint8Array) => {
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, text)
}

const MIT = "Permission is hereby granted, free of charge, to any person"
const APACHE = "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION"
const [OFL, UNICODE] = ["SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007", "UNICODE LICENSE V3"]
const [GPL, LGPL] = ["GNU GENERAL PUBLIC LICENSE Version", "GNU LESSER GENERAL PUBLIC LICENSE Version"]

const REGISTRY = "registry+https://crates.example/index"
let made = 0
/** A crate of the version 1.0.0 with `files` in its folder, `at` in the store. */
function crate(name: string, license: string | null, files: Record<string, string>, source: string | null = REGISTRY, at = `registry/src/${made++}/${name}-1.0.0`): Crate {
  for (const [file, text] of Object.entries({ "Cargo.toml": "", ...files })) write(join(folder, at, file), text)
  return { name, version: "1.0.0", license, source, manifest_path: join(folder, at, "Cargo.toml") }
}

/** The documents of a compiler, whose page about its library is written as that of Rust 1.100.1 (`share/doc/rust/COPYRIGHT-library.html`). */
function compiler(name: string, parts: string) {
  const documents = join(folder, name, "share/doc/rust")
  for (const [licence, text] of [["Apache-2.0", APACHE], ["MIT", `${MIT}, as the compiler has it`], ["Unicode-3.0", UNICODE], ["GPL-3.0-or-later", `${GPL} 3`]] as const) write(join(documents, "licenses", `${licence}.txt`), text)
  write(join(documents, "COPYRIGHT-library.html"), `<html><body>
<h1>Copyright notices for The Rust Standard Library</h1>
<h2 id="short-version">Short version for non-lawyers</h2>

<p>The Rust Standard Library is dual-licensed under Apache 2.0 and MIT terms.</p>

${parts}</body></html>`)
  return join(folder, name)
}
const part = (name: string, license: string, text?: string) => `
    <h3>📦 ${name}</h3>
    <p><b>URL:</b> <a href="https://crates.example/${name}">https://crates.example/${name}</a></p>
    <p><b>License:</b> ${license}</p>
    ${text ? `<p><b>Notices:</b>\n<details>\n<summary><code>LICENSE</code></summary>\n<pre>\n${text}\n</pre>\n</details></p>` : ""}
`
const toolchain = compiler("compiler", part("some-1.2.3", "MIT", `${MIT} of both`) + part("other-2.0.0", "MIT", "Copyright (c) Some &#34;Body&#34; &#60;some@body.example&#62;") + part("other-3.0.0", "MIT OR Zlib"))

/** What stands in a notice: the names of what is covered, and the text below them. */
const told = (notice: string) => notice.split(`\n${"=".repeat(80)}\n`).slice(1).map((section) => {
  const [names, ...text] = section.trimEnd().split("\n\n")
  return [names!.split("\n"), text.join("\n\n")]
})

test("every crate stands in the notice with its licence and with what it builds in, and each text is there once", () => {
  const [repository, checkout] = ["git+https://git.example/rune?rev=abcdef#abcdef", "git/checkouts/rune-0123/abcdef"]
  write(join(folder, checkout, "LICENSE"), `${MIT} of the repository`)
  write(join(folder, "git/checkouts/LICENSE"), "what lies outside of the repository")
  const texts = programNotices([
    crate("one", "MIT", { LICENSE: `${MIT} of both`, "src/license.rs": "no licence" }),
    // The same words, in other lines.
    crate("two", "MIT/Apache-2.0", { "LICENSE-MIT": `  ${MIT}\r\n  of both\r\n` }),
    crate("psl", "MIT/Apache-2.0", { LICENSE: `${MIT} of both` }),
    crate("rune-text-fonts", "MIT AND OFL-1.1", { "assets/Inter-LICENSE.txt": OFL }, repository, `${checkout}/crates/rune-text-fonts`),
    crate("rune-unicode", "MIT", {}, repository, `${checkout}/crates/rune-unicode`),
    // One of the workspace, which needs no licence for itself.
    crate("own", "MIT", { "assets/lucide-LICENSE.txt": "the licence of the icons" }, null),
  ], toolchain)
  expect(told(`${texts}`)).toEqual([
    [["Tables made from the Unicode Character Database, Copyright © 1991-2025 Unicode, Inc., in rune-unicode 1.0.0", "The Rust standard library"], UNICODE],
    [["The Public Suffix List, in psl 1.0.0"], expect.stringMatching(/Mozilla Public License.*\n.*https:\/\/github\.com\/publicsuffix\/list/)],
    [["The Rust standard library"], `${MIT}, as the compiler has it`],
    [["The Rust standard library"], "Short version for non-lawyers\n\nThe Rust Standard Library is dual-licensed under Apache 2.0 and MIT terms."],
    [["The Rust standard library"], APACHE],
    [["one 1.0.0", "psl 1.0.0", "some-1.2.3, in the Rust standard library", "two 1.0.0"], `${MIT} of both`],
    [["other-2.0.0, in the Rust standard library"], `Copyright (c) Some "Body" <some@body.example>`],
    [["other-3.0.0, in the Rust standard library"], "Under MIT OR Zlib."],
    [["own 1.0.0"], "A part of Code Puppy itself."],
    [["own 1.0.0"], "the licence of the icons"],
    [["rune-text-fonts 1.0.0"], OFL],
    [["rune-text-fonts 1.0.0", "rune-unicode 1.0.0"], `${MIT} of the repository`],
  ])
})

test("a crate without the text of its licence, or under one that asks for more than a notice, ends the build with its name", () => {
  /** What the build ends with when this crate is linked beside one that is fine, and nothing when it goes on. */
  const end = (license: string | null, files: Record<string, string>) => {
    try {
      programNotices([crate("fine", "MIT", { LICENSE: MIT }), crate("wrong", license, files)], toolchain)
    } catch (error) {
      return (error as Error).message
    }
  }
  const said = (reason: string) => `the licences of the program do not hold:\nwrong 1.0.0 ${reason}`
  const both = { "LICENSE-MIT": MIT, "LICENSE-APACHE": APACHE }
  for (const license of ["GPL-3.0-only", "MPL-2.0", "MIT AND LGPL-2.1-only", "(MIT OR Apache-2.0) AND GPL-2.0-only WITH Classpath-exception-2.0", "MIT Apache-2.0"])
    expect(end(license, both), license).toBe(said(`is under ${license}, which is not known to ask for a notice only`))
  expect(end(null, both)).toBe(said("does not say what its licence is"))
  for (const [license, files] of [["MIT", {}], ["MIT", { LICENSE: "See https://licences.example/MIT" }], ["MIT AND OFL-1.1", both], ["(MIT OR Apache-2.0) AND Unicode-3.0", both]] as const)
    expect(end(license, files), license).toBe(said(`is under ${license}, and comes without the text of it`))
  // Of a choice one is enough, whatever the others ask for.
  for (const license of ["MIT OR GPL-2.0-only", "LGPL-2.1-only OR (MIT AND Apache-2.0 WITH LLVM-exception)", "GPL-3.0-only/MIT"]) expect(end(license, both), license).toBeUndefined()
})

test("the notices of the library of Rust end the build when no part of them is found any more", () => {
  expect(() => programNotices([], compiler("another compiler", ""))).toThrow("the notices of the library of Rust are not written as they were")
})

/** Writes a package of npm with `files` into `at`, in the version 1.0.0 when `more` names no other. */
const unpack = (at: string, name: string, files: Record<string, string | Uint8Array>, more: object = {}) => {
  for (const [file, text] of Object.entries({ "package.json": JSON.stringify({ name, version: "1.0.0", ...more }), ...files })) write(join(at, file), text)
}
let stores = 0
/** Of one that nobody installed there are no files. */
type Made = [name: string, licence: License | undefined, files: Record<string, string | Uint8Array> | null, at?: string, more?: { version?: string; installed?: string; optionalDependencies?: object; hashes?: Component["hashes"] }]
/** An engine, and beside it the store its packed packages came from: `parts` are of the bill, each with what was unpacked of it. */
const application = (...parts: Made[]) => applicationOf({ kept: {}, withSource: [] }, ...parts)
/** The same, with what was looked up by hand for some of its parts. */
function applicationOf(lookedUp: Pick<NonNullable<Parameters<typeof applicationNotice>[4]>, "kept" | "withSource"> & { inside?: readonly Filled[] }, ...parts: Made[]) {
  const base = join(folder, `application ${stores++}`)
  const [engine, store] = [join(base, "engine"), join(base, "store")]
  write(join(engine, "node/LICENSE"), `Node.js: ${MIT}`)
  mkdirSync(store, { recursive: true })
  const made = parts.map(([name, licence, files, at, more]): Part => {
    const version = more?.version ?? "1.0.0"
    // As bun names the folder of a package that was installed beside others it wants.
    if (files) unpack(at ? join(engine, at) : join(store, `${name.replace("/", "+")}@${more?.installed ?? version}+0123456789abcdef/node_modules`, name), name, files, more)
    return { component: { type: "library", "bom-ref": `pkg:npm/${name}@${version}`, name, version, licenses: licence ? [licence] : [], ...(more?.hashes ? { hashes: more.hashes } : {}) }, ...(at ? { at } : {}), ...(more?.installed ? { installed: more.installed } : {}) }
  })
  const facts = { node: "24.24.0", engine: "2.6.7", components: made.map(({ component }) => component) }
  const paths = new Set([...new Bun.Glob("**/*").scanSync({ cwd: engine })].map((file) => `${ENGINE_DIRECTORY}/${file}`))
  const { notice, ...of } = applicationNotice(programNotices([], toolchain), engine, facts, made, { toolchain, store, inside: [], ...lookedUp })
  const finished = (text = notice, crates: Parameters<typeof noticeProblems>[3] = []) => noticeProblems(text, facts, paths, crates).map((said) => said.replace("Contents/Resources/NOTICE.txt: ", ""))
  return { notice, ...of, finished }
}
const id = (id: string): License => ({ license: { id } })

test("what became a part of a file has its text in the notice, once for all it covers, and what lies there as it was made has its place", () => {
  const { notice, problems, finished } = application(
    ["@packed/one", id("MIT"), { LICENSE: `${MIT} of the two` }],
    ["packed-two", { expression: "(MIT OR GPL-3.0-or-later)" }, { "LICENSE.markdown": `${MIT}\n  of the two\n`, "node_modules/other/LICENSE": "of another package" }],
    // Some say it only in the file everybody reads first, and of that the part about the licence is enough.
    ["read-me", id("MIT"), { "README.md": `# read-me\n\nHow to use it.\n\n## License\n\n${MIT} of read-me` }],
    // The text of this one names nobody, so it is that of whoever brings it.
    ["bare", id("Apache-2.0"), { "README.md": "# bare" }],
    // What is for one system only leaves the text to the whole.
    ["whole", id("MIT"), { LICENSE: `${MIT} of the whole` }, undefined, { optionalDependencies: { "whole-darwin-arm64": "1.0.0" } }],
    ["whole-darwin-arm64", id("MIT"), {}],
    // It says one of the licences and brings the text of another.
    ["says-isc", id("ISC"), { LICENSE: `${MIT} of says-isc` }],
    ["@placed/library", id("MIT"), { "LICENSE.md": `${MIT} of the library`, "lib/license.js": "no licence" }, "document-assets/node_modules/@placed/library"],
    ["placed-python", { license: { name: "BSD License" } }, { METADATA: "", "licenses/BUILD/openjpeg.txt": "Redistribution and use in source and binary forms" }, "office-runtime/placed_python-1.0.0.dist-info"],
  )
  expect(problems).toEqual([])
  expect(told(notice).filter(([names]) => !/Rust standard library|opencode@/.test(String(names)))).toEqual([
    [["@packed/one@1.0.0", "packed-two@1.0.0"], `${MIT} of the two`],
    [["read-me@1.0.0"], `## License\n\n${MIT} of read-me`],
    [["says-isc@1.0.0"], `${MIT} of says-isc`],
    [["whole-darwin-arm64@1.0.0", "whole@1.0.0"], `${MIT} of the whole`],
  ])
  expect(told(notice)).toContainEqual([["Codex, in opencode@2.6.7", "Drizzle ORM, in opencode@2.6.7", "The Rust standard library", "bare@1.0.0"], APACHE])
  // The engine is made from OpenCode, and some of that after other works, which are named with what became of them.
  for (const [what, source] of [["Codex", "https://github.com/openai/codex"], ["Drizzle ORM", "https://github.com/drizzle-team/drizzle-orm"]])
    expect(told(notice)).toContainEqual([[`${what}, in opencode@2.6.7`], expect.stringMatching(new RegExp(`made after .*\n${source}\nOpenCode changed them\\.$`))])
  expect(told(notice)).toContainEqual([["opencode@2.6.7"], expect.stringContaining("Copyright (c) 2025 opencode")])
  expect(told(notice)).toContainEqual([["partial-json, in opencode@2.6.7"], expect.stringContaining("Copyright (c) 2023 Promplate Dev Team")])
  expect(notice.split("\n").filter((line) => line.includes(": runtimes/engine/"))).toEqual([
    "@placed/library@1.0.0: runtimes/engine/document-assets/node_modules/@placed/library/LICENSE.md",
    "node@24.24.0: runtimes/engine/node/LICENSE",
    "placed-python@1.0.0: runtimes/engine/office-runtime/placed_python-1.0.0.dist-info/licenses/BUILD/openjpeg.txt",
  ])
  expect(finished()).toEqual([])
})

test("a library that its publisher had packed in is named in the version it has there, with the text of the one that is installed", () => {
  const { notice, problems, finished } = application(["jszip", { expression: "(MIT OR GPL-3.0-or-later)" }, { "LICENSE.markdown": `${MIT} of jszip` }, undefined, { version: "3.10.1", installed: "3.10.2" }])
  expect(problems).toEqual([])
  expect(told(notice)).toContainEqual([["jszip@3.10.1"], `${MIT} of jszip`])
  expect(told(notice)).toContainEqual([["jszip@3.10.1"], "This version is in a file that its publisher had packed before. The text of its licence is given as another version of it has it."])
  expect(finished()).toEqual([])
})

test("a library without the text of its licence ends the build with its name, and so does one whose licence asks for more than a notice when nobody settled how that is met", () => {
  const { problems, finished } = application(
    ["fine", id("MIT"), { LICENSE: MIT }],
    ["silent", id("MIT"), { "README.md": "# silent\n\n## License\n\nMIT" }],
    ["half", { expression: "MIT AND OFL-1.1" }, { LICENSE: MIT }],
    ["says-nothing", undefined, { LICENSE: MIT }],
    ["see-there", { license: { name: "SEE LICENSE IN README.md" } }, { "LICENSE.md": "All rights reserved." }],
    ["copyleft-silent", id("GPL-3.0-only"), {}],
    ["copyleft", { expression: "MIT AND LGPL-2.1-or-later" }, { LICENSE: MIT }],
    ["placed-silent", id("ISC"), {}, "video-mcp/node_modules/placed-silent"],
    ["placed-says-nothing", undefined, { LICENSE: MIT }, "video-mcp/node_modules/placed-says-nothing"],
    ["placed-copyleft", { license: { name: "GNU Lesser General Public License v3 (LGPLv3)" } }, { METADATA: "", LICENSE: "GNU LESSER GENERAL PUBLIC LICENSE" }, "office-runtime/placed_copyleft-1.0.0.dist-info"],
  )
  const settles = "which is not known to ask for a notice only. WITH_SOURCE in scripts/native-package/notices.ts has to say how it is met: with the text of that licence, and with the place of the source"
  expect(problems).toEqual([
    `copyleft-silent@1.0.0 is under GPL-3.0-only, ${settles}`,
    `copyleft@1.0.0 is under MIT AND LGPL-2.1-or-later, ${settles}`,
    "half@1.0.0 is under MIT AND OFL-1.1, and comes without the text of it",
    `placed-copyleft@1.0.0 is under GNU Lesser General Public License v3 (LGPLv3), ${settles}`,
    "placed-says-nothing@1.0.0 does not say what its licence is",
    "placed-silent@1.0.0 is under ISC, and comes without the text of it",
    "says-nothing@1.0.0 does not say what its licence is",
    `see-there@1.0.0 is under SEE LICENSE IN README.md, ${settles}`,
    "silent@1.0.0 is under MIT, and comes without the text of it",
  ])
  // A finished notice that was made without the builder says as much of them: what has no text is not named, and another text is not the one that is asked for.
  expect(finished()).toEqual([
    ...["silent", "copyleft-silent", "placed-silent"].map((name) => `does not name ${name}@1.0.0`),
    ...["half", "see-there", "copyleft"].map((name) => `names ${name}@1.0.0, and has neither the text of its licence nor the place of it`),
  ])
})

const keptFor = (...names: string[]) => Object.fromEntries(names.map((name) => [name, KEPT[name]!]))
test("a package that brings no text has the one that is kept for it, with where that is from, and a text nobody needs ends the build with the name", () => {
  // The one for macOS has others in it, which are told of below.
  const system: Made = ["@ff-labs/fff-bin-linux-arm64", id("MIT"), {}, undefined, { version: "0.10.5" }]
  const fff = (files: Record<string, string>, version = "0.10.5"): Made => ["@ff-labs/fff-node", id("MIT"), files, undefined, { version, optionalDependencies: { "@ff-labs/fff-bin-linux-arm64": "0.10.5" } }]
  const agent: Made = ["@npmcli/agent", id("ISC"), { "README.md": "# agent" }, undefined, { version: "4.0.2" }]
  const looked = { kept: keptFor("@ff-labs/fff-node@0.10.5", "@npmcli/agent@4.0.2"), withSource: [] }
  const { notice, problems, finished } = applicationOf(looked, fff({}), system, agent)
  expect(problems).toEqual([])
  expect(told(notice)).toContainEqual([["@ff-labs/fff-bin-linux-arm64@0.10.5", "@ff-labs/fff-node@0.10.5"], expect.stringMatching(/^From https:\/\/github\.com\/dmtrKovalenko\/fff\/blob\/459ebcdbdba094843fe5339a1a7f7dae4ced2d82\/LICENSE, .*v0\.10\.5\.\n\nMIT License\n\nCopyright \(c\) 2025 Dmitriy Kovalenko\n/)])
  expect(told(notice)).toContainEqual([["@npmcli/agent@4.0.2"], expect.stringMatching(/^Neither the package nor its repository \(npm\/agent at db7852869c\) has a licence file\. Its package\.json says ISC, author GitHub Inc\. This is\nthe text of that licence in its standard form, with that holder\.\n\nISC License\n\nCopyright GitHub Inc\.\n\nPermission to use/)])
  expect(finished()).toEqual([])
  // One that brings its own is told with that, and what was kept is to go.
  const own = applicationOf(looked, fff({ LICENSE: `${MIT} of fff itself` }), system, agent)
  expect(own.problems).toEqual(["@ff-labs/fff-node@0.10.5 needs the text no more that is kept for it in licences/fff.txt"])
  expect(own.notice).not.toContain("Dmitriy Kovalenko")
  // The text of another version is not known, and is not taken for it.
  expect(applicationOf(looked, fff({}, "0.10.6"), agent).problems).toEqual(["@ff-labs/fff-node@0.10.5 needs the text no more that is kept for it in licences/fff.txt", "@ff-labs/fff-node@0.10.6 is under MIT, and comes without the text of it"])
})

test("what a publisher packed that nobody installed has the text that is kept for it, and what has no version of its own is named with the library it is in", () => {
  const parser = (version: string): Made => ["@mermaid-js/parser", id("MIT"), { LICENSE: `${MIT} of the parser` }, undefined, { version }]
  const within = "vscode-uri, in @mermaid-js/parser@1.2.1"
  const looked = { kept: keptFor("langium@4.2.1", within), withSource: [] }
  // The text of the last one names nobody.
  const others: Made[] = [["langium", id("MIT"), null, undefined, { version: "4.2.1" }], ["chevrotain", id("Apache-2.0"), null, undefined, { version: "11.1.2" }]]
  const { notice, problems, finished } = applicationOf(looked, parser("1.2.1"), ...others)
  expect(problems).toEqual([])
  expect(told(notice)).toContainEqual([["langium@4.2.1"], expect.stringMatching(/^Its files name these holders[^]*Copyright 2021-2024 TypeFox GmbH\n[^]*Permission is hereby granted, free of charge/)])
  expect(told(notice)).toContainEqual([[within], expect.stringMatching(/^From the file License\.txt of [^]*Copyright \(c\) Microsoft Corporation\n[^]*Permission is hereby granted, free of charge/)])
  expect(told(notice).find(([names, text]) => names!.includes("chevrotain@11.1.2") && text === APACHE)).toBeDefined()
  expect(finished()).toEqual([])
  // Another version of the library may hold others, and what nobody kept a text for has none.
  expect(applicationOf(looked, parser("1.2.2"), ...others, ["js-yaml", id("MIT"), null, undefined, { version: "4.3.0" }]).problems).toEqual([
    "js-yaml@4.3.0 is under MIT, and comes without the text of it",
    `${within} needs the text no more that is kept for it in licences/vscode.txt`,
  ])
})

test("what is under the LGPL, the GPL or the MPL stands in the notice with its text and with where its source is, and is looked up again in another version", () => {
  const site = "office-runtime/lib/python3.11/site-packages"
  const [autocommand, fonts, lxml] = [`${site}/setuptools/_vendor/autocommand-2.2.2.dist-info`, "../reportlab/fonts", "../lxml"]
  const parts = (left: { file?: string; lxml?: string } = {}) => ([
    ["autocommand", { license: { name: "GNU Lesser General Public License v3 (LGPLv3)" } }, { METADATA: "", LICENSE: `${LGPL} 3`, "../autocommand/autocommand.py": "" }, autocommand, { version: "2.2.2" }],
    ["reportlab", { license: { name: "BSD License" } }, { LICENSE: "Redistribution and use in source and binary forms", [`${fonts}/DarkGarden.sfd`]: "", [`${fonts}/DarkGarden-copying.txt`]: "This font is free software", [`${fonts}/DarkGarden-copying-gpl.txt`]: `${GPL} 2` }, `${site}/reportlab-5.0.0.dist-info`, { version: "5.0.0" }],
    ["lxml", id("BSD-3-Clause"), { LICENSE: "Redistribution and use in source and binary forms, endorse or promote", [`${lxml}/etree.cpython-311-darwin.so`]: "", [`${lxml}/objectify.cpython-311-darwin.so`]: "", [`${lxml}/sax.cpython-311-darwin.so`]: "" }, `${site}/lxml-${left.lxml ?? "6.1.3"}.dist-info`, { version: left.lxml ?? "6.1.3" }],
    ["video", id("MIT"), { LICENSE: MIT, "licenses/ffmpeg-LGPL2.1.txt": `${LGPL} 2.1` }, "video-mcp"],
    // It is fetched later, so nothing of it is there.
    ["libreoffice", id("MPL-2.0"), {}, undefined, { version: "26.8.3" }],
  ] satisfies Made[]).map(([name, licence, files, at, more]): Made => [name, licence, Object.fromEntries(Object.entries(files).filter(([file]) => !left.file || !file.endsWith(left.file))), at, more])
  // What lies in a file of others is found by a mark, and stands in the next case.
  const looked = { kept: {}, withSource: WITH_SOURCE.filter(({ mark }) => !mark) }
  const { notice, problems, withSource, finished } = applicationOf(looked, ...parts())
  expect({ problems, withSource }).toEqual({ problems: [], withSource: ["autocommand@2.2.2", "Dark Garden 1.1, in reportlab@5.0.0", "libiconv 1.18, in lxml@6.1.3", "libreoffice@26.8.3"] })
  for (const [name, text] of [["autocommand@2.2.2", `${LGPL} 3`], ["autocommand@2.2.2", `${GPL} 3`], ["Dark Garden 1.1, in reportlab@5.0.0", "This font is free software"], ["Dark Garden 1.1, in reportlab@5.0.0", `${GPL} 2`], ["libiconv 1.18, in lxml@6.1.3", `${LGPL} 2.1`]])
    expect(told(notice)).toContainEqual([[name], text])
  const place = `Dark Garden 1.1, in reportlab@5.0.0: runtimes/engine/${site}/reportlab/fonts/DarkGarden.sfd`
  for (const line of [`autocommand@2.2.2: runtimes/engine/${site}/setuptools/_vendor/autocommand/autocommand.py`, place, `libiconv 1.18, in lxml@6.1.3: runtimes/engine/${site}/lxml/etree.cpython-311-darwin.so, runtimes/engine/${site}/lxml/objectify.cpython-311-darwin.so`])
    expect(notice.split("\n")).toContain(line)
  // The LGPL wants the source from the place the application is from, so the notice says that it lies there.
  expect(notice).toContain("\nThe source lies beside the download of this version of the application:\nlibiconv-1.18.tar.gz, which is from https://ftp.gnu.org/gnu/libiconv/libiconv-1.18.tar.gz\nlxml-6.1.3.tar.gz, which is from https://files.pythonhosted.org/")
  expect(notice.slice(notice.indexOf("What the application fetches"), notice.indexOf("Skills in the catalogue"))).toContain("\n\nlibreoffice@26.8.3\nUnder the Mozilla Public License, version 2.0, whose text is at https://mozilla.org/MPL/2.0/\n")
  expect(finished()).toEqual([])
  expect(finished(notice.replace(place, `${place}.gz`))).toEqual([`says that the licence of Dark Garden 1.1, in reportlab@5.0.0 lies in runtimes/engine/${site}/reportlab/fonts/DarkGarden.sfd.gz, and nothing does`])
  expect(finished(notice.replace(`${place}\n`, ""))).toEqual(["does not say where the source of Dark Garden 1.1, in reportlab@5.0.0 is"])
  expect(finished(notice.replace("which is from https://ftp.gnu.org/", "which is from https://mirror.example/"))).toEqual(["does not say where the source of libiconv 1.18, in lxml@6.1.3 is"])
  expect(finished(notice.replace("Its source: https://download.documentfoundation.org/", "Its source: https://mirror.example/"))).toEqual(["does not say where the source of libreoffice@26.8.3 is"])

  expect(applicationOf(looked, ...parts({ file: "DarkGarden.sfd" })).problems).toEqual([`Dark Garden 1.1, in reportlab@5.0.0: nothing lies at ${site}/reportlab/fonts/DarkGarden.sfd`])
  expect(applicationOf(looked, ...parts({ file: "ffmpeg-LGPL2.1.txt" })).problems).toEqual(["libiconv 1.18, in lxml@6.1.3: the text of its licence is not at video-mcp/licenses/ffmpeg-LGPL2.1.txt"])
  // Another version may hold another libiconv.
  expect(applicationOf(looked, ...parts({ lxml: "6.1.4" })).problems).toEqual(["libiconv 1.18, in lxml@6.1.3: that part is not in the application, so its source is to be looked up again"])
})

/** What the files of others hold, and what of that asks for its source. */
const lookedInto = { kept: {}, withSource: WITH_SOURCE.filter(({ mark }) => mark), inside: INSIDE }
/** The parts those files are of. Each file says that all is in it, but for the words that are left `out`. */
function filled({ out, version, archive }: { out?: string; version?: string; archive?: string } = {}): Made[] {
  const saysAt = (at: string, own: readonly { mark: string }[]) =>
    [...own, ...lookedInto.withSource.filter((one) => one.at === at)].flatMap(({ mark }) => (mark && mark !== out ? [mark] : [])).join("\n")
  const packed = (file: string, text: string) => {
    const at = mkdtempSync(join(folder, "wheel-"))
    write(join(at, file), text)
    execFileSync("zip", ["-q", "packed.zip", file], { cwd: at })
    return readFileSync(join(at, "packed.zip"))
  }
  const files = [...Map.groupBy(INSIDE, ({ part }) => part)].map(([part, of], index): Made => {
    const [, name, its = ""] = part.match(/^(.+?)(?:@([\d.]+))?$/)!
    const isPython = name === "cpython"
    const held = of.map((one) => {
      const text = saysAt(one.at, one.holds)
      return [`../../${one.at.replace("*", "library")}`, one.packed ? packed(one.packed, text) : text] as const
    })
    return [name!, id("MIT"), { LICENSE: MIT, ...Object.fromEntries(held) }, `parts/${index}`, { version: (isPython && version) || its, hashes: isPython ? [{ alg: "SHA-256", content: archive ?? of[0]!.archive! }] : undefined }]
  })
  return [...files, ["lgpl", id("MIT"), { LICENSE: MIT, "../../video-mcp/licenses/ffmpeg-LGPL2.1.txt": `${LGPL} 2.1` }, "parts/lgpl"]]
}
const named = (part: string) => INSIDE.filter((one) => one.part === part).flatMap(({ holds }) => holds.map(({ what }) => `${what}, in ${part}`))

test("what a publisher built into a file of his stands in the notice with its text, each text once, and what asks for its source with the place of that", () => {
  const { notice, problems, withSource, finished } = applicationOf(lookedInto, ...filled())
  expect({ problems, withSource }).toEqual({ problems: [], withSource: ["LibXDiff, in @ff-labs/fff-bin-darwin-arm64@0.10.5", "Eigen 5.0.1, in sherpa-onnx-darwin-arm64@2.0.3"] })
  const names = new Set(told(notice).flatMap(([names]) => names))
  for (const part of new Set(INSIDE.map(({ part }) => part))) for (const one of named(part)) expect(names, one).toContain(one)
  const python = (what: string) => `${what}, in cpython@3.11.15`
  expect(told(notice).find(([names, text]) => text === APACHE && names!.includes(python("OpenSSL 3.5.5")))?.[0]).toContain("kaldifst 1.9.0, in sherpa-onnx-darwin-arm64@2.0.3")
  expect(told(notice)).toContainEqual([[python("libffi 3.4.6")], expect.stringMatching(/^From the file LICENSE of https:\/\/github\.com\/libffi\/libffi\/releases\/download\/v3\.4\.6\/libffi-3\.4\.6\.tar\.gz\.\n\nlibffi - Copyright \(c\) 1996-2024 /)])
  // The documents of CPython say it of six, and the text is there once.
  expect(told(notice).filter(([, text]) => text!.includes("Copyright (C) 1997 - 2002, Makoto Matsumoto and Takuji Nishimura")).map(([names]) => names)).toEqual([
    [python("Mersenne Twister"), python("SipHash24"), python("The code of Sun Microsystems in audioop"), python("The interface to kqueue"), python("cfuhash"), python("strtod and dtoa")],
  ])
  // This one has the line in it that stands between the texts, and is told whole.
  expect(told(notice)).toContainEqual([["AWS-LC 5.5.0, in uv@0.13.10"], expect.stringMatching(/SPDX-License-Identifier: Apache-2\.0 OR ISC\n[^]*\n ={80}\n[^]*Permission is hereby granted, free of charge/)])
  // The script lies packed in a wheel.
  expect(told(notice)).toContainEqual([["meriyah 6.1.4, in ejs yt_dlp_ejs-0.8.0.dist-info/licenses/LICENSE"], expect.stringContaining("Copyright (c) 2019 and later, KFlash and others.")])
  expect(notice).toContain("\nIts source: https://gitlab.com/libeigen/eigen/-/archive/5.0.1/eigen-5.0.1.tar.gz\n")
  expect(notice).toContain("\nlibgit2-sys-0.18.7+1.9.6.crate, which is from https://static.crates.io/crates/libgit2-sys/")
  expect(finished()).toEqual([])

  // A finished notice that leaves one out is refused, and so is one that has only its name.
  const [ssl, ffi] = [python("OpenSSL 3.5.5"), python("libffi 3.4.6")]
  expect(finished(notice.replace(`\n${ssl}\n`, "\n"))).toEqual([`does not name ${ssl}`])
  expect(finished(notice.replace(/\n\nFrom the file LICENSE of https:\/\/github\.com\/libffi[^=]*/, "\n\n"))).toEqual([`names ${ffi}, and has neither the text of its licence nor the place of it`])
  expect(finished(notice.replace("Its source: https://gitlab.com/", "Its source: https://mirror.example/"))).toEqual(["does not say where the source of Eigen 5.0.1, in sherpa-onnx-darwin-arm64@2.0.3 is"])
})

test("what is no longer in the file of another, or in another version of that than it was looked up for, ends the build with its name", () => {
  const without = (what: string) => {
    const mark = [...INSIDE.flatMap(({ holds }) => holds), ...WITH_SOURCE].find((one) => one.what === what)!.mark!
    return applicationOf(lookedInto, ...filled({ out: mark })).problems
  }
  expect(without("OpenSSL 3.5.5")).toEqual(["OpenSSL 3.5.5, in cpython@3.11.15: office-runtime/lib/libpython3.11.dylib says nothing of it any more"])
  expect(without("itcl 4.3.5")).toEqual(["itcl 4.3.5, in cpython@3.11.15: office-runtime/lib/itcl4.3.5/library.dylib says nothing of it any more"])
  expect(without("astring 1.9.0")).toEqual(["astring 1.9.0, in ejs yt_dlp_ejs-0.8.0.dist-info/licenses/LICENSE: video-mcp/wheels/yt_dlp_ejs-0.8.0-py3-none-any.whl says nothing of it any more"])
  expect(without("Eigen 5.0.1")).toEqual(["Eigen 5.0.1, in sherpa-onnx-darwin-arm64@2.0.3: video-mcp/node_modules/sherpa-onnx-darwin-arm64/libsherpa-onnx-c-api.dylib says nothing of it any more"])

  const again = (names: string[]) => names.map((name) => `${name}: that part is not in the application as it was looked into, so what is in it is to be looked up again`)
  expect(applicationOf(lookedInto, ...filled({ version: "3.11.16" })).problems).toEqual(again(named("cpython@3.11.15")))
  // The same Python as somebody built it another day may hold other libraries.
  expect(applicationOf(lookedInto, ...filled({ archive: "0".repeat(64) })).problems).toEqual(again(INSIDE[0]!.holds.map(({ what }) => `${what}, in cpython@3.11.15`)))
})

test("what lies nowhere, and what is under a licence that asks for more than a notice, cannot be said to be built into a file", () => {
  const text = KEPT["@ff-labs/fff-node@0.10.5"]!
  const holder: Made = ["holder", id("MIT"), { LICENSE: MIT, "holder.bin": "the words" }, "holder"]
  const of = ({ at = "holder/holder.bin", licence = "MIT", packed }: { at?: string; licence?: string; packed?: string }) =>
    applicationOf({ kept: {}, withSource: [], inside: [{ part: "holder@1.0.0", at, packed, holds: [{ what: "another", mark: "the words", licence, text }] }] }, holder).problems
  expect(of({})).toEqual([])
  expect(of({ at: "holder/other.bin" })).toEqual(["another, in holder@1.0.0: nothing lies at holder/other.bin"])
  expect(of({ packed: "a script.js" })).toEqual(["another, in holder@1.0.0: holder/holder.bin says nothing of it any more"])
  expect(of({ licence: "LGPL-2.1-or-later" })).toEqual(["another, in holder@1.0.0 is under LGPL-2.1-or-later, which is not known to ask for a notice only"])
  expect(of({ licence: "ISC" })).toEqual(["another, in holder@1.0.0 is under ISC, and comes without the text of it"])
})

test("a finished notice is refused when it is silent about a part, names what is not in the application or a place where nothing lies", () => {
  const { notice, finished } = application(["packed", id("MIT"), { LICENSE: MIT }], ["placed", id("MIT"), { LICENSE: MIT }, "document-assets/node_modules/placed"])
  expect(finished()).toEqual([])
  expect(finished(notice.replace("\npacked@1.0.0\n", "\n"))).toEqual(["does not name packed@1.0.0"])
  expect(finished(notice.replaceAll("The Rust standard library\n", ""))).toEqual(["names no crate of the program"])
  // As the one of the client before named them, which were in that one only.
  expect(finished(notice.replace("\npacked@1.0.0\n", "\nelectron@43.1.0\npacked@1.0.0\n"))).toEqual(["names electron@43.1.0, which is not in the application"])
  const place = "runtimes/engine/document-assets/node_modules/placed/LICENSE"
  expect(finished(notice.replace(place, "node_modules/placed/LICENSE"))).toEqual(["does not name placed@1.0.0"])
  expect(finished(notice.replace(place, `${place}.md`))).toEqual([`says that the licence of placed@1.0.0 lies in ${place}.md, and nothing does`])
  // The name alone tells nobody under which licence it is.
  const silent = (name: string) => [`names ${name}, and has neither the text of its licence nor the place of it`]
  const text = `\npacked@1.0.0\n\n${MIT}\n`
  expect(notice).toContain(text)
  for (const other of ["\npacked@1.0.0\n\n\n", "\npacked@1.0.0\n", "\npacked@1.0.0\n\nAll rights reserved.\n"]) expect(finished(notice.replace(text, other)), other).toEqual(silent("packed@1.0.0"))
  expect(finished(notice.replace(`placed@1.0.0: ${place}`, "placed@1.0.0"))).toEqual(silent("placed@1.0.0"))
  expect(finished(notice.replace("node@24.24.0: runtimes/engine/node/LICENSE", "node@24.24.0"))).toEqual(silent("node@24.24.0"))
})

test("every crate the bill lists stands in the notice, also our own and one that is in no program, and a finished notice is refused that leaves one out or has only its name", () => {
  const texts = programNotices([crate("linked", "MIT", { LICENSE: `${MIT} of linked` }), crate("own", "MIT", {}, null)], toolchain)
  const linked = [{ name: "linked", version: "1.0.0", source: REGISTRY }, { name: "own", version: "1.0.0" }]
  // As a Cargo.lock has them: another version of one that is linked, one that only builds, and a tool of our own.
  const billed = [...linked, { name: "linked", version: "2.0.0", source: REGISTRY }, { name: "builds", version: "1.0.0", source: REGISTRY }, { name: "own-tool", version: "1.0.0" }]
  otherCrates(billed, linked, texts)
  expect(told(`${texts}`)).toContainEqual([["linked 1.0.0"], `${MIT} of linked`])
  expect(told(`${texts}`)).toContainEqual([["own 1.0.0", "own-tool 1.0.0"], "A part of Code Puppy itself."])
  expect(told(`${texts}`)).toContainEqual([["builds 1.0.0", "linked 2.0.0"], expect.stringContaining("nothing of it is in the\napplication.")])

  const { notice, finished } = application()
  const whole = `${notice}${texts}`
  expect(finished(whole, billed)).toEqual([])
  expect(finished(whole.replace("\nlinked 1.0.0\n", "\n"), billed)).toEqual(["does not name linked 1.0.0"])
  expect(finished(whole.replace("\nown-tool 1.0.0\n", "\n"), billed)).toEqual(["does not name own-tool 1.0.0"])
  expect(finished(whole.replace(`\n${MIT} of linked\n`, "\n"), billed)).toEqual(["names linked 1.0.0, and has neither the text of its licence nor the place of it"])
})

test("whoever packs names the packages of which something is left in the file, and no other", async () => {
  const project = join(folder, "a project")
  const at = (name: string) => join(project, "node_modules", name)
  unpack(at("used"), "used", { "index.js": `export { default as words } from "./words.json"\nexport const used = () => "used"\n`, "words.json": `["one"]` }, { main: "index.js", license: "MIT" })
  unpack(at("@some/data"), "@some/data", { "list.json": `["two"]` })
  unpack(at("left-out"), "left-out", { "index.js": `export const other = () => "other"\n` }, { main: "index.js", sideEffects: false })
  // A folder in a package that says only how its modules are read.
  write(join(at("used"), "esm/package.json"), `{"type":"module"}`)
  write(join(at("used"), "esm/more.js"), `export const more = "more"\n`)
  write(join(project, "main.js"), `import { used, words } from "used"\nimport { more } from "used/esm/more.js"\nimport data from "@some/data/list.json"\nimport { other } from "left-out"\nconsole.log(used(), words, more, data)\n`)
  const { metafile } = await Bun.build({ entrypoints: [join(project, "main.js")], target: "node", metafile: true })
  const names = [{ name: "@some/data", version: "1.0.0" }, { name: "used", version: "1.0.0", license: "MIT" }]
  expect(packedByBun(metafile!)).toEqual(names)
  // As Windows writes the same paths.
  expect(packagesOf(["@some/data/list.json", "used/index.js", "used/esm/more.js"].map((file) => at(file).replaceAll("/", "\\")))).toEqual(names)
  const modules = Object.fromEntries(([["@some/data/list.json", 7], ["used/index.js?commonjs-es-import", 20], ["used/esm/more.js", 9], ["left-out/index.js", 0]] as const).map(([file, renderedLength]) => [`\0${at(file)}`, { renderedLength }]))
  expect(packedByRollup([{ modules: { ...modules, "\0commonjsHelpers.js": { renderedLength: 90 }, [join(project, "main.js")]: { renderedLength: 40 } } }])).toEqual(names)
})

test("of what a publisher had packed before, a library is of the version the file says, and a file that says none any more ends the build with its name", () => {
  const file = join(folder, "packed before", "viewer.worker.js")
  const installed = [{ name: "jszip", version: "3.10.2", license: "(MIT OR GPL-3.0-or-later)" }, { name: "pako", version: "1.0.11", license: "(MIT AND Zlib)" }]
  const says = { jszip: /JSZip v(?<version>[\d.]+) - / }
  write(file, "/*!\n\nJSZip v3.10.1 - A JavaScript class for generating and reading zip files\n*/")
  expect(asPackedIn(file, installed, says)).toEqual([{ ...installed[0]!, version: "3.10.1", installed: "3.10.2" }, installed[1]!])
  write(file, "/*!\n\nJSZip v3.10.2 - A JavaScript class for generating and reading zip files\n*/")
  expect(asPackedIn(file, installed, says)).toEqual(installed)
  write(file, "/* a new form of it */")
  expect(() => asPackedIn(file, installed, says)).toThrow("viewer.worker.js does not say any more which jszip is in it")
})

test("the source map of a packed file names what is in it by the version the publisher had, and a source of nobody ends the build", () => {
  const at = (folder: string, file: string) => `../../../node_modules/.pnpm/${folder}/node_modules/${file}`
  const installed = [{ name: "@some/shapes", version: "3.0.1", license: "ISC" }, { name: "array", version: "2.12.1", license: "BSD-3-Clause" }, { name: "array", version: "3.2.5", license: "ISC" }, { name: "asked-for", version: "1.0.0", license: "MIT" }]
  const sources = ["../src/diagram.ts", "../../../src/language/ast.ts", at("@some+shapes@3.0.0_array@3.2.4", "@some/shapes/src/line.js"), at("@some+shapes@3.0.0_array@3.2.4", "@some/shapes/src/arc.js"), at("array@2.12.1", "array/max.js"), at("array@3.2.4", "array/max.js"), at("own-tool@4.3.0", "own-tool/index.js")]
  expect(packedBySources(sources, installed, { "own-tool": "MIT" })).toEqual([
    { name: "@some/shapes", version: "3.0.0", license: "ISC", installed: "3.0.1" },
    installed[1]!,
    { name: "array", version: "3.2.4", license: "ISC", installed: "3.2.5" },
    { name: "own-tool", version: "4.3.0", license: "MIT" },
  ])
  expect(() => packedBySources(sources, installed, {})).toThrow("own-tool/index.js was packed before, and nobody says whose it is and under what licence")
  expect(() => packedBySources(["webpack://LIB/src/uri.ts"], installed, {})).toThrow("webpack://LIB/src/uri.ts was packed before")
})

test.if(Boolean(Bun.which("cargo")))("what is linked is what the program needs on its system as it is released, and nothing that only builds or tests it", () => {
  const workspace = join(folder, "a workspace")
  const member = (name: string, manifest = "") => {
    write(join(workspace, name, "Cargo.toml"), `[package]\nname = "${name}"\nversion = "1.0.0"\nedition = "2021"\n${manifest}`)
    write(join(workspace, name, "src/lib.rs"), "")
  }
  const needs = (kind: string, name: string, more = "") => `[${kind}.${name}]\npath = "../${name}"\n${more}`
  write(join(workspace, "Cargo.toml"), `[workspace]\nresolver = "2"\nmembers = ["program"]\n`)
  member("program", [
    needs("dependencies", "needed"),
    needs("dependencies", "asked-for", "optional = true\n"),
    needs(`target.'cfg(target_os = "macos")'.dependencies`, "of-macos"),
    needs("target.'cfg(windows)'.dependencies", "of-windows"),
    needs("build-dependencies", "builds"),
    needs("dev-dependencies", "tests"),
  ].join(""))
  member("needed", needs("dependencies", "below"))
  for (const name of ["asked-for", "of-macos", "of-windows", "builds", "tests", "below"]) member(name)
  // The compiler is where the real home has it. What cargo keeps goes into the folder of this case.
  const env = { RUSTUP_HOME: join(realEnv().HOME, ".rustup"), ...process.env, CARGO_HOME: join(folder, "cargo"), CARGO_NET_OFFLINE: "true" }
  execFileSync("cargo", ["generate-lockfile"], { cwd: workspace, env, stdio: ["ignore", "ignore", "pipe"] })
  const asked = `import { linkedCrates } from ${JSON.stringify(join(import.meta.dir, "notices.ts"))}
    console.log(JSON.stringify(linkedCrates(${JSON.stringify(workspace)}, "program", "aarch64-apple-darwin").map((crate) => crate.name).sort()))`
  const { status, stdout, stderr } = spawnSync(process.execPath, ["-e", asked], { env, encoding: "utf8" })
  expect(status, stderr).toBe(0)
  expect(JSON.parse(stdout)).toEqual(["below", "needed", "of-macos", "program"])
})
