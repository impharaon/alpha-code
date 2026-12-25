import { cpSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs"
import { builtinModules } from "node:module"
import { dirname, join, relative, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import type { BuildConfig } from "bun"
import type { UserConfig } from "electron-vite"
import { build as viteBuild } from "vite"
import { buildIdentityDefine } from "./build-identity"
import { packageManagerScannerCode } from "../../ext/scripts/package-manager-build"
import { resolveTargetArch } from "../../ext/scripts/program-artifacts"
import { nodePtyPackage, resolveMacTargetArch } from "./target-arch"

import type { DesktopTarget } from "../../ext/host/shared/desktop-target.ts"
export type { DesktopTarget }
export type BuildChannel = "dev" | "beta" | "prod"
export type BuildEnvironment = "dev" | "staging" | "prod"
export type MainBuildIdentity = ReturnType<typeof buildIdentityDefine>
export interface MainBuildContext {
  packageDir: string
  target: DesktopTarget
  channel: BuildChannel
  environment: BuildEnvironment
  mode: "development" | "production"
  identity: MainBuildIdentity
}
export type PersistedMainBuildContext = Omit<MainBuildContext, "packageDir">
export type MainEngineSource = { kind: "built-engine" } | { kind: "packaged-engine"; mainDirectory: string }
export interface MainBuildRequest {
  context: MainBuildContext
  entrypoints: Readonly<Record<string, string>>
  outDirectory: string
  engine: MainEngineSource
}
export interface MainBuildContract {
  define: Readonly<Record<string, string>>
  external: readonly string[]
  bundle: readonly string[]
  aliases: readonly { find: string; replacement: string }[]
  banner: string
  virtualModules: Readonly<Record<"virtual:opencode-server" | "virtual:codepuppy-shell-scan",
    { kind: "file"; path: string; external: boolean } | { kind: "source"; contents: string; loader: "ts" }>>
  entrypoints: Readonly<Record<string, string>>
  assets: readonly { from: string; to: string }[]
}

export function createMainBuildContext(
  packageDir = resolve(dirname(fileURLToPath(import.meta.url)), ".."),
  mode: MainBuildContext["mode"] = (process.env.NODE_ENV_ELECTRON_VITE ?? process.env.NODE_ENV) === "development" ? "development" : "production",
  env = process.env,
): MainBuildContext {
  const environment = env.ALPHA_ENV
  if (environment !== "prod" && environment !== "staging" && environment !== "dev")
    throw new Error("[environments] ALPHA_ENV must be prod, staging or dev")
  // "latest" is not a channel here: it fails closed below (design §4.1 / §4.8).
  const channel = env.OPENCODE_CHANNEL || "dev"
  if (channel !== "dev" && channel !== "beta" && channel !== "prod") throw new Error("Invalid OPENCODE_CHANNEL")
  const target: DesktopTarget = process.platform === "darwin"
    ? { platform: "darwin", arch: resolveMacTargetArch(env) }
    : { platform: "win32", arch: "x64" }
  if (process.platform !== "darwin" && (process.platform !== "win32" || resolveTargetArch(env) !== "x64"))
    throw new Error("Unsupported desktop target")
  return { packageDir, target, channel, environment, mode, identity: buildIdentityDefine(channel, env, packageDir) }
}

// The production build's identity travels outside ASAR; replacement entries must not regenerate it.
export function readMainBuildContext(packageDir: string, mainDirectory = join(packageDir, "out/main")): MainBuildContext {
  const value = JSON.parse(readFileSync(join(mainDirectory, "build-context.json"), "utf8")) as PersistedMainBuildContext
  if (!value || !["dev", "beta", "prod"].includes(value.channel) || !["dev", "staging", "prod"].includes(value.environment) ||
    !["development", "production"].includes(value.mode) ||
    !(value.target?.platform === "darwin" && value.target.arch === "arm64" || value.target?.platform === "win32" && value.target.arch === "x64") ||
    !value.identity || !["COMMIT", "DATE", "ORIGIN"].every((key) => {
      const encoded = value.identity[`import.meta.env.CODEPUPPY_BUILD_${key}` as keyof MainBuildIdentity]
      return typeof encoded === "string" && typeof JSON.parse(encoded) === "string"
    })) throw new Error("Invalid main build context")
  return { ...value, packageDir }
}

export function createMainBuildContract(input: MainBuildRequest): MainBuildContract {
  const context = input.context
  const bundle = ["@codepuppy/contracts-consumer", "@codepuppy/kernel"]
  const dependencies = JSON.parse(readFileSync(join(context.packageDir, "package.json"), "utf8")).dependencies as Record<string, string>
  const engine = input.engine
  const chunks = engine.kind === "packaged-engine"
    ? readdirSync(join(engine.mainDirectory, "chunks")).filter((name) => /^engine-.*\.js$/.test(name))
    : []
  if (engine.kind === "packaged-engine" && chunks.length !== 1) throw new Error(`Expected one packaged engine chunk, found ${chunks.length}`)
  return {
    define: {
      "import.meta.env.OPENCODE_CHANNEL": JSON.stringify(context.channel),
      "import.meta.env.ALPHA_ENV": JSON.stringify(context.environment),
      "import.meta.env.DEV": JSON.stringify(context.mode === "development"),
      "import.meta.env.PROD": JSON.stringify(context.mode === "production"),
      ...context.identity,
    },
    external: [...new Set(["electron", ...builtinModules, ...builtinModules.map((name) => name.startsWith("node:") ? name : `node:${name}`),
      ...Object.keys(dependencies).filter((name) => !bundle.includes(name)), nodePtyPackage(context.target.platform, context.target.arch)])],
    bundle,
    aliases: [
      { find: "@lydell/node-pty", replacement: nodePtyPackage(context.target.platform, context.target.arch) },
      { find: "@codepuppy/kernel", replacement: resolve(context.packageDir, "../codepuppy-kernel/src") },
    ],
    // Keep byte-identical to electron-vite's Node 20.11+ shim to prevent its regex reinsertion.
    // engine.mjs intentionally omits these declarations.
    banner: `
// -- CommonJS Shims --
import __cjs_mod__ from 'node:module';
const __filename = import.meta.filename;
const __dirname = import.meta.dirname;
const require = __cjs_mod__.createRequire(import.meta.url);
`,
    virtualModules: {
      "virtual:opencode-server": engine.kind === "built-engine"
        ? { kind: "file", path: join(context.packageDir, "dist-engine/engine.mjs"), external: false }
        : { kind: "file", path: `./${relative(resolve(input.outDirectory), join(engine.mainDirectory, "chunks", chunks[0]!)).split("\\").join("/")}`, external: true },
      "virtual:codepuppy-shell-scan": { kind: "source", contents: packageManagerScannerCode(), loader: "ts" },
    },
    entrypoints: input.entrypoints,
    assets: engine.kind === "built-engine" ? [{ from: join(context.packageDir, "dist-engine/assets"), to: "chunks/assets" }] : [],
  }
}

/**
 * #1891: entries the bundled Node launcher runs outside Electron. That Node cannot read app.asar, so each one is a single
 * self-contained file (only Node builtins external) that the package unpacks from the archive.
 */
export type NodeEntrypoints = Readonly<Record<string, string>>

export function mainBuildForVite(input: MainBuildRequest & { nodeEntrypoints?: NodeEntrypoints }): NonNullable<UserConfig["main"]> {
  const contract = createMainBuildContract(input)
  const builtins = [...new Set([...builtinModules, ...builtinModules.map((name) => (name.startsWith("node:") ? name : `node:${name}`))])]
  const buildNodeEntrypoint = (name: string, entry: string, outDir: string) =>
    viteBuild({
      configFile: false,
      root: input.context.packageDir,
      mode: input.context.mode,
      logLevel: "warn",
      define: { ...contract.define },
      resolve: { alias: [...contract.aliases] },
      ssr: { noExternal: true, target: "node" },
      build: {
        ssr: true,
        outDir,
        emptyOutDir: false,
        copyPublicDir: false,
        minify: false,
        rollupOptions: {
          input: { [name]: entry },
          external: builtins,
          output: { format: "es", entryFileNames: "[name].js", inlineDynamicImports: true, banner: contract.banner },
        },
      },
    })
  return {
    define: { ...contract.define },
    resolve: { alias: [...contract.aliases] },
    build: {
      outDir: input.outDirectory,
      externalizeDeps: false,
      rollupOptions: {
        input: { ...contract.entrypoints },
        // An array, not a function: electron-vite merges its own external array with ours (Vite mergeConfig concatenates), and Rollup
        // turns an array into a Set of strings / regexps — a function inside that array is never called (#1882 R2 Blocker).
        external: contract.external.flatMap((name) => [name, new RegExp(`^${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/`)]),
        output: { banner: contract.banner },
      },
    },
    plugins: [{
      name: "codepuppy:main-build-contract",
      enforce: "pre",
      resolveId(id) {
        const module = contract.virtualModules[id as keyof typeof contract.virtualModules]
        if (!module) return
        if (module.kind === "source") return `/virtual/${id.slice("virtual:".length)}.ts`
        if (module.external) return { id: module.path, external: true }
        return this.resolve(module.path)
      },
      load(id) {
        const entry = Object.entries(contract.virtualModules).find(([name]) => id === `/virtual/${name.slice("virtual:".length)}.ts`)
        if (entry?.[1].kind === "source") return entry[1].contents
      },
      async writeBundle(options) {
        for (const asset of contract.assets) cpSync(asset.from, join(options.dir!, asset.to), { recursive: true })
        const { packageDir, ...context } = input.context
        writeFileSync(join(options.dir!, "build-context.json"), JSON.stringify(context))
        for (const [name, entry] of Object.entries(input.nodeEntrypoints ?? {})) await buildNodeEntrypoint(name, entry, options.dir!)
      },
    }],
  }
}

export function mainBuildForBun(input: MainBuildRequest): BuildConfig {
  const contract = createMainBuildContract(input)
  return {
    entrypoints: Object.values(contract.entrypoints),
    outdir: input.outDirectory,
    naming: "[name].js",
    target: "node",
    format: "esm",
    define: { ...contract.define },
    external: [...contract.external],
    banner: contract.banner,
    plugins: [{ name: "codepuppy:main-build-contract", setup(build) {
      build.onResolve({ filter: /^@/ }, ({ path }) => {
        const alias = contract.aliases.find((alias) => path === alias.find || path.startsWith(`${alias.find}/`))
        if (!alias) return
        const file = alias.replacement + path.slice(alias.find.length)
        if (contract.external.some((name) => file === name || file.startsWith(`${name}/`))) return { path: file, external: true }
        // Kernel's source exports are .ts files; resolve both its root and subpaths.
        return { path: [file, `${file}.ts`, join(file, "index.ts")].find((candidate) => statSync(candidate, { throwIfNoEntry: false })?.isFile()) ?? file }
      })
      build.onResolve({ filter: /^virtual:/ }, ({ path }) => {
        const module = contract.virtualModules[path as keyof typeof contract.virtualModules]
        if (!module) return
        return module.kind === "file" ? { path: module.path, external: module.external } : { path, namespace: "main-build-source" }
      })
      build.onLoad({ filter: /.*/, namespace: "main-build-source" }, ({ path }) => {
        const module = contract.virtualModules[path as keyof typeof contract.virtualModules]
        if (module?.kind === "source") return { contents: module.contents, loader: module.loader }
      })
      build.onEnd((result) => {
        if (!result.success) return
        for (const asset of contract.assets) cpSync(asset.from, join(input.outDirectory, asset.to), { recursive: true })
      })
    } }],
  }
}
