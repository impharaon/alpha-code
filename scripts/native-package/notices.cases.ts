// What the notice of a package says of the program, over crates and a compiler that are made up here and lie as cargo and rustup put
// theirs. `scripts/native-architecture/gates.test.ts` runs it. The store of whoever runs it is not read, and no network is asked.
import { afterAll, expect, test } from "bun:test"
import { execFileSync, spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { realEnv } from "../test-isolation/env"
import { noticeProblems } from "./candidate"
import { programNotices, type Crate } from "./notices"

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
  const notice = programNotices([
    crate("one", "MIT", { LICENSE: `${MIT} of both`, "src/license.rs": "no licence" }),
    // The same words, in other lines.
    crate("two", "MIT/Apache-2.0", { "LICENSE-MIT": `  ${MIT}\r\n  of both\r\n` }),
    crate("psl", "MIT/Apache-2.0", { LICENSE: `${MIT} of both` }),
    crate("rune-text-fonts", "MIT AND OFL-1.1", { "assets/Inter-LICENSE.txt": OFL }, repository, `${checkout}/crates/rune-text-fonts`),
    crate("rune-unicode", "MIT", {}, repository, `${checkout}/crates/rune-unicode`),
    // One of the workspace, which needs no text for itself.
    crate("own", "MIT", { "assets/lucide-LICENSE.txt": "the licence of the icons" }, null),
  ], toolchain)
  expect(told(notice)).toEqual([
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
  expect(noticeProblems(notice)).toEqual([])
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
