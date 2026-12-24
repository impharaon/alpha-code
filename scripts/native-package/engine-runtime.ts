// The engine a native candidate carries: the official OpenCode bundle, the sidecar that hosts it and the Code Puppy extension,
// each as one file that a plain Node runs. Nothing here is a second build of them: the engine and the extension come out of
// their own build scripts, and the sidecar is `packages/ui-mac/src/main/sidecar.ts`, the entry the shipping desktop runs.
import { createHash } from "node:crypto"
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { tmpdir } from "node:os"
import { basename, dirname, join, relative, resolve } from "node:path"
import type { BuildId } from "./builds"
import { ENGINE_FILES } from "./candidate"
import { NODE_ARCHIVES, askNode, placeNode, type NodePlatform } from "./node-runtime"

export const repository = resolve(import.meta.dirname, "../..")
const uiMac = join(repository, "packages/ui-mac")

/** The four names `build-engine.ts` leaves to the file around its bundle; here the bundle is a file of its own. */
const CJS_SHIM = [
  `import __cjs_mod__ from "node:module"`,
  `const __filename = import.meta.filename`,
  `const __dirname = import.meta.dirname`,
  `const require = __cjs_mod__.createRequire(import.meta.url)`,
].join("\n")

const sidecar = join(uiMac, "src/main/sidecar.ts")

/**
 * The Node that runs the sidecar also runs its fenced file worker. Without the line the sidecar takes the program it runs in for
 * an Electron helper and starts the worker as one (`execution-spawn-floor.ts`).
 */
const NODE_OF_THE_BOOTSTRAP = "nodeExecutable: bootstrap.launchers?.node,"

async function run(command: string[], cwd = repository) {
  const child = Bun.spawn(command, { cwd, stdout: "pipe", stderr: "pipe" })
  const [out, error, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
  if (code !== 0) throw new Error(`${command.join(" ")} exited ${code}\n${out.slice(-4_000)}\n${error.slice(-4_000)}`)
  return out
}

/** What the bundler says of a file it is about to write. */
interface Chunk {
  type: "chunk" | "asset"
  fileName: string
  moduleIds: string[]
  imports: string[]
  dynamicImports: string[]
}

/** Bundles `entry` whole: only the modules of `node`, which will run it, and the engine beside it stay outside. */
async function bundle(entry: string, out: string, name: string, node: { path: string; modules: ReadonlySet<string> }) {
  const builtin = (id: string) => id.startsWith("node:") || node.modules.has(id)
  const require = createRequire(join(uiMac, "package.json"))
  // The Vite of the desktop; this folder depends on nothing itself.
  const { build } = await import(require.resolve("vite"))
  const { packageManagerScannerPlugin } = await import("../../packages/ui-mac/scripts/package-manager-build")
  const modules: string[] = []
  const imports = new Set<string>()
  const native = {
    name: "codepuppy:native-sidecar",
    enforce: "pre",
    resolveId(id: string) {
      if (id === "virtual:opencode-server") return { id: `./${ENGINE_FILES.engine}`, external: true }
    },
    transform(code: string, id: string) {
      if (id !== sidecar) return
      const parts = code.split(NODE_OF_THE_BOOTSTRAP)
      if (parts.length !== 2) throw new Error("sidecar.ts no longer names the Node of its fenced children once")
      return parts.join("nodeExecutable: bootstrap.launchers?.node ?? process.execPath,")
    },
    generateBundle(_: unknown, chunks: Record<string, Chunk>) {
      for (const chunk of Object.values(chunks)) {
        if (chunk.type !== "chunk") throw new Error(`${name}: an asset is left beside it: ${chunk.fileName}`)
        modules.push(...chunk.moduleIds)
        for (const id of [...chunk.imports, ...chunk.dynamicImports]) if (id !== `./${ENGINE_FILES.engine}`) imports.add(id)
      }
    },
  }
  await build({
    configFile: false,
    root: uiMac,
    mode: "production",
    logLevel: "error",
    define: { "import.meta.env.DEV": "false", "import.meta.env.PROD": "true" },
    resolve: { alias: [{ find: "@codepuppy/kernel", replacement: join(repository, "packages/codepuppy-kernel/src") }] },
    ssr: { noExternal: true, target: "node" },
    plugins: [packageManagerScannerPlugin(), native],
    build: {
      ssr: true,
      target: "node24",
      outDir: out,
      emptyOutDir: false,
      copyPublicDir: false,
      minify: false,
      rollupOptions: {
        input: { [name]: entry },
        external: builtin,
        output: { format: "es", entryFileNames: "[name].js", inlineDynamicImports: true, banner: CJS_SHIM },
      },
    },
  })
  // Some modules have no name but the one with the scheme, and are in no list: that Node says whether it has them.
  const outside = `JSON.stringify(${JSON.stringify([...imports])}.filter((id) => !require("node:module").isBuiltin(id)))`
  const missing = JSON.parse(await run([node.path, "-p", outside], "/")) as string[]
  if (missing.length > 0) throw new Error(`${name} is not self-contained: ${missing.join(", ")}`)
  const host = modules.filter((id) => /\/src\/(renderer|preload)\/|\/src\/main\/(index|windows|menu|updater)\.ts$|\/node_modules\/electron\//.test(id))
  if (host.length > 0) throw new Error(`${name} contains the TypeScript desktop: ${host.map((id) => relative(repository, id)).join(", ")}`)
}

/** The extension as it was built into `built`, without the folder of the build machine that bundling wrote into it. */
function installExtension(built: string, out: string) {
  mkdirSync(out, { recursive: true })
  const server = readFileSync(join(built, "server.js"), "utf8")
  // Its CommonJS photon looks for its own module beside `__dirname`; the bundler laid that file beside the bundle.
  const neutral = server.replace(/var __dirname = "[^"\n]*"/g, "var __dirname = import.meta.dirname").replace(/\n\/\/# sourceMappingURL=.*\n?$/, "\n")
  writeFileSync(join(out, "server.js"), neutral)
  // The engine compares the module it loads with this digest (`packages/ext/scripts/build.ts`).
  const manifest = JSON.parse(readFileSync(join(built, "bundled-tools.json"), "utf8"))
  if (typeof manifest.moduleSha256 !== "string") throw new Error("bundled-tools.json names no moduleSha256")
  manifest.moduleSha256 = createHash("sha256").update(neutral).digest("hex")
  writeFileSync(join(out, "bundled-tools.json"), `${JSON.stringify(manifest, null, 2)}\n`)
  for (const file of new Bun.Glob("*.wasm").scanSync(built)) cpSync(join(built, file), join(out, file))
}

export interface EngineRuntimeInput {
  /** The folder to fill, `…/runtimes/engine`. */
  out: string
  buildId: BuildId
  /** Marks the fence module, so that a build can be told apart. */
  marker: string
}

/** Builds the packaged engine into `out`, on the Node this repository pins. Nothing of it is left anywhere else. */
export async function buildEngineRuntime(input: EngineRuntimeInput) {
  const platform = `${process.platform}-${process.arch}` as NodePlatform
  if (!(platform in NODE_ARCHIVES)) throw new Error(`no Node is pinned for ${platform}`)
  const at = (file: string) => join(input.out, file)
  const work = mkdtempSync(join(tmpdir(), "native-engine-"))
  const [builtEngine, builtExt] = [join(work, "engine"), join(work, "ext")]
  try {
    const placed = await placeNode(platform, at("node"))
    const node = askNode(placed)
    await Promise.all([
      run([process.execPath, "scripts/build-engine.ts", "--out", builtEngine, "--build", input.buildId], uiMac),
      run([process.execPath, "scripts/build.ts", "--out", builtExt], join(repository, "packages/ext")),
    ])

    writeFileSync(at(ENGINE_FILES.engine), `${CJS_SHIM}\n${readFileSync(join(builtEngine, ENGINE_FILES.engine), "utf8")}`)
    cpSync(join(builtEngine, "assets"), at("assets"), { recursive: true })
    installExtension(builtExt, at("codepuppy-ext"))
    const { buildFenceAddon } = await import("../../packages/ui-mac/scripts/build-fence-addon")
    buildFenceAddon({ out: at(ENGINE_FILES.fence), buildId: input.marker })
    // The linker names a module after the path it was written to; changing the name takes a new signature.
    await run(["install_name_tool", "-id", `@rpath/${basename(ENGINE_FILES.fence)}`, at(ENGINE_FILES.fence)])
    await run(["codesign", "--force", "--sign", "-", at(ENGINE_FILES.fence)])
    await Promise.all([
      bundle(sidecar, input.out, "sidecar", node),
      bundle(join(uiMac, "src/main/execution-file-worker.ts"), input.out, "execution-file-worker", node),
    ])
    // Declares what is there: this candidate carries no Office, video or computer-use server.
    mkdirSync(dirname(at(ENGINE_FILES.office)), { recursive: true })
    writeFileSync(at(ENGINE_FILES.office), `${JSON.stringify({ formats: {} }, null, 2)}\n`)
    const engineVersion = JSON.parse(readFileSync(join(repository, "packages/core/package.json"), "utf8")).version as string
    return { nodeVersion: placed.version, engineVersion }
  } finally {
    rmSync(work, { recursive: true, force: true })
  }
}
