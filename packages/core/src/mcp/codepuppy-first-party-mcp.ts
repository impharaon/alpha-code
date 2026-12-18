/** Bundled declarations bind explicit configuration and protected resource bytes, never a server name. */
import { CODEPUPPY_OFFICE_PYTHON_SLOT, officeRuntimePython, type DocumentPythonEnvironment } from "@opencode/util/codepuppy-document"
import type { BundledFirstPartyDeclaration, DeclaredFirstParty, LauncherEnvironment } from "@opencode/util/codepuppy-connector-launch"
import { canonicalJsonDigest } from "@opencode/util/codepuppy-hash"
import { fileSha256 } from "@opencode/util/codepuppy-file-digest"
import { readFileSync, statSync } from "node:fs"
import path from "node:path"

const RESOURCES_SLOT = "{codepuppyResources}"
const WORKSPACE_SLOT = "{workspace}"
const NODE_SLOT = "{codepuppyNode}"
const CACHE_SLOT = "{codepuppyCacheRoot}"

/** A resource path as this platform writes it: Windows commands carry path.join's backslashes (either separator names the same file). */
const nativeSeparators = (file: string) => (process.platform === "win32" ? file.replaceAll("/", "\\") : file)

export function expandFirstPartyCommand(template: readonly string[], resources: string, launchers: LauncherEnvironment, declarationId: string): string[] {
  return expandCommand(template, resources, launchers, declarationId)
}

function expandCommand(template: readonly string[], resources: string, launchers: LauncherEnvironment | undefined, declarationId: string): string[] {
  return template.map((token, index) => {
    if (token.includes(NODE_SLOT)) {
      if (index !== 0 || token !== NODE_SLOT || !launchers || !path.isAbsolute(launchers.node)) throw new Error("invalid bundled Node slot")
      return launchers.node
    }
    if (token.includes(CACHE_SLOT)) {
      const root = launchers?.firstPartyCacheRoots[declarationId]
      if (index === 0 || token !== CACHE_SLOT || !root || !path.isAbsolute(root)) throw new Error("invalid bundled cache slot")
      return root
    }
    if (token.includes(WORKSPACE_SLOT) && (index === 0 || token !== WORKSPACE_SLOT)) throw new Error("invalid bundled workspace slot")
    if (!token.includes(RESOURCES_SLOT)) return token
    // Declarations name the POSIX interpreter; the Windows runtime's is python.exe (officeRuntimePython).
    const member = token === CODEPUPPY_OFFICE_PYTHON_SLOT ? `${RESOURCES_SLOT}/office-runtime/${officeRuntimePython(process.platform)}` : token
    return nativeSeparators(member.split(RESOURCES_SLOT).join(resources))
  })
}

export function commandMatchesTemplate(template: readonly string[], command: readonly unknown[], resources: string, launchers: LauncherEnvironment, declarationId: string): boolean {
  return matchesCommand(template, command, resources, launchers, declarationId)
}

function matchesCommand(template: readonly string[], command: readonly unknown[], resources: string, launchers: LauncherEnvironment | undefined, declarationId: string) {
  try {
    const expanded = expandCommand(template, resources, launchers, declarationId)
    return expanded.length === command.length && expanded.every((token, index) => {
      const actual = command[index]
      if (index > 0 && token === WORKSPACE_SLOT) return actual === WORKSPACE_SLOT || (typeof actual === "string" && path.isAbsolute(actual) && !actual.split(/[\\/]/).includes(".."))
      if (template[index]!.includes(RESOURCES_SLOT)) return typeof actual === "string" && nativeSeparators(actual) === token
      return token === actual
    })
  } catch {
    return false
  }
}

const relativeMember = (value: unknown): value is string => typeof value === "string" && value !== "" && !value.includes("\\") && !value.includes(":") && !value.startsWith("/") && value.split("/").every((part) => part !== "" && part !== "." && part !== "..")
const stringRecord = (value: unknown): value is Record<string, string> => record(value) && Object.values(value).every((item) => typeof item === "string")

function isDeclaration(value: unknown): value is BundledFirstPartyDeclaration {
  if (!record(value) || !Array.isArray(value.command) || value.command.length === 0 || !value.command.every((item) => typeof item === "string") || !stringRecord(value.environment) || !(value.cwd === null || typeof value.cwd === "string") || !record(value.codeSha256) || Object.keys(value.codeSha256).length === 0 || !Array.isArray(value.tools)) return false
  if (!Object.entries(value.codeSha256).every(([file, digest]) => relativeMember(file) && typeof digest === "string" && /^[a-f0-9]{64}$/.test(digest))) return false
  if (value.recipe === undefined) return true
  if (!Array.isArray(value.recipe)) return false
  const ids = new Set<string>()
  return value.recipe.every((recipe) => {
    if (!record(recipe) || typeof recipe.id !== "string" || !relativeMember(recipe.id) || ids.has(recipe.id) || !["file", "zip", "tar.gz", "tar.bz2", "tar.xz"].includes(String(recipe.archive)) || !relativeMember(recipe.entry) || !Array.isArray(recipe.required) || !recipe.required.every(relativeMember) || !recipe.required.includes(recipe.entry)) return false
    ids.add(recipe.id)
    return true
  })
}

/** The bundled manifest as decoded JSON; throws when it cannot be read or decoded. */
export function readFirstPartyManifest(manifestPath: string, readFile: (file: string) => Uint8Array): unknown {
  return JSON.parse(new TextDecoder().decode(readFile(manifestPath)))
}

/**
 * #233, #2000 item 21: decoded bundled manifests by path. The manifest ships in the signed application bundle; it is read and
 * decoded again only when its file version (device, inode, size, modification and change time — the identity `fileSha256` keys
 * the protected code's digests on) changed. Throws when the file cannot be stat'ed, read or decoded.
 *
 * One cache per process: the engine's copy of this module and every Location's evaluation of the ext bundle (which inlines it
 * and is loaded at a fresh address each time) share it through the process-level registry slot, as the other process-level
 * Code Puppy state does. The decoded value is frozen: it is only read (`declaredFirstPartyBinding` hands each caller a copy).
 */
const MANIFESTS = Symbol.for("codepuppy.first-party-manifests")
type DecodedManifest = { readonly version: string; readonly manifest: unknown }
const manifests = () => ((globalThis as { [MANIFESTS]?: Map<string, DecodedManifest> })[MANIFESTS] ??= new Map())
const frozen = (value: unknown): unknown => {
  if (typeof value === "object" && value !== null && !Object.isFrozen(value)) {
    Object.freeze(value)
    for (const item of Object.values(value)) frozen(item)
  }
  return value
}
export function bundledFirstPartyManifest(file: string): unknown {
  const stat = statSync(file, { bigint: true })
  const version = `${stat.dev}\0${stat.ino}\0${stat.size}\0${stat.mtimeNs}\0${stat.ctimeNs}`
  const known = manifests().get(file)
  if (known?.version === version) return known.manifest
  const manifest = frozen(readFirstPartyManifest(file, readFileSync))
  manifests().set(file, { version, manifest })
  return manifest
}

/**
 * Missing launcher context can only attest resource-only native declarations while host composition is pending.
 * `manifestOf` supplies the decoded manifest (default: read it now); its value is only read, never changed.
 */
export function declaredFirstPartyBinding(
  _name: string,
  entry: unknown,
  manifestPath: string | undefined,
  readFile: (file: string) => Uint8Array,
  pythonEnvironment?: DocumentPythonEnvironment,
  launchers?: LauncherEnvironment,
  manifestOf: (manifestPath: string) => unknown = (file) => readFirstPartyManifest(file, readFile),
) {
  if (!manifestPath || !record(entry) || entry.type !== "local" || !Array.isArray(entry.command)) return undefined
  if (!entry.command.every((token: unknown): token is string => typeof token === "string")) return undefined
  const command = entry.command
  if (entry.environment !== undefined && !stringRecord(entry.environment)) return undefined
  try {
    const manifest: unknown = manifestOf(manifestPath)
    if (!record(manifest) || !record(manifest.formats)) return undefined
    const resources = path.dirname(path.dirname(manifestPath))
    for (const [id, declaration] of Object.entries(manifest.formats)) {
      if (!isDeclaration(declaration) || !matchesCommand(declaration.command, command, resources, launchers, id)) continue
      // Only the native Office command receives the host's per-Location Python projection.
      const office = declaration.command.includes(`${RESOURCES_SLOT}/office-mcp/server.py`)
      const expectedEnvironment = { ...declaration.environment, ...(office && entry.disabled !== true ? pythonEnvironment : undefined) }
      if (canonicalJsonDigest(entry.environment ?? {}) !== canonicalJsonDigest(expectedEnvironment) || (entry.cwd ?? null) !== declaration.cwd) continue
      // codepuppy(#2000 F7): each protected file is hashed once per version, not on every config rebuild.
      if (!Object.entries(declaration.codeSha256).every(([file, digest]) => fileSha256(path.join(resources, file), readFile) === digest)) continue
      const recipeSha256 = pinnedRecipeSha256(declaration.recipe)
      const declarationSha256 = canonicalJsonDigest({ kind: "codepuppy-bundled-mcp-declaration", command: declaration.command, environment: declaration.environment, cwd: declaration.cwd, codeSha256: declaration.codeSha256, tools: declaration.tools, recipeSha256 }).slice("sha256:".length)
      // codepuppy(#2000 item 21): the decoded manifest may be shared by every caller in the process (bundledFirstPartyManifest).
      // What leaves here is this caller's own copy, as a fresh read was: the tool registry keeps these objects and a plugin's
      // tool editor may change them, which must never reach another folder's declaration.
      const own = structuredClone({ tools: declaration.tools, recipe: declaration.recipe, environment: declaration.environment })
      const declared: DeclaredFirstParty = { tools: own.tools, ...(own.recipe === undefined ? {} : { recipe: own.recipe }), declarationSha256, recipeSha256 }
      return {
        declaration: declared,
        // codepuppy(#2000): the one declaration that receives the per-Location document Python setting.
        office,
        // Only tokens actually present in this verified template are stable host positions.
        // Workspace/resource/literal arguments keep their current binding semantics.
        binding: declaration.command.some((token) => token === NODE_SLOT || token === CACHE_SLOT) ? {
          command: declaration.command.map((token, index) => token === NODE_SLOT || token === CACHE_SLOT ? token : command[index]!),
          environment: own.environment,
          cwd: declaration.cwd,
        } : undefined,
      }
    }
  } catch {
    // Invalid manifest / unreadable protected code is untrusted, not an application failure.
  }
  return undefined
}

/** VIDEO-L1-v2 §4.3's recipe digest; it also names the prepared entry root. */
export function pinnedRecipeSha256(recipe: BundledFirstPartyDeclaration["recipe"]) {
  return canonicalJsonDigest({ kind: "codepuppy-pinned-entry-recipe", recipe: recipe ?? [] }).slice("sha256:".length)
}

/** Existing declaration contract; binding facts remain a host-private companion. */
export function declaredFirstPartyTools(...input: Parameters<typeof declaredFirstPartyBinding>): DeclaredFirstParty | undefined {
  return declaredFirstPartyBinding(...input)?.declaration
}

/** A declared definition in the shape `tools/list` produces (packages/core/src/mcp/client.ts `Tool`). */
export interface DeclaredTool {
  readonly name: string
  readonly title?: string
  readonly description?: string
  readonly inputSchema: { readonly type: "object"; readonly [key: string]: unknown }
  readonly outputSchema?: Record<string, unknown>
  readonly annotations?: Record<string, unknown>
}

const record = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value)

/** The bundled declaration as listed tools, or undefined when the entry is not bound to the bundle. */
export function declaredListedTools(
  name: string,
  entry: unknown,
  manifestPath: string | undefined,
  readFile: (file: string) => Uint8Array,
  pythonEnvironment?: DocumentPythonEnvironment,
  launchers?: LauncherEnvironment,
): DeclaredTool[] | undefined {
  return listedFirstPartyTools(declaredFirstPartyTools(name, entry, manifestPath, readFile, pythonEnvironment, launchers))
}

/** One projection for eager declarations and the managed client's live-list comparison. */
export function listedFirstPartyTools(declared: DeclaredFirstParty | undefined): DeclaredTool[] | undefined {
  const tools = declared?.tools.flatMap((tool): DeclaredTool[] => {
    if (!record(tool) || typeof tool.name !== "string" || tool.name === "" || !record(tool.inputSchema)) return []
    return [
      {
        name: tool.name,
        ...(typeof tool.title === "string" ? { title: tool.title } : {}),
        ...(typeof tool.description === "string" ? { description: tool.description } : {}),
        inputSchema: { ...tool.inputSchema, type: "object" },
        ...(record(tool.outputSchema) ? { outputSchema: tool.outputSchema } : {}),
        ...(record(tool.annotations) ? { annotations: tool.annotations } : {}),
      },
    ]
  })
  return tools && tools.length > 0 ? tools : undefined
}

const canonical = (value: unknown): string =>
  JSON.stringify(value, (_key, item) =>
    record(item) ? Object.fromEntries(Object.entries(item).filter(([, v]) => v !== undefined).sort(([a], [b]) => a.localeCompare(b))) : item,
  )

const definition = (tool: { name: string; description?: string; inputSchema: unknown; outputSchema?: unknown }) =>
  canonical({ name: tool.name, description: tool.description, inputSchema: tool.inputSchema, outputSchema: tool.outputSchema })

/** Whether a connected server's listed tool is the declared one (what the model planned against). */
export const sameTool = (
  a: { name: string; description?: string; inputSchema: unknown; outputSchema?: unknown },
  b: { name: string; description?: string; inputSchema: unknown; outputSchema?: unknown },
) => definition(a) === definition(b)

/** Whether a connected server lists exactly its declaration; anything else refutes the declaration. */
export const listsDeclaration = (
  declared: ReadonlyArray<DeclaredTool>,
  listed: ReadonlyArray<{ name: string; description?: string; inputSchema: unknown; outputSchema?: unknown }>,
) =>
  declared.length === listed.length &&
  declared.every((tool) => listed.some((live) => live.name === tool.name && sameTool(tool, live)))
