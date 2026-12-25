import { createHash } from "node:crypto"
import { spawnSync } from "node:child_process"
import { cp, mkdir, mkdtemp, readFile, readdir, realpath, rename, rm, stat } from "node:fs/promises"
import { tmpdir } from "node:os"
import { createRequire } from "node:module"
import path from "node:path"
import { parse } from "jsonc-parser"
import lock from "../resources/video-runtime/build.lock.json"
import type { VideoRuntime } from "../resources/video-mcp/runtime"
import { VIDEO_RUNTIME_BUILD_DIR } from "./bundled-runtimes.manifest"
import { checkVideoRuntime, writeVideoRuntimeInventory } from "./video-runtime-artifacts"
import { buildArtifactFingerprint, buildInputDigest, downloadBuildAsset, materializeBuildArtifact, type BuildArtifactInput } from "./build-download"

const packageRoot = path.resolve(import.meta.dir, "..")
type SourceRole = keyof typeof lock.sources
export type VideoTarget = VideoRuntime["platform"]

export async function runVideoBuild(args: string[], cwd: string, env: NodeJS.ProcessEnv = process.env) {
  const child = Bun.spawn(args, { cwd, env, stdout: "inherit", stderr: "inherit" })
  const code = await child.exited
  if (code !== 0) throw new Error(`Video build command failed (${code}): ${args[0]}`)
}

/** Build inputs only. Runtime models/codecs use VIDEO-L1-v2, never this path. Returns the verified shared cache object. */
export async function videoBuildSource(role: SourceRole) {
  return (await downloadBuildAsset({ component: `video-runtime/${role}`, pin: lock.sources[role] })).path
}

/** Per compileVideoRuntime call (keyed by its root): source trees that call extracted itself from a digest-verified archive.
 *  Only these are reused; outside a compile call, or in a later call on the same root, everything is extracted afresh. */
const extractedByCompile = new Map<string, Set<string>>()

/** Remove whatever sits at `target` before an extraction or build writes there (tar restores archive mtimes, so stale outputs survive). */
async function clearStale(target: string) {
  await rm(target, { recursive: true, force: true })
}

export async function expandVideoBuildSource(root: string, role: SourceRole, directory: string) {
  const archive = await videoBuildSource(role)
  const result = path.join(directory, lock.sources[role].root)
  const extracted = extractedByCompile.get(root)
  if (extracted?.has(result)) return result
  // #1882 R-03: a tree already sitting in a caller-supplied sourceRoot is not proof of the pinned archive. Replace it with a fresh
  // extraction of the verified archive, so whatever builds here is publishable under the lock's fingerprint.
  await clearStale(result)
  await mkdir(directory, { recursive: true })
  await runVideoBuild([Bun.which("tar") ?? "tar", "-xf", archive, "-C", directory], root)
  extracted?.add(result)
  return result
}

export async function videoBuildTools(root: string, target: VideoTarget) {
  const host = process.platform === "win32" ? "win32" : "darwin"
  const cmake =
    Bun.which("cmake") ??
    path.join(
      await expandVideoBuildSource(root, `cmake-${host}`, path.join(root, "build-tools")),
      "bin",
      `cmake${host === "win32" ? ".exe" : ""}`,
    )
  const cross =
    target === "win32-x64"
      ? await expandVideoBuildSource(root, `llvm-${host}`, path.join(root, "toolchain"))
      : undefined
  const env = {
    ...process.env,
    PATH: [cross && path.join(cross, "bin"), path.dirname(cmake), process.env.PATH]
      .filter(Boolean)
      .join(path.delimiter),
  }
  const flags =
    target === "win32-x64"
      ? [
          ...TARGET_TOOL_FLAGS[target],
          `-DCMAKE_C_COMPILER=${path.join(cross!, "bin", "x86_64-w64-mingw32-clang")}`,
          `-DCMAKE_CXX_COMPILER=${path.join(cross!, "bin", "x86_64-w64-mingw32-clang++")}`,
        ]
      : [...TARGET_TOOL_FLAGS[target]]
  return { cmake, env, flags }
}

type VideoNpmTuple = { name: string; version: string; integrity: string }

/** The exact resolved `name@version` + SRI of one package in the root bun.lock (not the whole graph). */
export function videoNpmTuple(bunLockText: string, name: string): VideoNpmTuple {
  const record = (parse(bunLockText) as { packages: Record<string, unknown[]> }).packages[name]
  const id = record?.[0]
  const integrity = record?.at(-1)
  if (typeof id !== "string" || !id.startsWith(`${name}@`) || typeof integrity !== "string" || !integrity.startsWith("sha512-"))
    throw new Error(`Video npm input is not locked: ${name}`)
  return { name, version: id.slice(name.length + 1), integrity }
}

/** npm packages whose bytes the runtime build copies or compiles against, for one target. */
export function videoNpmNames(target: VideoTarget) {
  return {
    headers: "node-api-headers",
    whisper: "@fugood/whisper.node",
    whisperNative: `@fugood/node-whisper-${target}`,
    sherpa: "sherpa-onnx-node",
    sherpaNative: `sherpa-onnx-${target === "darwin-arm64" ? target : "win-x64"}`,
  } as const
}

async function npmVideoPackage(root: string, tuple: VideoNpmTuple) {
  const pin = (lock.npm as Record<string, { url: string; bytes: number; sha256: string }>)[`${tuple.name}@${tuple.version}`]
  if (!pin) throw new Error(`Video npm input has no sha256 pin in build.lock.json: ${tuple.name}@${tuple.version}`)
  // bun.lock's SRI is checked as well; the URL and sha256 were recorded with the lock, never rediscovered online.
  const archive = (await downloadBuildAsset({ component: `video-runtime/npm/${tuple.name}`, pin: { ...pin, integrity: tuple.integrity } })).path
  const directory = path.join(root, "npm", tuple.name.replaceAll("/", "-"))
  const result = path.join(directory, "package")
  // Same rule as expandVideoBuildSource: an existing package tree under the root is replaced by the verified archive's contents.
  await clearStale(result)
  await mkdir(directory, { recursive: true })
  await runVideoBuild([Bun.which("tar") ?? "tar", "-xf", archive, "-C", directory], root)
  return result
}

const WHISPER_CMAKE_FLAGS = {
  common: [
    "-DCMAKE_BUILD_TYPE=Release",
    "-Dnapi_build_version=6",
    "-DGGML_OPENMP=OFF",
    "-DGGML_NATIVE=OFF",
    "-DBUILD_SHARED_LIBS=OFF",
    "-DWHISPER_BUILD_TESTS=OFF",
    "-DWHISPER_BUILD_EXAMPLES=OFF",
  ],
  "darwin-arm64": [
    "-DNODE_ARCH=arm64",
    "-DGGML_METAL=ON",
    "-DGGML_METAL_EMBED_LIBRARY=ON",
    "-DGGML_METAL_MACOSX_VERSION_MIN=12.0",
    "-DCMAKE_SHARED_LINKER_FLAGS=-undefined dynamic_lookup",
  ],
  "win32-x64": [
    "-DNODE_ARCH=x64",
    "-DGGML_METAL=OFF",
    "-DGGML_AVX=OFF",
    "-DGGML_AVX2=OFF",
    "-DGGML_FMA=OFF",
    "-DGGML_F16C=OFF",
    "-DCMAKE_SHARED_LINKER_FLAGS=-static",
  ],
} as const
const TARGET_TOOL_FLAGS = {
  "darwin-arm64": ["-DCMAKE_OSX_DEPLOYMENT_TARGET=12.0"],
  "win32-x64": ["-DCMAKE_SYSTEM_NAME=Windows", "-DCMAKE_SYSTEM_PROCESSOR=x86_64"],
} as const
const SWIFTC_FLAGS = ["-O", "-target", "arm64-apple-macosx12.0"] as const

/** Identity of a tool resolved on PATH or by xcrun: the bytes of its real file. Reading identities runs no build command. */
async function toolIdentity(file: string | null | undefined) {
  return file ? `sha256:${await buildInputDigest(await realpath(file))}` : ""
}

function xcrun(args: string[]) {
  const result = spawnSync("/usr/bin/xcrun", args, { encoding: "utf8" })
  return result.status === 0 ? result.stdout.trim() : undefined
}

/**
 * #1882 R-03 cache key: only inputs that determine the artifact bytes — the build lock (source/toolchain pins), vision.swift,
 * this script, the exact bun.lock tuples of the copied/compiled npm packages, flags and tool/SDK identities. Never the whole
 * bun.lock, workspace versions, runtime imports or checkout paths.
 */
export async function videoRuntimeArtifact(target: VideoTarget, bunLockText?: string): Promise<BuildArtifactInput> {
  const text = bunLockText ?? (await readFile(path.resolve(packageRoot, "../../bun.lock"), "utf8"))
  const tuples = Object.values(videoNpmNames(target)).map((name) => videoNpmTuple(text, name))
  const host = process.platform === "win32" ? "win32" : "darwin"
  const cmake = Bun.which("cmake")
  const toolchain = [{ name: "cmake", identity: cmake ? await toolIdentity(cmake) : `lock:${lock.sources[`cmake-${host}`].sha256}` }]
  if (target === "win32-x64") toolchain.push({ name: "llvm-mingw", identity: `lock:${lock.sources[`llvm-${host}`].sha256}` })
  else {
    const sdk = xcrun(["--sdk", "macosx", "--show-sdk-path"])
    toolchain.push(
      { name: "clang", identity: await toolIdentity(xcrun(["--find", "clang"])) },
      { name: "swiftc", identity: await toolIdentity(xcrun(["--find", "swiftc"])) },
      { name: "macos-sdk", identity: sdk ? `${xcrun(["--sdk", "macosx", "--show-sdk-version"]) ?? ""}:${await buildInputDigest(path.join(sdk, "SDKSettings.json"))}` : "" },
    )
  }
  const files = [
    ["resources/video-runtime/build.lock.json", path.join(packageRoot, "resources/video-runtime/build.lock.json")],
    ["resources/video-mcp/helpers/vision.swift", path.join(packageRoot, "resources/video-mcp/helpers/vision.swift")],
    ["scripts/build-video-runtime.ts", import.meta.filename],
  ] as const
  return {
    component: "video-runtime",
    target: target === "darwin-arm64" ? { platform: "darwin", arch: "arm64" } : { platform: "win32", arch: "x64" },
    inputs: [
      ...(await Promise.all(files.map(async ([name, file]) => ({ name, sha256: await buildInputDigest(file) })))),
      ...tuples.map((tuple) => ({ name: `bun.lock:${tuple.name}`, sha256: createHash("sha256").update(`${tuple.name}@${tuple.version} ${tuple.integrity}`).digest("hex") })),
    ],
    toolchain,
    options: [...TARGET_TOOL_FLAGS[target], ...WHISPER_CMAKE_FLAGS.common, ...WHISPER_CMAKE_FLAGS[target], ...(target === "darwin-arm64" ? SWIFTC_FLAGS : [])],
  }
}

export async function buildVideoRuntime(
  target: VideoTarget,
  sourceRoot?: string,
  directory = path.join(packageRoot, VIDEO_RUNTIME_BUILD_DIR, target === "darwin-arm64" ? "mac-arm64" : "win-x64"),
) {
  // The key is decided before any temporary directory, download, CMake configure or Swift compile; a hit runs none of them.
  const artifact = await videoRuntimeArtifact(target)
  await materializeBuildArtifact({
    artifact,
    destination: directory,
    verify: async (output) => void (await checkVideoRuntime(output, target)),
    build: async (output) => {
      const root = sourceRoot ?? (await mkdtemp(path.join(tmpdir(), "codepuppy-video-build-")))
      try {
        await compileVideoRuntime(target, root, output, buildArtifactFingerprint(artifact))
      } finally {
        // A caller-provided sourceRoot is the caller's; only the self-created one is removed.
        if (!sourceRoot) await rm(root, { recursive: true, force: true })
      }
    },
  })
  return directory
}

async function compileVideoRuntime(target: VideoTarget, root: string, directory: string, buildFingerprint: string) {
  // Reuse of extracted sources is scoped to this one call (#1882 R2): a later call on the same root extracts afresh.
  extractedByCompile.set(root, new Set())
  try {
    await compileVideoRuntimeOnce(target, root, directory, buildFingerprint)
  } finally {
    extractedByCompile.delete(root)
  }
}

async function compileVideoRuntimeOnce(target: VideoTarget, root: string, directory: string, buildFingerprint: string) {
  const tools = await videoBuildTools(root, target)
  const wrapper = await expandVideoBuildSource(root, "whisper-node", path.join(root, "whisper-source"))
  if (!(await stat(path.join(wrapper, "whisper.cpp/CMakeLists.txt")).catch(() => undefined))) {
    const cpp = await expandVideoBuildSource(root, "whisper-cpp", path.join(root, "whisper-cpp"))
    await rm(path.join(wrapper, "whisper.cpp"), { recursive: true, force: true })
    await rename(cpp, path.join(wrapper, "whisper.cpp"))
  }
  const addon = await expandVideoBuildSource(root, "node-addon-api", path.join(root, "node-addon-api"))
  const require = createRequire(import.meta.url)
  const headers = path.join(path.dirname(require.resolve("node-api-headers/package.json")), "include")
  const build = path.join(root, target === "darwin-arm64" ? "build-whisper" : "build-whisper-win32-x64")
  await clearStale(build) // no stale .o / index.node from an earlier configure under a caller-supplied root
  // The checks of whisper.cpp write the place of their source into the module; that is a temporary folder of whoever builds it.
  const places = [...new Set([root, await realpath(root)])].map((place) => `-ffile-prefix-map=${place}=/build`).join(" ")
  const unnamed = ["C", "CXX", "OBJC", "ASM"].map((language) => `-DCMAKE_${language}_FLAGS=${places}`)
  await runVideoBuild(
    [tools.cmake, "-S", wrapper, "-B", build, ...tools.flags, ...WHISPER_CMAKE_FLAGS.common, ...WHISPER_CMAKE_FLAGS[target], ...unnamed, `-DCMAKE_JS_INC=${headers};${addon}`],
    root,
    tools.env,
  )
  await runVideoBuild([tools.cmake, "--build", build, "--parallel", "2"], root, tools.env)
  await mkdir(directory, { recursive: true })
  const names = videoNpmNames(target)
  const nativeName = names.whisperNative
  const bunLock = await readFile(path.resolve(packageRoot, "../../bun.lock"), "utf8")
  const npmInputs = [names.sherpa, names.sherpaNative, names.whisper, names.whisperNative].map((name) => videoNpmTuple(bunLock, name))
  for (const tuple of npmInputs) {
    if (tuple.name.startsWith("@fugood/") && tuple.version !== lock.whisperVersion)
      throw new Error(`Video npm input ${tuple.name}@${tuple.version} differs from whisperVersion ${lock.whisperVersion}`)
    const name = tuple.name
    const source = await npmVideoPackage(root, tuple)
    const destination = path.join(directory, "node_modules", name)
    await mkdir(destination, { recursive: true })
    for (const entry of await readdir(source, { withFileTypes: true })) {
      if (
        (entry.isFile() &&
          (/\.(js|node|dylib|dll|metallib)$/.test(entry.name) ||
            entry.name === "package.json" ||
            /license|copying/i.test(entry.name))) ||
        (name === "@fugood/whisper.node" && entry.name === "lib")
      )
        await cp(path.join(source, entry.name), path.join(destination, entry.name), {
          recursive: true,
          dereference: true,
        })
    }
  }
  await cp(path.join(build, "index.node"), path.join(directory, "node_modules", nativeName, "index.node"))
  const components: Record<string, string> = {}
  await mkdir(path.join(directory, "helpers"), { recursive: true })
  if (target === "darwin-arm64") {
    components.ocr = "helpers/vision"
    await runVideoBuild(
      [
        "/usr/bin/swiftc",
        ...SWIFTC_FLAGS,
        path.join(packageRoot, "resources/video-mcp/helpers/vision.swift"),
        "-o",
        path.join(directory, components.ocr),
      ],
      root,
    )
  } else {
    const prefix = path.join(root, "ocr-win-prefix")
    await clearStale(prefix)
    for (const [role, options] of [
      [
        "jpeg",
        ["-DENABLE_SHARED=OFF", "-DWITH_TURBOJPEG=OFF", "-DWITH_SIMD=OFF", "-DWITH_TESTS=OFF", "-DWITH_TOOLS=OFF"],
      ],
      [
        "leptonica",
        [
          "-DBUILD_PROG=OFF",
          "-DENABLE_GIF=OFF",
          "-DENABLE_OPENJPEG=OFF",
          "-DENABLE_WEBP=OFF",
          "-DENABLE_TIFF=OFF",
          "-DENABLE_PNG=OFF",
          "-DENABLE_ZLIB=OFF",
        ],
      ],
      [
        "tesseract",
        [
          "-DBUILD_TRAINING_TOOLS=OFF",
          "-DBUILD_TESTS=OFF",
          "-DDISABLE_CURL=ON",
          "-DDISABLE_ARCHIVE=ON",
          "-DOPENMP_BUILD=OFF",
          "-DLEPT_TIFF_RESULT=1",
          "-DDISABLE_TIFF=ON",
          "-DGRAPHICS_DISABLED=ON",
          "-DCMAKE_CXX_FLAGS=-D_USE_MATH_DEFINES",
        ],
      ],
    ] as const) {
      const source = await expandVideoBuildSource(root, role, path.join(root, "component-sources"))
      const output = path.join(root, `win-build-${lock.sources[role].root}`)
      await clearStale(output) // --fresh resets the CMake cache only, not the objects
      await runVideoBuild(
        [
          tools.cmake,
          "--fresh",
          "-S",
          source,
          "-B",
          output,
          ...tools.flags,
          "-DCMAKE_BUILD_TYPE=Release",
          "-DBUILD_SHARED_LIBS=OFF",
          "-DSW_BUILD=OFF",
          "-DCMAKE_EXE_LINKER_FLAGS=-static",
          `-DCMAKE_INSTALL_PREFIX=${prefix}`,
          `-DCMAKE_PREFIX_PATH=${prefix}`,
          ...options,
        ],
        root,
        tools.env,
      )
      await runVideoBuild([tools.cmake, "--build", output, "--parallel", "2"], root, tools.env)
      await runVideoBuild([tools.cmake, "--install", output], root, tools.env)
    }
    components.ocr = "helpers/tesseract.exe"
    await cp(path.join(prefix, "bin/tesseract.exe"), path.join(directory, components.ocr))
  }
  await mkdir(path.join(directory, "wheels"), { recursive: true })
  for (const [role, component] of [
    ["ytdlp", "yt-dlp"],
    ["ejs", "yt-dlp-ejs"],
  ] as const) {
    components[component] = `wheels/${lock.sources[role].filename}`
    await cp(await videoBuildSource(role), path.join(directory, components[component]!))
  }
  await cp(path.join(packageRoot, "resources/video-runtime/licenses"), path.join(directory, "licenses"), {
    recursive: true,
  })
  await cp(path.join(wrapper, "LICENSE"), path.join(directory, "licenses/whisper-node.txt"))
  await cp(path.join(wrapper, "whisper.cpp/LICENSE"), path.join(directory, "licenses/whisper-cpp.txt"))
  await cp(path.join(packageRoot, "resources/video-runtime/licenses.json"), path.join(directory, "licenses.json"))
  await cp(path.join(packageRoot, "resources/video-runtime/build.lock.json"), path.join(directory, "build.lock.json"))
  await writeVideoRuntimeInventory(directory, target, components, buildFingerprint)
}

if (import.meta.main) {
  const target = process.argv[2] ?? `${process.platform}-${process.arch}`
  if (target !== "darwin-arm64" && target !== "win32-x64")
    throw new Error("Video build target must be darwin-arm64 or win32-x64")
  const directory = await buildVideoRuntime(target, process.argv[3], process.argv[4])
  console.log(`Video runtime prepared: ${directory}`)
}
