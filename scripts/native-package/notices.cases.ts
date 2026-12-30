// What the notice of a package says of what is in it, over crates, packages and a compiler that are made up here and lie as cargo, bun and
// rustup put theirs. `scripts/native-architecture/gates.test.ts` runs it. The stores of whoever runs it are not read, and no network is asked.
import { afterAll, expect, test } from "bun:test"
import { execFileSync, spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { realEnv } from "../test-isolation/env"
import { packedByBun, packedByRollup } from "../../packages/ext/scripts/packed"
import { ENGINE_DIRECTORY } from "./candidate"
import { applicationNotice, noticeProblems, programNotices, type Crate } from "./notices"
import type { License } from "./sbom"
import type { Part } from "./services"

const folder = realpathSync(mkdtempSync(join(tmpdir(), "notices-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))
const write = (file: string, text: string) => {
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, text)
}

const MIT = "Permission is hereby granted, free of charge, to any person"
const APACHE = "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION"
const [OFL, UNICODE] = ["SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007", "UNICODE LICENSE V3"]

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
  for (const [licence, text] of [["Apache-2.0", APACHE], ["MIT", `${MIT}, as the compiler has it`], ["Unicode-3.0", UNICODE]] as const) write(join(documents, "licenses", `${licence}.txt`), text)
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
    // One of the workspace, which needs no text for itself.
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

/** Writes a package of npm to the version 1.0.0 with `files` into `at`. */
const unpack = (at: string, name: string, files: Record<string, string>, more: object = {}) => {
  for (const [file, text] of Object.entries({ "package.json": JSON.stringify({ name, version: "1.0.0", ...more }), ...files })) write(join(at, file), text)
}
let stores = 0
/** An engine, and beside it the store its packed packages came from: `parts` are of the bill, each with what was unpacked of it. */
function application(...parts: [name: string, licence: License | undefined, files: Record<string, string>, at?: string, more?: object][]) {
  const base = join(folder, `application ${stores++}`)
  const [engine, store] = [join(base, "engine"), join(base, "store")]
  write(join(engine, "node/LICENSE"), `Node.js: ${MIT}`)
  mkdirSync(store, { recursive: true })
  const made = parts.map(([name, licence, files, at, more]): Part => {
    // As bun names the folder of a package that was installed beside others it wants.
    unpack(at ? join(engine, at) : join(store, `${name.replace("/", "+")}@1.0.0+0123456789abcdef/node_modules`, name), name, files, more)
    return { component: { type: "library", "bom-ref": `pkg:npm/${name}@1.0.0`, name, version: "1.0.0", licenses: licence ? [licence] : [] }, ...(at ? { at } : {}) }
  })
  const facts = { node: "24.24.0", engine: "2.6.7", components: made.map(({ component }) => component) }
  const paths = new Set([...new Bun.Glob("**/*").scanSync({ cwd: engine })].map((file) => `${ENGINE_DIRECTORY}/${file}`))
  const { notice, problems, askMore } = applicationNotice(programNotices([], toolchain), engine, facts, made, { toolchain, store })
  return { notice, problems, askMore, finished: (text = notice) => noticeProblems(text, facts, paths).map((said) => said.replace("Contents/Resources/NOTICE.txt: ", "")) }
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
  expect(told(notice)).toContainEqual([["The Rust standard library", "bare@1.0.0"], APACHE])
  // The engine is made from OpenCode, and one file of that from another work.
  expect(told(notice)).toContainEqual([["opencode@2.6.7"], expect.stringContaining("Copyright (c) 2025 opencode")])
  expect(told(notice)).toContainEqual([["partial-json, in opencode@2.6.7"], expect.stringContaining("Copyright (c) 2023 Promplate Dev Team")])
  expect(notice.split("\n").filter((line) => line.includes(": runtimes/engine/"))).toEqual([
    "@placed/library@1.0.0: runtimes/engine/document-assets/node_modules/@placed/library/LICENSE.md",
    "node@24.24.0: runtimes/engine/node/LICENSE",
    "placed-python@1.0.0: runtimes/engine/office-runtime/placed_python-1.0.0.dist-info/licenses/BUILD/openjpeg.txt",
  ])
  expect(finished()).toEqual([])
})

test("a packed library without a text ends the build with its name, and one whose licence asks for more than a notice is told to whoever builds", () => {
  const { problems, askMore, finished } = application(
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
  expect(askMore).toEqual([
    "copyleft@1.0.0 is under MIT AND LGPL-2.1-or-later, which is not known to ask for a notice only",
    "placed-copyleft@1.0.0 is under GNU Lesser General Public License v3 (LGPLv3), which is not known to ask for a notice only",
    "see-there@1.0.0 is under SEE LICENSE IN README.md, which is not known to ask for a notice only",
  ])
  expect(problems).toEqual([
    "copyleft-silent@1.0.0 is under GPL-3.0-only, and comes without the text of it",
    "half@1.0.0 is under MIT AND OFL-1.1, and comes without the text of it",
    "placed-says-nothing@1.0.0 does not say what its licence is",
    "placed-silent@1.0.0 is under ISC, and comes without the text of it",
    "says-nothing@1.0.0 does not say what its licence is",
    "silent@1.0.0 is under MIT, and comes without the text of it",
  ])
  // Neither is left out of the notice where a text is there. What has none cannot be named with one.
  expect(finished()).toEqual(["does not name silent@1.0.0", "does not name copyleft-silent@1.0.0", "does not name placed-silent@1.0.0"])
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
  const modules = Object.fromEntries(([["@some/data/list.json", 7], ["used/index.js?commonjs-es-import", 20], ["used/esm/more.js", 9], ["left-out/index.js", 0]] as const).map(([file, renderedLength]) => [`\0${at(file)}`, { renderedLength }]))
  expect(packedByRollup([{ modules: { ...modules, "\0commonjsHelpers.js": { renderedLength: 90 }, [join(project, "main.js")]: { renderedLength: 40 } } }])).toEqual(names)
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
