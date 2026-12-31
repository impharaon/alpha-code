#!/usr/bin/env bun
// The notice of a package: whose work is in it, and under what licence. What became a part of a program or of a script has its text here:
// every crate that is linked into the desktop program and into the Rust AI SDK, whether it came from a registry or out of a repository,
// the fonts, drawings and data they build in, the library of Rust, and every package of npm that was packed into a file of the engine or
// of a page. Each text is there once, under the names of all it covers. A crate that is in the bill and in no program is named, and why. What
// lies in the application as its publisher made it brings its text along, and the notice names the place. What he built into a file of his and
// speaks of nowhere beside it is named by `INSIDE`. The way is that of upstream's `packages/cli-rs/script/notices.ts`, which is bound to its
// own program.
//
//   bun scripts/native-package/notices.ts --out <file> [--build native267RustAi] [--engine <a folder `engine` as a candidate has it>]
//
// writes it to a file, for whoever wants to read it without building a candidate; without an engine, the part about the crates.
//
// The texts are those of what was unpacked to build from. For a package that has none, `licences` beside this file is asked, and no other place:
// what comes without its text ends the build with its name. So does what is under a licence that asks for more than to be named, unless
// `WITH_SOURCE` says how that is met.
import { execFileSync } from "node:child_process"
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { basename, dirname, join, posix, relative } from "node:path"
import { parseArgs } from "node:util"
import { classes } from "../native-architecture/baseline/rust-workspaces.json"
import { bundleFiles } from "./bundle-files"
import { BUILDS, ENGINE_VERSION, SHIPPED, type BuildId } from "./builds"
import { DESKTOP_CRATE, ENGINE_DIRECTORY, NOTICE_FILE } from "./candidate"
import { NODE_VERSION } from "./node-runtime"
import { billedCrates, billedLocks, type Component, type License, type RuntimeManifest } from "./sbom"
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
  "bzip2-1.0.6": /The origin of this software must not be misrepresented.*endorse or promote/,
  "CC-BY-3.0": /creativecommons\.org\/licenses\/by\/3\.0/,
  "CC0-1.0": /CC0 1\.0 Universal|creativecommons\.org\/publicdomain\/zero\/1\.0/,
  "CDLA-Permissive-2.0": /Community Data License Agreement/,
  dtoa: /Permission to use, copy, modify, and distribute this software for any (\* )?purpose without fee/,
  HPND: /Permission to use, copy, modify, and distribute this software and its documentation for any purpose and without fee.*appear in supporting documentation/,
  ISC: /Permission to use, copy, modify/,
  MIT: /Permission is hereby granted, free of charge/,
  "MIT-CMU": /Permission to use, copy, modify,? and distribute this software and its documentation for any purpose and without fee/,
  "OFL-1.1": /SIL OPEN FONT LICENSE Version 1\.1/,
  "OLDAP-2.8": /The OpenLDAP Public License Version 2\.8/,
  "PSF-2.0": /PYTHON SOFTWARE FOUNDATION LICENSE VERSION 2/,
  "Spencer-99": /Redistribution and use in source and binary forms -- with or without modification -- are permitted for any purpose/,
  TCL: /existing copyright notices are retained in all copies and that this notice is included verbatim in any distributions/,
  "Unicode-3.0": /UNICODE LICENSE V3/,
  "Unicode-DFS-2016": /Permission is hereby granted, free of charge, to any person obtaining a copy of the Unicode data files/,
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

/** The text of a package that comes without one, and what is said beside it: where it is from. */
export interface KeptText {
  file: string
  from: string
}
const [VSCODE, TYPEFOX] = [
  { file: "licences/vscode.txt", from: "From the file License.txt of vscode-languageserver-protocol 3.17.5, which is of the same holder. Its files speak of that licence." },
  { file: "licences/typefox.txt", from: "Its files name these holders, and say that they are under the terms of the MIT License. This is the text of that licence in its standard form." },
]
/**
 * By the package, in the version it was looked up for. What a package holds of another one whose version nobody says is named with that
 * package, `<what>, in <package>`.
 */
export const KEPT: Readonly<Record<string, KeptText>> = {
  // What it has for one system only is a package of its own, and has the text from here.
  "@ff-labs/fff-node@0.10.5": {
    file: "licences/fff.txt",
    from: "From https://github.com/dmtrKovalenko/fff/blob/459ebcdbdba094843fe5339a1a7f7dae4ced2d82/LICENSE, which is its tag v0.10.5.",
  },
  "@npmcli/agent@4.0.2": {
    file: "licences/npmcli-agent.txt",
    from: "Neither the package nor its repository (npm/agent at db7852869c) has a licence file. Its package.json says ISC, author GitHub Inc. This is\nthe text of that licence in its standard form, with that holder.",
  },
  // What the publisher of Mermaid packed into it, and asks nobody to install (`packages/ext/scripts/build-drawing-page.ts`).
  "js-yaml@4.3.0": { file: "licences/js-yaml.txt", from: "From the file LICENSE of js-yaml 4.3.2, which is the same in 4.1.1." },
  "langium@4.2.1": TYPEFOX!,
  "chevrotain-allstar@0.3.1": TYPEFOX!,
  "vscode-jsonrpc@8.2.0": VSCODE!,
  "vscode-languageserver-protocol@3.17.5": VSCODE!,
  "vscode-languageserver-textdocument@1.0.12": VSCODE!,
  "vscode-languageserver-types@3.17.5": VSCODE!,
  "vscode-uri, in @mermaid-js/parser@1.2.1": VSCODE!,
  "path-browserify, in @mermaid-js/parser@1.2.1": { file: "licences/path-browserify.txt", from: "From the head of its index.js." },
}

/** An archive with source, as whoever made it offers it, and as it is offered beside the application. */
export interface SourceArchive {
  file: string
  from: string
  sha256: string
}
/** Something under a licence that asks for its source as well: the notice has the licence in full, and says where the source is. */
export interface WithSource {
  /** The part of the bill it is, or lies in, of exactly the version its source was looked up for. */
  part: string
  /** What it is, when it is not that part itself. */
  what?: string
  /** Where the texts of its licence lie in the engine, and which one the compiler brings along. The words have the address of any other. */
  texts?: readonly string[]
  standard?: string
  /** The files in the engine that are its source or that it is linked into. What is fetched later has none. */
  at?: string
  /** Words that are in those files for as long as it is linked into them. */
  mark?: string
  words: string
  /** The source that has to be had from the place the application is from. No release is offered without it (`scripts/native-release/offered.ts`). */
  archives?: readonly SourceArchive[]
}
/** Where what is installed in the Python for documents lies. */
const SITE = "office-runtime/lib/python3.11/site-packages"
/** The files into which their publishers linked the most: what finds files, and what understands speech. */
const [SEARCHED, SPEECH] = ["assets/@ff-labs/fff-bin-darwin-arm64/libfff_c.dylib", "video-mcp/node_modules/sherpa-onnx-darwin-arm64/libsherpa-onnx-c-api.dylib"]
/** What of that stays in the application. Only the first is a part of its own, so whoever reads of another one names it here. */
export const WITH_SOURCE: readonly WithSource[] = [
  {
    part: "autocommand@2.2.2",
    texts: [`${SITE}/setuptools/_vendor/autocommand-2.2.2.dist-info/LICENSE`],
    // Its own text is an addition to this one.
    standard: "GPL-3.0-or-later",
    at: `${SITE}/setuptools/_vendor/autocommand/*.py`,
    words: `Under the GNU Lesser General Public License, version 3. These files are its source. What is put in their place runs in their stead, once the
folder __pycache__ beside them is taken away: Python makes that anew.`,
  },
  {
    part: "reportlab@5.0.0",
    what: "Dark Garden 1.1",
    texts: [`${SITE}/reportlab/fonts/DarkGarden-copying.txt`, `${SITE}/reportlab/fonts/DarkGarden-copying-gpl.txt`],
    at: `${SITE}/reportlab/fonts/DarkGarden.sfd`,
    words: `A font under the GNU General Public License, version 2 or any later one, with an exception for the documents it is embedded in. This file is its
source, which FontForge opens. DarkGardenMK.pfb and DarkGardenMK.afm beside it are made from it, and others can be put in their place.`,
  },
  {
    part: "lxml@6.1.3",
    what: "libiconv 1.18",
    texts: ["video-mcp/licenses/ffmpeg-LGPL2.1.txt"],
    at: `${SITE}/lxml/{etree,objectify}.*.so`,
    words: `Under the GNU Lesser General Public License, version 2.1. It is linked into these files of lxml. What is built from the source of the two,
with a libiconv that was changed or another one, can be put in their place.`,
    archives: [
      { file: "libiconv-1.18.tar.gz", from: "https://ftp.gnu.org/gnu/libiconv/libiconv-1.18.tar.gz", sha256: "3b08f5f4f9b4eb82f151a7040bfd6fe6c6fb922efe4b1659c66ea933276965e8" },
      {
        file: "lxml-6.1.3.tar.gz",
        from: "https://files.pythonhosted.org/packages/23/ad/28ecd7cb894d172f3c9c80a075eeeb2017ac62e3632cee05a5f9493547eb/lxml-6.1.3.tar.gz",
        sha256: "45222d94ddd511536f3b2f7d9deae3b2339b4ce0f075f1ca25703b07cad9dd21",
      },
    ],
  },
  {
    part: "@ff-labs/fff-bin-darwin-arm64@0.10.5",
    what: "LibXDiff",
    texts: ["video-mcp/licenses/ffmpeg-LGPL2.1.txt"],
    at: SEARCHED,
    mark: "_xdl_prepare_ctx",
    words: `Under the GNU Lesser General Public License, version 2.1 or any later one. It is a part of libgit2, which is linked into this file of fff. What
is built from the source of the two, with a LibXDiff that was changed or another one, can be put in its place.`,
    archives: [
      { file: "libgit2-sys-0.18.7+1.9.6.crate", from: "https://static.crates.io/crates/libgit2-sys/libgit2-sys-0.18.7+1.9.6.crate", sha256: "23c7391e4b9f4ffab1a624223cc1d7385ff9a678f490768add717de7ea2f4d89" },
      { file: "fff-0.10.5.tar.gz", from: "https://github.com/dmtrKovalenko/fff/archive/459ebcdbdba094843fe5339a1a7f7dae4ced2d82.tar.gz", sha256: "605d997abc090b337b2c78e20a85bad910a0bf0f53d5e452ca2805eb5bf8620b" },
    ],
  },
  {
    part: "sherpa-onnx-darwin-arm64@2.0.3",
    what: "Eigen 5.0.1",
    at: SPEECH,
    mark: "N5Eigen",
    words: `Under the Mozilla Public License, version 2.0, whose text is at https://mozilla.org/MPL/2.0/
It is linked into this file of sherpa-onnx as it was released.
Its source: https://gitlab.com/libeigen/eigen/-/archive/5.0.1/eigen-5.0.1.tar.gz`,
  },
  {
    part: "libreoffice@26.8.3",
    words: `Under the Mozilla Public License, version 2.0, whose text is at https://mozilla.org/MPL/2.0/
What is fetched is the image The Document Foundation made of it, with the texts of all its licences in it.
Its source: https://download.documentfoundation.org/libreoffice/src/26.8.3/`,
  },
]
/** What stands below the name and the places of one. */
const explanation = ({ words, archives = [] }: WithSource) =>
  [words, ...(archives.length > 0 ? ["The source lies beside the download of this version of the application:", ...archives.map(({ file, from }) => `${file}, which is from ${from}`)] : [])].join("\n")

/** What a publisher built into a file of his. */
export interface Built {
  what: string
  /** Words that are in the file for as long as this is, and that say its version where the file does. */
  mark: string
  /** As SPDX calls it, and nothing for what has no name there. */
  licence?: string
  /** The text of that. Without one it is the one of `STANDARD`, which names nobody. */
  text?: KeptText
}
/** A file with something in it that its publisher speaks of nowhere beside it. */
export interface Filled {
  /** The part of the bill it is of, in exactly the version it was looked into. */
  part: string
  /** The digest of the archive that part is from, when its version alone does not say what was built in. */
  archive?: string
  /** Where it lies in the engine. `packed` is the file in it when it is an archive itself. */
  at: string
  packed?: string
  holds: readonly Built[]
}
const taken = (name: string, from: string): KeptText => ({ file: `licences/${name}.txt`, from: `From ${from}.` })
const [PYTHON_SOURCE, TCL_SOURCE, TK_SOURCE] = ["https://www.python.org/ftp/python/3.11.15/Python-3.11.15.tar.xz", "https://prdownloads.sourceforge.net/tcl/tcl9.0.3-src.tar.gz", "https://prdownloads.sourceforge.net/tcl/tk9.0.3-src.tar.gz"]
const OF_CPYTHON = taken("cpython", `the file Doc/license.rst of ${PYTHON_SOURCE}, which says it of the code of others in this file`)
const OF_FILES = taken("cpython-files", `the heads of these files in ${PYTHON_SOURCE}`)
const OF_LIBGIT2 = taken("libgit2", "the file libgit2/COPYING of https://static.crates.io/crates/libgit2-sys/libgit2-sys-0.18.7+1.9.6.crate")
/**
 * No tool finds these, so whoever reads of one names it here. They were found in the lists of the publishers (`pythonbuild/downloads.py` and
 * `cpython-unix` of python-build-standalone 20260310, and `cmake` of sherpa-onnx 2.0.3), and in the heads of the sources. What asks for its source as
 * well stands in `WITH_SOURCE`. Not told of yet are the crates of Rust in uv, cua-driver, ripgrep, pydantic_core, opencode-pty, fff, ffi-rs and
 * photon: nothing beside those says which they are.
 */
export const INSIDE: readonly Filled[] = [
  {
    part: "cpython@3.11.15",
    archive: "96842b1451580427d724500306f39466941f9cba2fc03a1de6f27016d899a764",
    // The libedit, the ncurses and the zlib it uses are those of macOS.
    at: "office-runtime/lib/libpython3.11.dylib",
    holds: [
      { what: "OpenSSL 3.5.5", mark: "OpenSSL 3.5.5 27 Jan 2026", licence: "Apache-2.0" },
      // It is in the public domain.
      { what: "SQLite 3.50.4", mark: "2025-07-30 19:33:53 4d8adfb30e03f9cf27f800a2c1ba3c48fb4ca1b08b0f5ed59a4d5ecbf45e20a3", text: taken("sqlite", "https://github.com/astral-sh/python-build-standalone/blob/20260310/LICENSE.sqlite.txt") },
      { what: "bzip2 1.0.8", mark: "1.0.8, 13-Jul-2019", licence: "bzip2-1.0.6", text: taken("bzip2", "the file LICENSE of https://astral-sh.github.io/mirror/files/bzip2-1.0.8.tar.gz") },
      { what: "Expat 2.6.3", mark: "expat_2.6.3", licence: "MIT", text: taken("expat", "the file COPYING of https://github.com/libexpat/libexpat/releases/download/R_2_6_3/expat-2.6.3.tar.xz") },
      { what: "liblzma 5.8.1", mark: "\0" + "5.8.1\0", licence: "0BSD", text: taken("liblzma", "the file COPYING.0BSD of https://github.com/tukaani-project/xz/releases/download/v5.8.1/xz-5.8.1.tar.gz") },
      { what: "libffi 3.4.6", mark: "_ffi_call_SYSV", licence: "MIT", text: taken("libffi", "the file LICENSE of https://github.com/libffi/libffi/releases/download/v3.4.6/libffi-3.4.6.tar.gz") },
      { what: "libuuid 1.0.3", mark: "/var/lib/libuuid/clock.txt", licence: "BSD-3-Clause", text: taken("libuuid", "the head of gen_uuid.c in https://sourceforge.net/projects/libuuid/files/libuuid-1.0.3.tar.gz") },
      { what: "mpdecimal 4.0.0", mark: "\0" + "4.0.0\0NaN\0", licence: "BSD-2-Clause", text: taken("mpdecimal", "the file COPYRIGHT.txt of https://www.bytereef.org/software/mpdecimal/releases/mpdecimal-4.0.0.tar.gz") },
      // What CPython itself took over.
      { what: "BLAKE2", mark: "_PyBlake2_blake2b_compress", licence: "CC0-1.0" },
      { what: "tiny_sha3", mark: "_sha3_keccakf", licence: "MIT", text: taken("tiny-sha3", `the file Modules/_sha3/LICENSE of ${PYTHON_SOURCE}`) },
      { what: "Mersenne Twister", mark: "_init_by_array", licence: "BSD-3-Clause", text: OF_CPYTHON },
      { what: "The interface to kqueue", mark: "select.kqueue", licence: "BSD-2-Clause", text: OF_CPYTHON },
      { what: "SipHash24", mark: "_siphash13", licence: "MIT", text: OF_CPYTHON },
      { what: "strtod and dtoa", mark: "__Py_dg_dtoa", licence: "dtoa", text: OF_CPYTHON },
      { what: "cfuhash", mark: "__Py_hashtable_new", licence: "BSD-3-Clause", text: OF_CPYTHON },
      { what: "The code of Sun Microsystems in audioop", mark: "_st_14linear2ulaw", text: OF_CPYTHON },
      // Each of these has words of its own for its licence.
      { what: "The interface to curses", mark: "_PyInit__curses", text: OF_FILES },
      { what: "The interface to locales", mark: "_PyInit__locale", text: OF_FILES },
      { what: "The interface to syslog", mark: "_PyInit_syslog", text: OF_FILES },
      { what: "The strings of Secret Labs", mark: "_PyUnicode_New", text: OF_FILES },
      { what: "getopt", mark: "__PyOS_GetOpt", text: OF_FILES },
      {
        what: "Tables made from the Unicode Character Database 14.0.0",
        mark: "unidata_version\0" + "14.0.0\0",
        licence: "Unicode-DFS-2016",
        text: taken("unicode-14", "https://github.com/unicode-org/icu/blob/release-70-1/icu4c/LICENSE, which is of the same version of that"),
      },
    ],
  },
  {
    part: "cpython@3.11.15",
    at: "office-runtime/lib/libtcl9.0.dylib",
    holds: [
      { what: "Tcl 9.0.3", mark: "9.0.3+a527703e8829e0c3d27188dff72627dc0914d9c0cc9d4acfac297b78fff01081", licence: "TCL", text: taken("tcl", `the file license.terms of ${TCL_SOURCE}`) },
      { what: "zlib 1.3.1", mark: "deflate 1.3.1 Copyright 1995-2024 Jean-loup Gailly and Mark Adler", licence: "Zlib", text: taken("zlib", `the file compat/zlib/LICENSE of ${TCL_SOURCE}`) },
      { what: "LibTomMath", mark: "_TclBN_mp_add", licence: "Unlicense", text: taken("libtommath", `the file libtommath/LICENSE of ${TCL_SOURCE}`) },
      { what: "The code of NetBSD for files", mark: "_TraverseUnixTree", licence: "BSD-3-Clause", text: taken("netbsd", `the head of unix/tclUnixFCmd.c in ${TCL_SOURCE}`) },
      { what: "Tables made from the Unicode Character Database 17.0.0", mark: "_groupMap", licence: "Unicode-3.0", text: taken("unicode-17", "https://github.com/unicode-org/icu/blob/release-78.1/LICENSE, which is of the same version of that") },
      { what: "The regular expressions of Henry Spencer", mark: "reg version 0.8", licence: "Spencer-99", text: taken("spencer-regex", `the head of generic/regcomp.c in ${TCL_SOURCE}`) },
    ],
  },
  {
    part: "cpython@3.11.15",
    at: "office-runtime/lib/libtcl9tk9.0.dylib",
    holds: [
      { what: "Tk 9.0.3", mark: "9.0.3+f13be8dce814294f9e34b1380fe1e6a1f864ec6164fb4941883dce00922cf763", licence: "TCL", text: taken("tk", `the file license.terms of ${TK_SOURCE}`) },
      { what: "NanoSVG", mark: "_nsvg__flattenCubicBez", licence: "Zlib", text: taken("nanosvg", `the head of generic/nanosvg.h in ${TK_SOURCE}`) },
      { what: "The code of giftoppm", mark: "GIF87a\0GIF89a", licence: "HPND", text: taken("giftoppm", `the head of generic/tkImgGIF.c in ${TK_SOURCE}`) },
    ],
  },
  {
    part: "cpython@3.11.15",
    at: "office-runtime/lib/itcl4.3.5/*.dylib",
    holds: [{ what: "itcl 4.3.5", mark: "4.3.5+8f4ea188d4a2fdb15df2dbb34e8528cb7d9292e409132db39bb10f31e75f4fc3", licence: "TCL", text: taken("itcl", `the file pkgs/itcl4.3.5/license.terms of ${TCL_SOURCE}`) }],
  },
  {
    part: "cpython@3.11.15",
    at: "office-runtime/lib/thread3.0.4/*.dylib",
    holds: [
      { what: "Thread 3.0.4", mark: "3.0.4+29788e814b15a0083c16cfa1a157ba38e32a9d3763edcfd6f75ddeec098c7194", licence: "TCL", text: taken("tcl-thread", `the file pkgs/thread3.0.4/license.terms of ${TCL_SOURCE}`) },
      { what: "The keyed lists of TclX", mark: "_TclX_KeyedListGet", text: taken("tclx-keyed-lists", `the head of pkgs/thread3.0.4/generic/tclXkeylist.c in ${TCL_SOURCE}`) },
    ],
  },
  {
    part: "sherpa-onnx-darwin-arm64@2.0.3",
    at: SPEECH,
    holds: [
      ...([
        ["kaldifst 1.9.0", "_deps/kaldifst-src/"],
        ["kaldi-decoder 0.4.0", "_deps/kaldi_decoder-src/"],
        ["kaldi-hmm-gmm 1.2.1", "_deps/kaldi_hmm_gmm-src/"],
        ["kaldi-native-fbank 1.23.1", "_deps/kaldi_native_fbank-src/"],
        ["kaldi_native_io 1.23.2", "_deps/kaldi_native_io-src/"],
        ["OpenFst 1.8.5, Copyright 2005-2026 Google LLC", "_deps/openfst-src/"],
        ["simple-sentencepiece 0.7", "_deps/simple-sentencepiece-src/"],
        ["The tokenizer of CATT", "TashkeelTokenizer"],
      ] as const).map(([what, mark]) => ({ what, mark, licence: "Apache-2.0" })),
      { what: "Darts-clone", mark: "N5Darts15DoubleArrayImpl", licence: "BSD-2-Clause", text: taken("darts-clone", "the head of ssentencepiece/csrc/darts.h in https://github.com/pkufool/simple-sentencepiece/archive/refs/tags/v0.7.tar.gz") },
      { what: "ThreadPool", mark: "_ZN10ThreadPool", licence: "Zlib", text: taken("threadpool", "the head of ssentencepiece/csrc/threadpool.h in https://github.com/pkufool/simple-sentencepiece/archive/refs/tags/v0.7.tar.gz") },
      { what: "The file buffer of libc++", mark: "N8kaldifst13basic_filebuf", licence: "MIT OR NCSA", text: taken("libcxx-filebuf", "the end of kaldifst/csrc/basic-filebuf.h in https://github.com/k2-fsa/kaldifst/archive/refs/tags/v1.9.0.tar.gz") },
      { what: "JSON for Modern C++ 3.12.0", mark: "json_abi_v3_12_0", licence: "MIT", text: taken("nlohmann-json", "https://github.com/nlohmann/json/blob/v3.12.0/README.md") },
      { what: "KISS FFT", mark: "_knf_kiss_fftr", licence: "BSD-3-Clause", text: taken("kissfft", "the files COPYING and LICENSES/BSD-3-Clause of https://github.com/mborgerding/kissfft/archive/febd4caeed32e33ad8b2e0bb5ea77542c40f18ec.zip") },
      { what: "hclust-cpp 2026-02-25", mark: "N14fastclustercpp", licence: "BSD-2-Clause", text: taken("hclust-cpp", "https://github.com/csukuangfj/hclust-cpp/blob/2026-02-25/LICENSE") },
      { what: "utf8proc 2.12.0", mark: "_sherpa_onnx_utf8proc_iterate", licence: "MIT", text: taken("utf8proc", "https://github.com/JuliaStrings/utf8proc/blob/v2.12.0/LICENSE.md") },
      { what: "Supertonic", mark: "OfflineTtsSupertonicImpl", licence: "MIT", text: taken("supertonic", "https://github.com/Supertone-Inc/supertonic/blob/1e9799e964ea4c0dad7cde993b65c3c813a7b373/LICENSE. The version it was taken from is said nowhere") },
    ],
  },
  {
    part: "@fugood/node-whisper-darwin-arm64@1.1.3",
    at: "video-mcp/node_modules/@fugood/node-whisper-darwin-arm64/index.node",
    holds: [
      { what: "miniaudio 0.11.24", mark: "_ma_dr_wav_alaw_to_f32", licence: "Unlicense OR MIT-0", text: taken("miniaudio", "the end of https://github.com/ggml-org/whisper.cpp/blob/978113305b2ead22249b881deafa131dc8884911/examples/miniaudio.h") },
      { what: "stb_vorbis 1.22", mark: "_stb_vorbis_open_memory", licence: "MIT OR Unlicense", text: taken("stb-vorbis", "the end of https://github.com/ggml-org/whisper.cpp/blob/978113305b2ead22249b881deafa131dc8884911/examples/stb_vorbis.c") },
    ],
  },
  {
    part: "ejs yt_dlp_ejs-0.8.0.dist-info/licenses/LICENSE",
    at: "video-mcp/wheels/yt_dlp_ejs-0.8.0-py3-none-any.whl",
    packed: "yt_dlp_ejs/yt/solver/lib.min.js",
    holds: [
      { what: "meriyah 6.1.4", mark: "Name: meriyah\n * Version: 6.1.4\n", licence: "ISC", text: taken("meriyah", "the file LICENSE.md of https://registry.npmjs.org/meriyah/-/meriyah-6.1.4.tgz") },
      { what: "astring 1.9.0", mark: "Name: astring\n * Version: 1.9.0\n", licence: "MIT", text: taken("astring", "the file LICENSE of https://registry.npmjs.org/astring/-/astring-1.9.0.tgz") },
    ],
  },
  {
    part: "uv@0.13.10",
    at: "connector-launchers/uv/uv",
    holds: [
      {
        what: "AWS-LC 5.5.0",
        mark: "aws_lc_0_44_0",
        licence: "ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)",
        text: taken("aws-lc", "the file aws-lc/LICENSE of https://static.crates.io/crates/aws-lc-sys/aws-lc-sys-0.44.0.crate"),
      },
      { what: "jemalloc 5.3.0", mark: "5.3.0-1-ge13ca993e8ccb9ba9847cc330696e02839f328f7", licence: "BSD-2-Clause", text: taken("jemalloc", "https://github.com/jemalloc/jemalloc/blob/e13ca993e8ccb9ba9847cc330696e02839f328f7/COPYING") },
    ],
  },
  {
    part: "ripgrep@16.0.0",
    // `assets/ripgrep/rg` is the same file.
    at: "ripgrep/rg",
    holds: [{ what: "PCRE2 10.46", mark: "10.46 2025-08-27", licence: "BSD-3-Clause", text: taken("pcre2", "https://github.com/PCRE2Project/pcre2/blob/pcre2-10.46/LICENCE.md") }],
  },
  {
    part: "@ff-labs/fff-bin-darwin-arm64@0.10.5",
    at: SEARCHED,
    holds: [
      // The GPL 2.0 with an exception of its own: what it is linked into is passed on without any restriction.
      { what: "libgit2 1.9.6", mark: "libgit2-sys-0.18.7+1.9.6", text: OF_LIBGIT2 },
      { what: "PCRE2 10.47", mark: "__pcre2_compile_class_nested_8", licence: "BSD-3-Clause", text: OF_LIBGIT2 },
      { what: "SHA-1 with the detection of collisions", mark: "_SHA1DCFinal", licence: "MIT", text: OF_LIBGIT2 },
      // The terms are those of Rich Salz, and not the ones of BSD.
      { what: "wildmatch", mark: "_dowild", text: OF_LIBGIT2 },
      { what: "LMDB 0.9.70", mark: "_mdb_env_open", licence: "OLDAP-2.8", text: taken("lmdb", "the files COPYRIGHT and LICENSE below lmdb/libraries/liblmdb of https://static.crates.io/crates/lmdb-master-sys/lmdb-master-sys-0.2.5.crate") },
    ],
  },
]
export const insideName = ({ part }: Filled, { what }: Built) => `${what}, in ${part}`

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
/** The same of a part of the bill. Some say one of these licences in their manifest and bring the text of another. It is what they bring that is passed on. */
const isCovered = (licence: string, texts: readonly string[]) =>
  heldBy(licence, texts) || (Object.hasOwn(NOTICE_ONLY, licence) && Object.keys(NOTICE_ONLY).some((id) => heldBy(id, texts)))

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

/** What a section of the notice begins with: the names of what it covers, and after an empty line the text. */
const SECTION = `\n${"=".repeat(80)}\n`

/** Every text by its words, however its lines are broken, with the names of what it covers. */
export class Texts {
  private readonly covers = new Map<string, { text: string; names: Set<string> }>()

  add(name: string, text: string) {
    const words = wordsOf(text)
    // A line that looks like the one between the sections would end this one, so it is moved in.
    this.covers.set(words, this.covers.get(words) ?? { text: text.replaceAll("\r\n", "\n").trim().replace(/^={80}$/gm, " $&"), names: new Set() })
    this.covers.get(words)!.names.add(name)
    return words
  }

  /** Each text once, under the names of all it covers. */
  toString() {
    return [...this.covers.values()].map(({ text, names }) => `${SECTION}${[...names].sort().join("\n")}\n\n${text}\n`).sort().join("")
  }
}

/** The texts in `notice` by the name of each thing they are of. */
function textsIn(notice: string) {
  const texts = new Map<string, string[]>()
  for (const section of notice.split(SECTION).slice(1)) {
    const [names, ...paragraphs] = section.split("\n\n")
    const text = paragraphs.join("\n\n").trim()
    for (const name of names!.split("\n")) texts.set(name, [...(texts.get(name) ?? []), ...(text ? [text] : [])])
  }
  return texts
}

/** What is said of a crate of our own, and of one that is in the bill and not in a program. */
const OURS = "A part of Code Puppy itself."
const NOT_LINKED = `The bill of the application lists what a Cargo.lock pins. This only builds the programs, or is for another system, and nothing of it is in the
application.`

/** Adds to `texts` the names of the crates a bill lists and none of the programs is made of, which are `linked`. */
export function otherCrates(billed: readonly { name: string; version: string; source?: string }[], linked: readonly Pick<Crate, "name" | "version">[], texts: Texts) {
  const told = new Set(linked.map(({ name, version }) => `${name} ${version}`))
  for (const { name, version, source } of billed) if (!told.has(`${name} ${version}`)) texts.add(`${name} ${version}`, source ? NOT_LINKED : OURS)
}

/** Adds to `texts` those about a program that is made of `crates` by the compiler in `toolchain`. */
export function programNotices(crates: readonly Crate[], toolchain: string, texts = new Texts()) {
  const problems = crates.flatMap((crate) => {
    const name = `${crate.name} ${crate.version}`
    const found = licenceTexts(crate).map((text) => texts.add(name, text))
    for (const { what, ...of } of BUILT_IN.filter((built) => built.crate === crate.name)) texts.add(`${what}, in ${name}`, "words" in of ? of.words : standard(toolchain, of.licence))
    // Our own come without one, and what they include has its own.
    if (crate.source === null) {
      texts.add(name, OURS)
      return []
    }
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
  const linked = programs.flatMap(([folder, crate]) => {
    const crates = linkedCrates(folder, crate, TARGET)
    programNotices(crates, compilerOf(folder), texts)
    return crates
  })
  otherCrates(billedCrates(billedLocks({ sdkMode: BUILDS[buildId] }, (path) => readFileSync(join(repository, path), "utf8"))), linked, texts)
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

/** What the texts of an application are taken from: the compiler, where bun unpacked its packages, and what was looked up by hand. */
interface From {
  toolchain: string
  store: string
  kept: Readonly<Record<string, KeptText>>
  withSource: readonly WithSource[]
  inside: readonly Filled[]
}
const FROM = (): From => ({ toolchain: compilerOf(workspace), store: STORE, kept: KEPT, withSource: WITH_SOURCE, inside: INSIDE })

/** What is said beside the text of a library whose own version nobody unpacked. */
const PACKED_BEFORE = "This version is in a file that its publisher had packed before. The text of its licence is given as another version of it has it."
const keptText = ({ file, from }: KeptText) => `${from}\n\n${readFileSync(join(import.meta.dir, file), "utf8")}`

/** Which parts come without what their licence asks for, and where in the application each text lies that is not one of `texts`. */
function partNotices(texts: Texts, engine: string, parts: readonly Part[], { toolchain, store, kept, withSource }: From) {
  const installed = readdirSync(store)
  const needed = new Set<string>()
  /** Where a package lies: in the application, or where it was unpacked before it became a part of a file. */
  const folderOf = ({ component: { name, version }, at, installed: other }: Part) => {
    if (typeof at === "string") return join(engine, at)
    const kept = `${name.replace("/", "+")}@${other ?? version}`
    const entry = installed.find((entry) => entry === kept || entry.startsWith(`${kept}+`))
    return entry && join(store, entry, "node_modules", name)
  }
  type Said = { text: string; file?: string }
  const said = (part: Part, licence: string, ofWhole = false): Said[] => {
    if (Array.isArray(part.at)) return part.at.map((file) => join(engine, file)).filter((file) => existsSync(file)).map((file) => ({ file, text: readFileSync(file, "utf8") }))
    // What its publisher had for himself alone is unpacked nowhere.
    const folder = folderOf(part) ?? ""
    const files = folder ? filesOf(folder) : []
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
      () => {
        const name = partName(part.component)
        const ours = Object.hasOwn(kept, name) && kept[name]
        if (!ours) return []
        needed.add(name)
        return [{ text: keptText(ours) }]
      },
      () => ids.flatMap((id) => (Object.hasOwn(STANDARD, id) ? [{ text: STANDARD[id]!(toolchain) }] : [])),
    ]
    for (const look of more) if (!heldBy(licence, found.map(({ text }) => text))) found.push(...look())
    return found
  }

  const places = new Map<string, { later: boolean; files: Set<string> }>()
  const problems = parts.flatMap((part) => {
    const [name, licence] = [partName(part.component), licenceOf(part.component)]
    const found = said(part, licence)
    if (part.installed) texts.add(name, PACKED_BEFORE)
    for (const { file, text } of found) {
      if (part.at === undefined || !file?.startsWith(`${engine}/`)) texts.add(name, text)
      else {
        if (!places.has(name)) places.set(name, { later: part.component.scope === "optional", files: new Set() })
        places.get(name)!.files.add(posix.join("runtimes/engine", relative(engine, file)))
      }
    }
    // The bill names the file itself where the text is under no name of SPDX.
    if (Array.isArray(part.at) && part.at.includes(licence)) return found.length > 0 ? [] : [without(name, licence)]
    // What one asks for that is settled is looked at with its source.
    if (withSource.some((one) => one.part === name && !one.what)) return []
    const more = asked(name, licence)
    if (more) return [licence ? `${more}. WITH_SOURCE in scripts/native-package/notices.ts has to say how it is met: with the text of that licence, and with the place of the source` : more]
    return isCovered(licence, found.map(({ text }) => text)) ? [] : [without(name, licence)]
  })
  for (const [name, ours] of Object.entries(kept)) {
    const holder = name.split(", in ")[1]
    if (!parts.some(({ component }) => partName(component) === holder)) continue
    texts.add(name, keptText(ours))
    needed.add(name)
  }
  for (const [name, { file }] of Object.entries(kept)) if (!needed.has(name)) problems.push(`${name} needs the text no more that is kept for it in ${file}`)
  const lines = (later: boolean) => [...places].filter(([, place]) => place.later === later).map(([name, { files }]) => `${name}: ${[...files].sort().join(", ")}`).sort().join("\n")
  return { problems: [...new Set(problems)].sort(), here: lines(false), later: lines(true) }
}

/** The name of what is under a licence that asks for its source. */
const sharedName = ({ part, what }: WithSource) => (what ? `${what}, in ${part}` : part)
/** What the notice says of those, and why it cannot. The texts of their licences go to `texts`. */
function sourceNotices(texts: Texts, engine: string, parts: readonly Part[], { toolchain, withSource }: From) {
  const there = new Set(parts.map(({ component }) => partName(component)))
  const [problems, names, here, later]: [string[], string[], string[], string[]] = [[], [], [], []]
  for (const shared of withSource) {
    const name = sharedName(shared)
    if (!there.has(shared.part)) {
      problems.push(`${name}: that part is not in the application, so its source is to be looked up again`)
      continue
    }
    const files = shared.at ? [...new Bun.Glob(shared.at).scanSync({ cwd: engine })].sort() : []
    if (shared.at && files.length === 0) problems.push(`${name}: nothing lies at ${shared.at}`)
    for (const file of files) if (shared.mark && !readFileSync(join(engine, file)).includes(shared.mark)) problems.push(`${name}: ${file} says nothing of it any more`)
    for (const file of shared.texts ?? []) {
      if (existsSync(join(engine, file))) texts.add(name, readFileSync(join(engine, file), "utf8"))
      else problems.push(`${name}: the text of its licence is not at ${file}`)
    }
    if (shared.standard) texts.add(name, standard(toolchain, shared.standard))
    names.push(name)
    if (shared.at) here.push(`${name}: ${files.map((file) => posix.join("runtimes/engine", file)).join(", ")}\n${explanation(shared)}`)
    else later.push(`${name}\n${explanation(shared)}`)
  }
  return { here, later, problems, names }
}

/** Adds to `texts` those of what lies in the files of others, and says of what is not there as it was looked up. */
function insideNotices(texts: Texts, engine: string, parts: readonly Part[], { toolchain, inside }: From) {
  return inside.flatMap((filled) => {
    const { part, archive, at, packed, holds } = filled
    const every = (why: string) => holds.map((one) => `${insideName(filled, one)}: ${why}`)
    if (!parts.some(({ component }) => partName(component) === part && (!archive || component.hashes?.some(({ content }) => content === archive))))
      return every("that part is not in the application as it was looked into, so what is in it is to be looked up again")
    const files = [...new Bun.Glob(at).scanSync({ cwd: engine })].sort()
    if (files.length === 0) return every(`nothing lies at ${at}`)
    const read = files.map((file) => ({ file, bytes: packed ? Bun.spawnSync(["unzip", "-p", join(engine, file), packed]).stdout : readFileSync(join(engine, file)) }))
    return holds.flatMap((one) => {
      const name = insideName(filled, one)
      const text = one.text ? keptText(one.text) : STANDARD[one.licence!]!(toolchain)
      texts.add(name, text)
      const wrong = one.licence && (asked(name, one.licence) ?? (heldBy(one.licence, [text]) ? undefined : without(name, one.licence)))
      return [...(wrong ? [wrong] : []), ...read.filter(({ bytes }) => !bytes.includes(one.mark)).map(({ file }) => `${name}: ${file} says nothing of it any more`)]
    })
  })
}

/** What of the engine is made after the work of others, and stands in no list: the file that `says` so, and its words or ours. */
const ADAPTED: readonly { what: string; file: string; says: RegExp; words?: string; licence?: string }[] = [
  { what: "partial-json", file: "packages/ai/src/protocols/utils/partial-json.ts", says: /^\/\*\n([^]*?) \*\// },
  {
    what: "Codex",
    file: "packages/core/src/plugin/optimize.ts",
    says: /Derived from Codex's prompts/,
    words: "The instructions for the models GPT-6.2 (packages/core/src/plugin/system-prompt/gpt-6.2.txt) are made after the prompts of Codex, by OpenAI:\nhttps://github.com/openai/codex\nOpenCode changed them.",
    licence: "Apache-2.0",
  },
  {
    what: "Drizzle ORM",
    file: "packages/core/src/database/drizzle/README.md",
    says: /derived from Drizzle ORM/,
    words: "The driver and the queries in packages/core/src/database/drizzle are made after Drizzle ORM, by the Drizzle Team:\nhttps://github.com/drizzle-team/drizzle-orm\nOpenCode changed them.",
    licence: "Apache-2.0",
  },
]

/**
 * The notice of the application whose engine lies in `engine` and is made of `parts`. To the `texts` about its crates come those of what
 * became a part of a file.
 */
export function applicationNotice(texts: Texts, engine: string, runtime: Pick<RuntimeManifest, "node" | "engine">, parts: readonly Part[], from = FROM()) {
  const opencode = partName({ name: "opencode", version: runtime.engine })
  texts.add(opencode, readFileSync(join(repository, "LICENSE"), "utf8"))
  for (const { what, file, says, words, licence } of ADAPTED) {
    const said = readFileSync(join(repository, file), "utf8").match(says)
    if (!said) throw new Error(`${file} does not say any more that it is made after ${what}`)
    texts.add(`${what}, in ${opencode}`, words ?? said[1]!.replace(/^ \* ?/gm, ""))
    if (licence) texts.add(`${what}, in ${opencode}`, standard(from.toolchain, licence))
  }
  const node: Part = { component: { type: "application", "bom-ref": "engine:node", name: "node", version: runtime.node, licenses: [{ license: { id: "MIT" } }] }, at: ["node/LICENSE"] }
  const { problems, here, later } = partNotices(texts, engine, [node, ...parts], from)
  const shared = sourceNotices(texts, engine, parts, from)
  const inside = insideNotices(texts, engine, parts, from)
  const rule = "-".repeat(80)
  const chapter = (heading: string, ...paragraphs: string[]) => `\n${rule}\n${heading}\n${rule}\n${paragraphs.join("\n\n")}\n`
  const notice = [
    `Code Puppy
==========

Code Puppy is made from OpenCode (https://github.com/anomalyco/opencode) and carries the work of many others. This notice names it, with
the text of its licence or with the place where that text lies. The places are those below the folder this file is in.
`,
    chapter("What lies in the application as its publishers made it", here),
    chapter("What is under the GNU LGPL or GPL, or the Mozilla Public License", `Each of these can be changed, and replaced by what you made of it. macOS then wants the application signed anew, which "codesign" does on
your own Mac. The whole text of its licence stands below, under its name, or at the address that is given.`, ...shared.here),
    chapter("What the application fetches when it is asked for it the first time", `None of this is in the application. The texts of the licences are, where a place is given.\n\n${later}`,
      `FFmpeg is built without GPL or nonfree libraries, and uses OpenH264 for H.264 and libdav1d for software AV1 decoding. What is fetched holds
its licences and a SOURCE.json. The release that names has the original source archives, the locked build tools, the configuration and
BUILD.sh, on the same public page as the programs.`, ...shared.later),
    chapter("Skills in the catalogue", `The archives of the catalogue lie in runtimes/engine/catalog-v2/packages/. Two of them hold work of Anthropic under the Apache License 2.0,
with its whole text in them:

package.core-skills-*.zip: skills/skill-creator/, with its LICENSE.txt. From the official plugins and skills of Claude.

package.office-*.zip: docx, xlsx, pptx, pdf and theme-factory below skills/office-docs/, each with its LICENSE.txt. From
https://github.com/anthropics/skills/tree/e4bb5d960d87126ff3b3a8af1a104b7db67560ba/skills
Adapted by Code Puppy, 2026-11-26: local runtime paths, Chinese typography, template priority, local rendering and one-round visual
review. skills/office-docs/document-skills.lock.json records every source hash, shipped hash, modification and exclusion.`),
    chapter("What the programs and the scripts of the application are made of", "Each section names what it covers, and gives the text of its licence. A name with an @ is a package of npm, and one without is a crate of Rust.\nWhat a publisher built into a file of his is named with the part that has the file."),
    texts,
  ].join("")
  return { notice, problems: [...problems, ...shared.problems, ...inside], withSource: shared.names }
}

/**
 * Why `notice` does not tell of all an application is made of, whose files are `paths` and whose bill lists `crates`, or tells of something it
 * does not hold. A name alone is not enough: of everything the text of its licence is there, or the place of it.
 */
export function noticeProblems(notice: string, { node, engine, components = [] }: Pick<RuntimeManifest, "node" | "engine" | "components">, paths: ReadonlySet<string>, crates: readonly { name: string; version: string }[]) {
  const [resources, file] = [posix.dirname(posix.dirname(ENGINE_DIRECTORY)), NOTICE_FILE]
  const said = (reason: string) => `${resources}/${file}: ${reason}`
  /** What each line names, with the places it gives. */
  const told = new Map<string, string[]>()
  for (const line of notice.split("\n")) {
    const [name, places] = line.split(/: (?=runtimes\/engine\/)/)
    told.set(name!, [...(told.get(name!) ?? []), ...(places?.split(", ") ?? [])])
  }
  const texts = textsIn(notice)
  /** What has to be told, by its name, with the licence the bill says it is under. It says none of a crate. */
  const billed = new Map<string, string>([
    ...crates.map(({ name, version }) => [`${name} ${version}`, ""] as const),
    ...[{ name: "node", version: node }, { name: "opencode", version: engine }].map((one) => [partName(one), "MIT"] as const),
    ...components.map((one) => [partName(one), licenceOf(one)] as const),
  ])
  const shared = WITH_SOURCE.filter(({ part }) => billed.has(part))
  /** Whether what is said of one stands below the line with its name and its places. */
  const isExplained = (one: WithSource) => {
    const at = notice.indexOf(`\n${explanation(one)}\n`)
    return at > 0 && notice.slice(notice.lastIndexOf("\n", at - 1) + 1, at).split(": ")[0] === sharedName(one)
  }
  const settled = new Set(shared.map(sharedName))
  for (const filled of INSIDE) if (billed.has(filled.part)) for (const one of filled.holds) billed.set(insideName(filled, one), one.licence ?? "")
  const isTold = (name: string, licence: string) => told.get(name)!.length > 0 || settled.has(name) || Boolean(licence ? isCovered(licence, texts.get(name) ?? []) : texts.get(name)?.length)
  for (const name of settled) if (!billed.has(name)) billed.set(name, "")
  return [
    ...(told.has("The Rust standard library") ? [] : [said("names no crate of the program")]),
    ...[...billed].filter(([name]) => !told.has(name)).map(([name]) => said(`does not name ${name}`)),
    ...[...billed].filter(([name, licence]) => told.has(name) && !isTold(name, licence)).map(([name]) => said(`names ${name}, and has neither the text of its licence nor the place of it`)),
    ...shared.filter((one) => !isExplained(one)).map((one) => said(`does not say where the source of ${sharedName(one)} is`)),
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
    const { notice, problems, withSource } = applicationNotice(texts, values.engine, { node: NODE_VERSION, engine: ENGINE_VERSION }, parts)
    writeFileSync(values.out, notice)
    for (const name of withSource) console.log(`asks for its source, and the notice says where that is: ${name}`)
    if (problems.length > 0) throw new Error(`the licences of the application do not hold:\n${problems.join("\n")}`)
  } else writeFileSync(values.out, `${texts}`)
}
