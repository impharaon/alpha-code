import { KERNEL_REVISION, requiredKernelRevision, TARGET_PLATFORMS, pluginExecutableName, pluginRelativePath, pluginTreeDigest, validatePluginStructure } from "./plugin-package"
import type { EntryV2, PluginPackageV2, TreeNode } from "./plugin-package"
import { executableTextParts, privilegedEntryBindings } from "./package-path-bindings"

export type KernelErrorCode =
  | "schema" | "unknown-field" | "bad-id" | "bad-name" | "duplicate-entry" | "path-escape"
  | "missing-file" | "risk-mismatch" | "kernel-too-old" | "too-many-entries"
export type KernelError = { code: KernelErrorCode; path: string; detail: string }
export type PackageDecodeResult = { ok: true; value: PluginPackageV2 } | { ok: false; errors: KernelError[] }

/** Strict V2 decoding; a newer grammar is never partially interpreted. */
export function decodePluginPackageV2(input: unknown): PackageDecodeResult {
  try { return decode(input) } catch { return { ok: false, errors: [{ code: "schema", path: "", detail: "Invalid package value" }] } }
}

function decode(input: unknown): PackageDecodeResult {
  if (!record(input)) return failure("schema", "", "Expected a package object")
  if (record(input.requires) && revision(input.requires.kernelRevision) && input.requires.kernelRevision > KERNEL_REVISION)
    return failure("kernel-too-old", "/requires/kernelRevision", "Package requires a newer kernel")
  const errors: KernelError[] = []
  checkKeys(input, ["schema", "id", "provider", "name", "version", "description", "presentation", "source", "entries", "secrets", "options", "defaults", "diagnostics", "ownership", "requires", "risk", "materialization", "tree", "treeDigest", "platformTrees", "link"], "", errors)
  if (input.schema !== "codepuppy.plugin-package.v2") errors.push(error("schema", "/schema", "Expected codepuppy.plugin-package.v2"))
  if (!packageId(input.id)) errors.push(error("bad-id", "/id", "Invalid package ID"))
  if (!["claude-code", "codex", "opencode", "mcp-registry", "skill", "bundled"].includes(String(input.provider))) errors.push(error("schema", "/provider", "Invalid provider"))
  if (!extensionName(input.name)) errors.push(error("bad-name", "/name", "Invalid package name"))
  if (!optionalString(input.version) || !optionalString(input.description)) errors.push(error("schema", "", "Invalid version or description"))
  if (input.presentation !== undefined) {
    if (!record(input.presentation)) errors.push(error("schema", "/presentation", "Expected presentation metadata"))
    if (record(input.presentation)) {
      checkKeys(input.presentation, ["displayName", "category", "license", "tools", "runtimeDep", "locales"], "/presentation", errors)
      for (const field of ["displayName", "category", "license", "runtimeDep"]) {
        const value = input.presentation[field]
        if (value !== undefined && !presentationString(value)) errors.push(error("schema", "/presentation/" + field, "Expected a non-empty string of at most 256 characters"))
      }
      if (input.presentation.tools !== undefined && (!Array.isArray(input.presentation.tools) || !input.presentation.tools.every(presentationString)))
        errors.push(error("schema", "/presentation/tools", "Expected non-empty tool names of at most 256 characters"))
      if (input.presentation.locales !== undefined) checkLocales(input.presentation.locales, errors)
    }
  }
  if (!record(input.source)) errors.push(error("schema", "/source", "Expected a source"))
  if (record(input.source)) {
    checkKeys(input.source, input.source.kind === "bundled" ? ["kind", "locator"] : ["kind", "locator", "repository", "commit", "pluginPath", "ecosystem", "entryName", "serverName", "version", "integrity"], "/source", errors)
    if (!["folder", "git", "listing", "marketplace", "mcp-registry", "npm", "created", "bundled"].includes(String(input.source.kind)) ||
      typeof input.source.locator !== "string" || !Object.values(input.source).every(part => typeof part === "string") ||
      input.source.ecosystem !== undefined && !["claude", "codex", "opencode"].includes(String(input.source.ecosystem))) errors.push(error("schema", "/source", "Invalid source"))
    if (input.source.kind === "bundled" && !pluginRelativePath(input.source.locator)) errors.push(error("path-escape", "/source/locator", "Bundled locator must be relative"))
  }
  if (!record(input.ownership)) errors.push(error("schema", "/ownership", "Expected ownership"))
  if (record(input.ownership)) {
    checkKeys(input.ownership, ["authored", "curated", "distributed", "supportTier"], "/ownership", errors)
    if (typeof input.ownership.authored !== "string" || typeof input.ownership.curated !== "boolean" ||
      !["codepuppy", "third-party"].includes(String(input.ownership.distributed)) ||
      !["first-party", "curated", "community"].includes(String(input.ownership.supportTier))) errors.push(error("schema", "/ownership", "Invalid ownership"))
  }
  if (!record(input.requires)) errors.push(error("schema", "/requires", "Expected requirements"))
  if (record(input.requires)) {
    checkKeys(input.requires, ["kernelRevision", "platforms"], "/requires", errors)
    if (!revision(input.requires.kernelRevision) || input.requires.platforms !== undefined &&
      (!Array.isArray(input.requires.platforms) || !input.requires.platforms.every(part => part === "darwin" || part === "win32"))) errors.push(error("schema", "/requires", "Invalid requirements"))
  }
  if (!record(input.risk)) errors.push(error("schema", "/risk", "Expected risk"))
  if (record(input.risk)) {
    checkKeys(input.risk, ["hostCode"], "/risk", errors)
    if (typeof input.risk.hostCode !== "boolean") errors.push(error("schema", "/risk/hostCode", "Expected a boolean"))
    if (Array.isArray(input.entries) && input.risk.hostCode !== input.entries.some(entry => record(entry) && entry.kind === "opencode-plugin")) errors.push(error("risk-mismatch", "/risk/hostCode", "Host code risk must match entries"))
  }
  const content = new Map<string, string>()
  if (input.materialization === "copy") {
    if (input.link !== undefined) errors.push(error("schema", "/link", "Copy packages cannot carry a link"))
    checkStructure(input.tree, "tree", "/tree", errors)
    const symlinks = new Map<string, string>()
    if (Array.isArray(input.tree)) input.tree.forEach(node => {
      if (record(node) && node.kind === "symlink" && typeof node.path === "string" && typeof node.target === "string") symlinks.set(node.path, node.target)
    })
    if (Array.isArray(input.tree)) input.tree.forEach((node, index) => {
      if (!record(node)) return
      if (!pluginRelativePath(node.path)) errors.push(error("path-escape", "/tree/" + index + "/path", "Tree path must be relative"))
      if (typeof node.path === "string" && node.kind !== "directory") content.set(node.path, String(node.kind))
      if (node.kind === "symlink" && typeof node.path === "string" && typeof node.target === "string" && symlinkEscapes(node.path, node.target, symlinks)) errors.push(error("path-escape", "/tree/" + index + "/target", "Symlink escapes the package"))
    })
    if (validatePluginStructure(input.tree, "tree").valid && input.treeDigest !== pluginTreeDigest(input.tree as TreeNode[])) errors.push(error("schema", "/treeDigest", "Tree digest does not match"))
    if (input.platformTrees !== undefined) checkPlatformTrees(input, errors)
  } else if (input.materialization === "link") {
    if (input.tree !== undefined || input.treeDigest !== undefined) errors.push(error("schema", "/tree", "Link packages cannot carry a copy tree"))
    checkStructure(input.link, "link", "/link", errors)
    if (record(input.link) && Array.isArray(input.link.topLevel)) input.link.topLevel.forEach(node => {
      if (record(node) && typeof node.path === "string") content.set(node.path, String(node.kind))
    })
  } else errors.push(error("schema", "/materialization", "Expected copy or link"))
  if (input.materialization !== "copy" && input.platformTrees !== undefined) errors.push(error("schema", "/platformTrees", "Only copy packages carry platform trees"))
  const executables: { name: string; path: string; placed: boolean }[] = []
  if (!Array.isArray(input.entries)) errors.push(error("schema", "/entries", "Expected entries"))
  if (Array.isArray(input.entries)) {
    if (input.entries.length > 256) errors.push(error("too-many-entries", "/entries", "At most 256 entries"))
    const seen = new Set<string>()
    const officialRecipe = input.entries.some(item => record(item) && item.kind === "mcp" && item.officialRecipe !== undefined)
    input.entries.forEach((entry, index) => {
      const path = "/entries/" + index
      const valid = checkStructure(entry, "entry", path, errors)
      if (!record(entry)) return
      if (valid) {
        const firstParty = record(input.ownership) && input.ownership.distributed === "codepuppy" &&
          (input.ownership.supportTier === "first-party" || officialRecipe)
        for (const part of privilegedEntryBindings(entry as EntryV2)) {
          if (firstParty && (part.binding === "bundledNode" || part.binding === "bundledOfficePython" ||
            input.provider === "bundled" && record(input.source) && input.source.kind === "bundled")) continue
          errors.push(error("schema", path + part.path, "Privileged host runtime binding requires a first-party package"))
        }
        executables.push(...executableTextParts(entry as EntryV2).map(part => ({ ...part, path: path + part.path })))
      }
      if (entry.kind === "mcp" && entry.officialRecipe !== undefined && Array.isArray(input.secrets)) {
        const secrets = input.secrets.filter(need => record(need) && (need.componentId === entry.id || need.componentId === "$package"))
        const expected = entry.officialRecipe === "dbhub-readonly-v1" || entry.officialRecipe === "dbhub-readonly-v2" ? "DSN" : "GITHUB_PERSONAL_ACCESS_TOKEN"
        if (secrets.length !== 1 || !record(secrets[0]) || secrets[0].id !== expected)
          errors.push(error("schema", path + "/officialRecipe", "Official recipe secret requirements do not match"))
      }
      if (!pluginRelativePath(entry.sourcePath)) errors.push(error("path-escape", path + "/sourcePath", "Entry path must be relative"))
      if (typeof entry.id === "string") {
        if (seen.has(entry.id)) errors.push(error("duplicate-entry", path + "/id", "Duplicate entry ID"))
        seen.add(entry.id)
      }
      if (typeof entry.sourcePath === "string" && !content.has(input.materialization === "link" ? entry.sourcePath.split("/")[0]! : entry.sourcePath)) errors.push(error("missing-file", path + "/sourcePath", "Entry source is missing"))
      if (entry.kind === "opencode-plugin" && record(entry.target) && entry.target.kind === "file") {
        if (!pluginRelativePath(entry.target.entry)) errors.push(error("path-escape", path + "/target/entry", "Plugin target must be relative"))
        if (input.materialization === "copy" && content.get(String(entry.target.entry)) !== "file") errors.push(error("missing-file", path + "/target/entry", "Plugin target must be a tree file"))
      }
    })
  }
  checkNativeEntry(input, executables, errors)
  if (input.options !== undefined) {
    if (!record(input.options)) errors.push(error("schema", "/options", "Expected options"))
    if (record(input.options)) Object.entries(input.options).forEach(([key, value]) => checkStructure(value, "option", "/options/" + pointer(key), errors))
  }
  if (input.defaults !== undefined) {
    if (!record(input.defaults)) errors.push(error("schema", "/defaults", "Expected defaults"))
    if (record(input.defaults)) {
      checkKeys(input.defaults, ["agent"], "/defaults", errors)
      const agent = input.defaults.agent
      if (!optionalString(agent) || agent !== undefined && (!Array.isArray(input.entries) || !input.entries.some(entry => record(entry) && entry.kind === "agent" && entry.id === agent))) errors.push(error("schema", "/defaults/agent", "Default agent must name an agent entry"))
    }
  }
  if (!Array.isArray(input.secrets)) errors.push(error("schema", "/secrets", "Expected secrets"))
  if (Array.isArray(input.secrets)) input.secrets.forEach((need, index) => {
    const path = "/secrets/" + index
    if (!record(need)) { errors.push(error("schema", path, "Invalid secret need")); return }
    checkKeys(need, ["id", "componentId", "label", "description", "helpUrl", "optional", "targets"], path, errors)
    if (typeof need.id !== "string" || typeof need.label !== "string" || typeof need.componentId !== "string" ||
      need.componentId !== "$package" && (!Array.isArray(input.entries) || !input.entries.some(entry => record(entry) && entry.id === need.componentId))) errors.push(error("schema", path, "Invalid secret identity"))
    if (!optionalString(need.description) || !optionalString(need.helpUrl) || (need.optional !== undefined && typeof need.optional !== "boolean")) errors.push(error("schema", path, "Invalid secret metadata"))
    if (!Array.isArray(need.targets)) { errors.push(error("schema", path + "/targets", "Expected secret targets")); return }
    need.targets.forEach((target, index) => {
      if (!record(target)) { errors.push(error("schema", path + "/targets/" + index, "Invalid target")); return }
      checkKeys(target, ["file", "pointer"], path + "/targets/" + index, errors)
      if (!pluginRelativePath(target.file)) errors.push(error("path-escape", path + "/targets/" + index + "/file", "Secret target must be relative"))
      if (typeof target.pointer !== "string") errors.push(error("schema", path + "/targets/" + index + "/pointer", "Expected a pointer"))
    })
  })
  if (!Array.isArray(input.diagnostics)) errors.push(error("schema", "/diagnostics", "Expected diagnostics"))
  if (Array.isArray(input.diagnostics)) input.diagnostics.forEach((item, index) => {
    const path = "/diagnostics/" + index
    if (!record(item)) { errors.push(error("schema", path, "Invalid diagnostic")); return }
    checkKeys(item, ["path", "field", "code", "sourceName", "message"], path, errors)
    if (typeof item.path !== "string" || !optionalString(item.field) || !optionalString(item.sourceName) || typeof item.message !== "string" ||
      !["invalid-definition", "missing-entry", "unresolved-app-id", "native-js-plugin", "unavailable-trigger", "unsupported-host-capability", "unsupported-setting"].includes(String(item.code))) errors.push(error("schema", path, "Invalid diagnostic"))
  })
  if (!errors.length && requiredKernelRevision(input as PluginPackageV2) === 8 && (input.requires as { kernelRevision: number }).kernelRevision < 8)
    errors.push(error("schema", "/requires/kernelRevision", "Connector metadata requires kernel revision 8"))
  return errors.length ? { ok: false, errors } : { ok: true, value: input as PluginPackageV2 }
}

function checkStructure(value: unknown, kind: Parameters<typeof validatePluginStructure>[1], path: string, errors: KernelError[]) {
  const result = validatePluginStructure(value, kind)
  if (!result.valid) errors.push(error(result.unknownField === undefined ? "schema" : "unknown-field", path + (result.unknownField ?? ""), "Invalid " + kind))
  return result.valid
}
/** KR 5: each platform overlay adds files to the common tree, and names its native executables. */
function checkPlatformTrees(input: Record<string, unknown>, errors: KernelError[]) {
  const value = input.platformTrees
  if (!record(value) || !Object.keys(value).length) { errors.push(error("schema", "/platformTrees", "Expected platform trees")); return }
  const common = validatePluginStructure(input.tree, "tree").valid ? input.tree as TreeNode[] : undefined
  const nameSets: string[] = []
  for (const [platform, item] of Object.entries(value)) {
    const path = "/platformTrees/" + pointer(platform)
    if (!(TARGET_PLATFORMS as readonly string[]).includes(platform)) { errors.push(error("unknown-field", path, "Unknown target platform")); continue }
    if (!record(item)) { errors.push(error("schema", path, "Expected a platform tree")); continue }
    checkKeys(item, ["tree", "treeDigest", "executables"], path, errors)
    const tree = checkStructure(item.tree, "tree", path + "/tree", errors) ? item.tree as TreeNode[] : undefined
    if (tree?.some(node => node.kind === "symlink")) errors.push(error("schema", path + "/tree", "Platform trees cannot contain symlinks"))
    if (tree && item.treeDigest !== pluginTreeDigest(tree)) errors.push(error("schema", path + "/treeDigest", "Tree digest does not match"))
    if (tree && common && !validatePluginStructure([...common, ...tree], "tree").valid) errors.push(error("schema", path + "/tree", "Platform tree conflicts with the common tree"))
    if (!record(item.executables)) { errors.push(error("schema", path + "/executables", "Expected executables")); continue }
    const declared = Object.entries(item.executables)
    if (!declared.length) errors.push(error("missing-file", path + "/executables", "Expected at least one executable"))
    nameSets.push(declared.map(([name]) => name).sort().join("\0"))
    const windows = platform.startsWith("win32-")
    for (const [name, file] of declared) {
      const at = path + "/executables/" + pointer(name)
      const node = tree?.find(node => node.path === file)
      if (!pluginExecutableName(name) || node?.kind !== "file") { errors.push(error("missing-file", at, "Executable must name a file of this platform tree")); continue }
      if (!(node.mode & 0o111)) errors.push(error("schema", at, "Executable file must carry an execute bit"))
      if (/\.exe$/i.test(node.path) !== windows) errors.push(error("schema", at, windows ? "Windows executables end in .exe" : "macOS executables do not end in .exe"))
    }
  }
  if (new Set(nameSets).size > 1) errors.push(error("schema", "/platformTrees", "Every platform declares the same executables"))
}
/** A native executable is first-party only, needs KR 5, and runs only as a whole stdio MCP command item. */
function checkNativeEntry(input: Record<string, unknown>, executables: { name: string; path: string; placed: boolean }[], errors: KernelError[]) {
  const platformTrees = input.platformTrees
  if (platformTrees === undefined && !executables.length) return
  if (platformTrees !== undefined && record(input.requires) && input.requires.platforms !== undefined)
    errors.push(error("schema", "/requires/platforms", "Platform packages take their platforms from platformTrees"))
  if (!record(input.requires) || !revision(input.requires.kernelRevision) || input.requires.kernelRevision < 5)
    errors.push(error("schema", "/requires/kernelRevision", "Native executables require kernel revision 5"))
  const firstParty = record(input.ownership) && input.ownership.distributed === "codepuppy" && input.ownership.supportTier === "first-party"
  if (!firstParty) for (const path of platformTrees !== undefined ? ["/platformTrees"] : executables.map(part => part.path))
    errors.push(error("schema", path, "Native executables require a first-party package"))
  const declared = (name: string) => record(platformTrees) && Object.entries(platformTrees).some(([platform, item]) =>
    (TARGET_PLATFORMS as readonly string[]).includes(platform) && record(item) && record(item.executables) && Object.hasOwn(item.executables, name))
  for (const part of executables) {
    if (!part.placed) errors.push(error("schema", part.path, "An executable is only a whole stdio MCP command item"))
    if (!declared(part.name)) errors.push(error("schema", part.path, "Executable is not declared in platformTrees"))
  }
}
function checkLocales(value: unknown, errors: KernelError[]) {
  const path = "/presentation/locales"
  if (!record(value)) { errors.push(error("schema", path, "Expected localized presentation metadata")); return }
  checkKeys(value, ["zh", "en"], path, errors)
  for (const [locale, copy] of Object.entries(value)) {
    if (locale !== "zh" && locale !== "en") continue
    const at = path + "/" + locale
    if (!record(copy)) { errors.push(error("schema", at, "Expected localized package copy")); continue }
    checkKeys(copy, ["displayName", "description", "toolDescriptions"], at, errors)
    for (const [field, max] of [["displayName", 80], ["description", 500]] as const)
      if (!localizedString(copy[field], max)) errors.push(error("schema", at + "/" + field, "Expected NFC text without control characters, length 1.." + max))
    if (copy.toolDescriptions === undefined) continue
    if (!record(copy.toolDescriptions)) { errors.push(error("schema", at + "/toolDescriptions", "Expected tool descriptions")); continue }
    for (const [key, description] of Object.entries(copy.toolDescriptions))
      if (!localizedString(description, 256)) errors.push(error("schema", at + "/toolDescriptions/" + pointer(key), "Expected NFC text without control characters, length 1..256"))
  }
}
function localizedString(value: unknown, max: number): boolean {
  return typeof value === "string" && value.length > 0 && [...value].length <= max && value === value.normalize("NFC") && !/\p{Cc}/u.test(value)
}
export function checkKeys(value: Record<string, unknown>, allowed: readonly string[], path: string, errors: KernelError[]) {
  Object.keys(value).filter(key => !allowed.includes(key)).forEach(key => errors.push(error("unknown-field", path + "/" + pointer(key), "Unknown field")))
}
export function record(value: unknown): value is Record<string, unknown> { return value !== null && typeof value === "object" && !Array.isArray(value) }
export function revision(value: unknown): value is number { return Number.isSafeInteger(value) && Number(value) >= 1 }
export function packageId(value: unknown): value is string { return typeof value === "string" && /^[a-z][a-z0-9-]{0,31}:[a-z0-9][a-z0-9._-]{0,127}$/.test(value) }
export function sha256(value: unknown): value is import("./plugin-package").Sha256 { return typeof value === "string" && /^sha256:[a-f0-9]{64}$/.test(value) }
function extensionName(value: unknown): boolean { return typeof value === "string" && /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}$/.test(value) }
function presentationString(value: unknown): boolean { return typeof value === "string" && value.length > 0 && value.length <= 256 }
function optionalString(value: unknown): boolean { return value === undefined || typeof value === "string" }
function pointer(key: string): string { return key.replaceAll("~", "~0").replaceAll("/", "~1") }
function error(code: KernelErrorCode, path: string, detail: string): KernelError { return { code, path, detail } }
function failure(code: KernelErrorCode, path: string, detail: string): PackageDecodeResult { return { ok: false, errors: [error(code, path, detail)] } }
function symlinkEscapes(path: string, target: string, symlinks: Map<string, string>): boolean {
  if (invalidSymlinkTarget(target)) return true
  const parent = resolvePackagePath(path.split("/").slice(0, -1), symlinks, [], new Set())
  return parent === undefined || resolvePackagePath(target.split("/"), symlinks, parent, new Set([path])) === undefined
}
function invalidSymlinkTarget(target: string): boolean {
  return !target || target.startsWith("/") || /^[A-Za-z]:/.test(target) || target.includes("\\") || target.includes("\0")
}
function resolvePackagePath(parts: string[], symlinks: Map<string, string>, resolved: string[], active: Set<string>): string[] | undefined {
  const pending: (string | { end: string })[] = parts.toReversed()
  while (pending.length) {
    const part = pending.pop()!
    if (typeof part !== "string") { active.delete(part.end); continue }
    if (!part || part === ".") continue
    if (part === "..") {
      if (!resolved.length) return
      resolved.pop()
      continue
    }
    const path = [...resolved, part].join("/")
    const target = symlinks.get(path)
    if (target === undefined) { resolved.push(part); continue }
    if (active.has(path) || invalidSymlinkTarget(target)) return
    active.add(path)
    // End markers keep cycle detection local to an expansion; finite reuse of a link is valid.
    pending.push({ end: path }, ...target.split("/").reverse())
  }
  return resolved
}
