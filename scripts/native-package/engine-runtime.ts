// The engine a native candidate carries: the official OpenCode bundle, the sidecar that hosts it and the Code Puppy extension,
// each as one file that a plain Node runs. Nothing here is a second build of them: the engine and the extension come out of
// their own build scripts, and the sidecar is `packages/ui-mac/src/main/sidecar.ts`, the entry the shipping desktop runs.
import { createHash } from "node:crypto"
import { chmodSync, cpSync, existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { basename, dirname, join, relative, resolve } from "node:path"
import { ENGINE_FILES } from "./candidate"

export const repository = resolve(import.meta.dirname, "../..")
const uiMac = join(repository, "packages/ui-mac")
const builtEngine = join(uiMac, "dist-engine")
const builtExt = join(repository, "packages/ext/dist")

/** The four names `build-engine.ts` leaves to the file around its bundle; here the bundle is a file of its own. */
const CJS_SHIM = [
  `import __cjs_mod__ from "node:module"`,
  `const __filename = import.meta.filename`,
  `const __dirname = import.meta.dirname`,
  `const require = __cjs_mod__.createRequire(import.meta.url)`,
].join("\n")

const sidecar = join(uiMac, "src/main/sidecar.ts")
const NODE_HTTP = "\0codepuppy:node-http"

/**
 * `sidecar.ts` sends the engine's requests through the policy proxy with `http.setGlobalProxyFromEnv()`, which the Node 22 of a
 * candidate does not have yet. There the same is done with what it is made of: an agent that reads the proxy variables, for
 * `node:http` and `node:https`, and for `fetch`.
 */
const nodeHttp = (undici: string) => `
import http from "node:http"
import https from "node:https"
import { EnvHttpProxyAgent, setGlobalDispatcher } from ${JSON.stringify(undici)}
export * from "node:http"
export function setGlobalProxyFromEnv() {
  if (http.setGlobalProxyFromEnv) return http.setGlobalProxyFromEnv()
  const agent = { keepAlive: true, scheduling: "lifo", timeout: 5_000, proxyEnv: process.env }
  http.globalAgent = new http.Agent(agent)
  https.globalAgent = new https.Agent(agent)
  setGlobalDispatcher(new EnvHttpProxyAgent())
}
`

/**
 * The Node that runs the sidecar also runs its fenced file worker. Without the line the sidecar takes the program it runs in for
 * an Electron helper and starts the worker as one (`execution-spawn-floor.ts`).
 */
const NODE_OF_THE_BOOTSTRAP = "nodeExecutable: bootstrap.launchers?.node,"

const replacesHttp = (id: string, importer: string | undefined) => id === "node:http" && importer === sidecar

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
async function bundle(entry: string, out: string, name: string, node: StandaloneNode) {
  const builtin = (id: string) => id.startsWith("node:") || node.modules.has(id)
  const require = createRequire(join(uiMac, "package.json"))
  // The Vite of the desktop; this folder depends on nothing itself.
  const { build } = await import(require.resolve("vite"))
  const { packageManagerScannerPlugin } = await import("../../packages/ui-mac/scripts/package-manager-build")
  // The undici of the engine's own platform package, by its place: Bun answers the bare name with a module of its own.
  const undici = join(realpathSync(join(uiMac, "node_modules/@effect/platform-node")), "../../undici/index.js")
  const modules: string[] = []
  const imports = new Set<string>()
  const native = {
    name: "codepuppy:native-sidecar",
    enforce: "pre",
    resolveId(id: string, importer?: string) {
      if (id === "virtual:opencode-server") return { id: `./${ENGINE_FILES.engine}`, external: true }
      if (replacesHttp(id, importer)) return NODE_HTTP
    },
    load(id: string) {
      if (id === NODE_HTTP) return nodeHttp(undici)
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
      target: "node22",
      outDir: out,
      emptyOutDir: false,
      copyPublicDir: false,
      minify: false,
      rollupOptions: {
        input: { [name]: entry },
        external: (id: string, importer?: string) => builtin(id) && !replacesHttp(id, importer),
        output: { format: "es", entryFileNames: "[name].js", inlineDynamicImports: true, banner: CJS_SHIM },
      },
    },
  })
  // Some modules have no name but the one with the scheme, and are in no list: that Node says whether it has them.
  const outside = `JSON.stringify(${JSON.stringify([...imports])}.filter((id) => !require("node:module").isBuiltin(id)))`
  const missing = JSON.parse(await run([node.path, "-p", outside], "/")) as string[]
  if (missing.length > 0) throw new Error(`${name} is not self-contained: ${missing.join(", ")}`)
  if (entry === sidecar && !modules.includes(NODE_HTTP)) throw new Error("the sidecar would not use the policy proxy on Node 22")
  const host = modules.filter((id) => /\/src\/(renderer|preload)\/|\/src\/main\/(index|windows|menu|updater)\.ts$|\/node_modules\/electron\//.test(id))
  if (host.length > 0) throw new Error(`${name} contains the TypeScript desktop: ${host.map((id) => relative(repository, id)).join(", ")}`)
}

/** The extension as it is built, without the folder of the build machine that bundling wrote into it. */
function installExtension(out: string) {
  mkdirSync(out, { recursive: true })
  const server = readFileSync(join(builtExt, "server.js"), "utf8")
  // Its CommonJS photon looks for its own module beside `__dirname`; the bundler laid that file beside the bundle.
  const neutral = server.replace(/var __dirname = "[^"\n]*"/g, "var __dirname = import.meta.dirname").replace(/\n\/\/# sourceMappingURL=.*\n?$/, "\n")
  writeFileSync(join(out, "server.js"), neutral)
  // The engine compares the module it loads with this digest (`packages/ext/scripts/build.ts`).
  const manifest = JSON.parse(readFileSync(join(builtExt, "bundled-tools.json"), "utf8"))
  if (typeof manifest.moduleSha256 !== "string") throw new Error("bundled-tools.json names no moduleSha256")
  manifest.moduleSha256 = createHash("sha256").update(neutral).digest("hex")
  writeFileSync(join(out, "bundled-tools.json"), `${JSON.stringify(manifest, null, 2)}\n`)
  for (const file of new Bun.Glob("*.wasm").scanSync(builtExt)) cpSync(join(builtExt, file), join(out, file))
}

export interface EngineRuntimeInput {
  /** The folder to fill, `…/runtimes/engine`. */
  out: string
  /** The Node to carry. It must run by itself: no Electron and no library of a package manager. */
  node: string
  /** Marks the fence module, so that a build can be told apart. */
  buildId: string
}

export interface StandaloneNode {
  path: string
  version: string
  /** The names of its own modules. Bun, which runs this, has names among its own that Node lacks. */
  modules: ReadonlySet<string>
}

/** Refuses a Node that only runs on the machine it comes from, and Electron under the name of one. */
export async function standaloneNode(node: string): Promise<StandaloneNode> {
  const versions = JSON.parse(await run([node, "-p", "JSON.stringify(process.versions)"], "/")) as Record<string, string>
  if (versions.electron) throw new Error(`${node} is Electron ${versions.electron}`)
  const libraries = (await run(["otool", "-L", node], "/")).split("\n").slice(1).map((line) => line.trim().split(" ")[0]!).filter(Boolean)
  const outside = libraries.filter((library) => !library.startsWith("/usr/lib/") && !library.startsWith("/System/Library/"))
  if (outside.length > 0) throw new Error(`${node} needs ${outside.join(", ")}`)
  const modules = JSON.parse(await run([node, "-p", "JSON.stringify(require('node:module').builtinModules)"], "/")) as string[]
  return { path: node, version: versions.node!, modules: new Set(modules) }
}

/** Builds the packaged engine into `out`. The build folders of the two packages are left as they were found. */
export async function buildEngineRuntime(input: EngineRuntimeInput) {
  const node = await standaloneNode(realpathSync(input.node))
  const made = [builtEngine, builtExt].filter((folder) => !existsSync(folder))
  try {
    await Promise.all([
      run([process.execPath, "scripts/build-engine.ts"], uiMac),
      run([process.execPath, "scripts/build.ts"], join(repository, "packages/ext")),
    ])
    const at = (file: string) => join(input.out, file)
    mkdirSync(dirname(at(ENGINE_FILES.node)), { recursive: true })
    cpSync(node.path, at(ENGINE_FILES.node))
    chmodSync(at(ENGINE_FILES.node), 0o755)
    const license = join(dirname(dirname(node.path)), "LICENSE")
    if (!existsSync(license)) throw new Error(`the licence of ${node.path} is not beside it`)
    cpSync(license, at("node/LICENSE"))

    writeFileSync(at(ENGINE_FILES.engine), `${CJS_SHIM}\n${readFileSync(join(builtEngine, "engine.mjs"), "utf8")}`)
    cpSync(join(builtEngine, "assets"), at("assets"), { recursive: true })
    installExtension(at("codepuppy-ext"))
    const { buildFenceAddon } = await import("../../packages/ui-mac/scripts/build-fence-addon")
    buildFenceAddon({ out: at(ENGINE_FILES.fence), buildId: input.buildId })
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
  } finally {
    for (const folder of made) rmSync(folder, { recursive: true, force: true })
  }
  const engineVersion = JSON.parse(readFileSync(join(repository, "packages/core/package.json"), "utf8")).version as string
  return { nodeVersion: node.version, engineVersion }
}
