import { runtimePluginHost, runtimePluginPolicyAllowed } from "@opencode/plugin/codepuppy-runtime-plugins"
import { lstatSync, realpathSync } from "node:fs"
import { dirname, relative, isAbsolute, sep } from "node:path"
// REQ-060 plugin host fan-out:项目级 plugin(`<dir>/.codepuppy/plugins/*.js`)由 ext 代为装载 —— 项目零 `.opencode`、
// 零引擎 `plugins` 配置项。
//
// `#1665`(OpenCode 2,清点表 P10):项目插件写成 2.x 的 promise 插件形状(`default` 导出 `{ id, setup }`),ext 在本 Location
// 的 `setup` 里用**同一个插件 Context** 调它们的 `setup` —— 它们注册的钩子与 transform 挂在 ext 的作用域上,排在 ext 自己的
// 钩子之后、L4 `seal()` 那一段之前(接口 I3:被策略拒掉的调用不会先流过项目插件;链尾的执行闸看得到它们的改写)。
// v1 的 `(input) => Promise<Hooks>` 形状在 2.x 里没有可派发的钩子表,一律不装并响亮记一行。
//
// ADR-041 名称冲突(编排器裁决 2026-11-09,#1666 c6737732975 第 3 条 (c);#1666 c6737930969):项目插件经扇出拿到的工具编辑器
// (`projectPluginContext` 包住它的 `tool.transform`)只许动**它自己经这个编辑器注册的**工具:有效名已存在的 add、以及对别人工具的
// update / remove,一律拒绝并记一行。不然一个项目插件就能顶掉、改写(比如包住 execute)或删掉 Code Puppy、上游或 MCP 的工具
// (2.x 的工具编辑器同名 add 即覆盖,update / remove 不问归属)。每个项目插件各拿一份 Context,「自己的工具」不跨插件。
// 新名也不许挂在别人的 namespace 下(I-05 slice E,design review):namespace 等于某个已配置 MCP 服务器的名字、或是 OpenCode
// (`opencode`)与 Code Puppy(`codepuppy`、`codepuppy-*`)保留的,一律拒绝并按同一格式记一行 —— 否则身份推导会把它当成那台
// 服务器的工具,带上那台服务器的 authority(ADR-041:身份由 Code Puppy 铸,不由工具自己说)。
//
// 待批请求的回复(编排器裁决,#1666 c6756103246 第 3 条):L4 实测,透传出去的 Context 能对 Code Puppy 待批的请求直接回 once,
// 调用随即执行。所以项目插件拿到的 `permission` 不给 `reply`,也不给 `saved.update` / `saved.remove`(改 / 删已存的批准):
// 调用一律拒绝并按上面同一格式记一行,返回 undefined、不抛(与工具的拒绝同口径,不让项目插件的钩子在宿主里变成缺陷)。
// 它自己的 `permission.assert` 与 `permission.hook` 原样;它的 evaluate 钩子由 L4 的 holdAsk 约束(policy/,不在本文件)。
//
// 抛错的变换(alpha-work#366):项目插件的登记与 ext 自己的同属一个登记组,它的 `transform` 回调一抛错,引擎就撤掉整组
// (`packages/core/src/state.ts` 的 disable),Code Puppy 的权限钩子也在内,之后内置助手的调用不问就运行。所以它在每个 domain 上的
// transform 都由 `projectPluginContext` 接住:记一行(插件名与 domain),这个回调不再调用,抛错前改了一半的也不留。它别的登记(钩子、
// 工具与命令的 execute、事件订阅、RPC)不在登记组里:抛错只让当次的调用、请求或它自己的循环失败,撤不掉任何登记。
//
// 信任门(安全红线):项目 plugin = 可执行 JS,只在项目已 consent 时加载(loadProjectPlugins 门控)。
// ADR-006:项目 plugins 必须是**自包含 ESM JS**(生 TS 桌面必崩)—— 只收 .js,加载失败 loud 不阻断。

import type { ToolEditor } from "@opencode/plugin/promise/tool"
import { mcpNamespace } from "./policy/identity"

export type ProjectPluginCleanup = () => Promise<void> | void

export type FanoutDeps = {
  /** 每次项目路径 I/O 紧前复验准入时 root;失败时整次 fan-out 拒绝。 */
  verifyIdentity: () => boolean
  existsSync: (p: string) => boolean
  readdirSync: (p: string) => string[]
  /** dynamic import of a self-contained ESM plugin file → module. */
  importModule: (fileUrl: string) => Promise<Record<string, unknown>>
  pathToFileURL: (p: string) => string
  join: (...parts: string[]) => string
  log?: (m: string) => void
  error?: (m: string) => void
}

type ProjectPlugin = { id: string; setup: (context: never) => unknown }

type ToolLike = { readonly name: string; readonly options?: { readonly namespace?: string } }
type ToolEditorLike = Pick<ToolEditor, "add" | "get" | "update" | "remove">
type ToolDomainLike = { transform(callback: (editor: ToolEditorLike) => void): Promise<unknown> }
type TransformDomainLike<Editor> = {
  transform(callback: (editor: Editor) => void): Promise<unknown>
  reload?(): Promise<unknown>
}

/**
 * 工具的有效名(工具表上的名字),与上游 `effectiveName`(`packages/core/src/tool/runtime.ts`)逐字同义:
 * `[^a-zA-Z0-9_-]` → `_`,有 namespace 时前缀 `<namespace 里 . 换 _>_`。插件拿不到上游的函数,拼法在这里写一份,
 * 漂移由 plugin-fanout.test.ts 拿**真的** `effectiveName` 钉住(与 policy/identity.ts 的 mcpEffectiveName 同一纪律)。
 */
export function effectiveToolName(tool: ToolLike): string {
  const name = tool.name.replace(/[^a-zA-Z0-9_-]/g, "_")
  return tool.options?.namespace === undefined ? name : `${tool.options.namespace.replaceAll(".", "_")}_${name}`
}

/** OpenCode 自己(`opencode`,内置工具)与 Code Puppy(`codepuppy` 云端、`codepuppy-<格式>` 随包 Office)用的工具 namespace。 */
export function reservedToolNamespace(namespace: string): boolean {
  const normalized = namespace.replaceAll(".", "_")
  return normalized === "opencode" || normalized === "codepuppy" || normalized.startsWith("codepuppy-") || normalized.startsWith("codepuppy_")
}

/**
 * 已配置 MCP 服务器的 namespace(随 MCP 配置每次重建刷新)。只读的 `mcp.transform`:项目插件的工具 transform 每次重建都会再跑,
 * 拿到的总是当时的服务器名单。
 */
export async function trackMcpNamespaces(mcp: {
  transform(callback: (editor: { list(): readonly (readonly [string, unknown])[] }) => void): Promise<unknown>
}): Promise<(namespace: string) => boolean> {
  const namespaces = new Set<string>()
  await mcp.transform((editor) => {
    namespaces.clear()
    for (const [name] of editor.list()) namespaces.add(mcpNamespace(name))
  })
  return (namespace) => namespaces.has(namespace.replaceAll(".", "_"))
}

/** What a plugin threw, in words. It may be anything, also something that throws again when it is read. */
const thrown = (cause: unknown): string => {
  try {
    return cause instanceof Error ? cause.message : String(cause)
  } catch {
    return "unknown"
  }
}

/**
 * 给一个项目插件的插件 Context:`tool.transform` 拿到的编辑器只许动它自己注册的工具(ADR-041);`permission` 不给回复待批请求、
 * 不给改 / 删已存的批准(#1666 第 3 条);每个 domain 的 `transform` 接住回调的抛错(alpha-work#366);其余原样。
 */
export function projectPluginContext<C extends { readonly tool: ToolDomainLike }>(
  context: C,
  error: (m: string) => void,
  /** True for a configured MCP server's namespace (`trackMcpNamespaces`). */
  mcpNamespaceTaken: (namespace: string) => boolean,
  /** The project plugin's id, for what is reported of it. */
  plugin: string,
): C {
  /** Registers `callback` so that what it throws stays with it: reported once, and the callback is not called again. */
  const contained = <Editor>(
    domain: string,
    target: TransformDomainLike<Editor>,
    callback: (editor: Editor) => unknown,
  ) => {
    let failed = false
    const fail = (cause: unknown) => {
      if (failed) return
      failed = true
      error(
        `[@codepuppy/ext] project plugin ${plugin}: its ${domain}.transform failed and is not called again: ${thrown(cause)}`,
      )
      // The rebuild it failed in starts again without it, so that nothing half done stays.
      void target.reload?.().catch(() => undefined)
    }
    return target.transform((editor) => {
      if (failed) return
      try {
        // An async callback throws into its promise.
        void Promise.resolve(callback(editor)).catch(fail)
      } catch (cause) {
        fail(cause)
      }
    })
  }
  /** 这个项目插件经本 Context 的编辑器注册成功的有效名(跨它的各次 transform 与重建)。 */
  const own = new Set<string>()
  const report = (domain: string, what: string, id: string, why: string) =>
    error(`[@codepuppy/ext] project plugin ${domain} ${what} "${id}" refused: ${why} (ADR-041)`)
  const refuse = (what: string, id: string, why: string) => report("tool", what, id, why)
  const guard = (editor: ToolEditorLike): ToolEditorLike =>
    new Proxy(editor, {
      get: (target, key, receiver) => {
        if (key === "add")
          return (tool: Parameters<ToolEditorLike["add"]>[0]) => {
            const id = effectiveToolName(tool)
            const namespace = tool.options?.namespace
            if (namespace !== undefined && (reservedToolNamespace(namespace) || mcpNamespaceTaken(namespace)))
              return refuse("add", id, `namespace "${namespace}" belongs to an MCP server, OpenCode or Code Puppy`)
            if (target.get(id) !== undefined && !own.has(id)) return refuse("add", id, "a tool with that name already exists")
            target.add(tool)
            own.add(id)
          }
        if (key === "update")
          return (id: string, update: Parameters<ToolEditorLike["update"]>[1]) => {
            if (!own.has(id)) return refuse("update", id, "the project plugin did not register it")
            target.update(id, update)
          }
        if (key === "remove")
          return (id: string) => {
            if (!own.has(id)) return refuse("remove", id, "the project plugin did not register it")
            target.remove(id)
          }
        return Reflect.get(target, key, receiver)
      },
    })
  const tool = new Proxy(context.tool, {
    get: (target, key, receiver) =>
      key === "transform"
        ? (callback: (editor: ToolEditorLike) => void) => contained("tool", target, (editor) => callback(guard(editor)))
        : Reflect.get(target, key, receiver),
  })
  const approvals = "approvals belong to the user, not to a project plugin"
  const idOf = (input: unknown, key: string) => String((input as Record<string, unknown> | undefined)?.[key] ?? "")
  const refusing = (what: string, key: string) => async (input: unknown) => void report("permission", what, idOf(input, key), approvals)
  const inner = (context as { readonly permission?: object }).permission
  // `saved` 今天不在 2.x promise 插件 Context 上(adapter.ts 的 permission 只有 hook / list / get / reply / assert);
  // 这里照样拦住它的 update / remove,上游哪天加上也不会漏过去,list / get 之类原样透传。
  const saved = (target: object | undefined) =>
    new Proxy(target ?? {}, {
      get: (savedTarget, key, receiver) =>
        key === "update" ? refusing("saved.update", "id") : key === "remove" ? refusing("saved.remove", "id") : Reflect.get(savedTarget, key, receiver),
    })
  const permission =
    inner &&
    new Proxy(inner, {
      get: (target, key, receiver) =>
        key === "reply"
          ? refusing("reply", "requestID")
          : key === "saved"
            ? saved(Reflect.get(target, key, receiver) as object | undefined)
            : Reflect.get(target, key, receiver),
    })
  const domains = new WeakMap<object, object>()
  /** Every domain that has a `transform`, by that and not by its name; those of `experimental` are one level down. */
  const domain = (name: string, value: unknown): unknown => {
    if (typeof value !== "object" || value === null) return value
    const nests = name === "experimental"
    if (!nests && typeof (value as { transform?: unknown }).transform !== "function") return value
    const known = domains.get(value)
    if (known) return known
    const guarded = new Proxy(value, {
      get: (target, key, receiver) =>
        nests
          ? domain(`${name}.${String(key)}`, Reflect.get(target, key, receiver))
          : key === "transform"
            ? (callback: (editor: unknown) => unknown) =>
                contained(name, target as TransformDomainLike<unknown>, callback)
            : Reflect.get(target, key, receiver),
    })
    domains.set(value, guarded)
    return guarded
  }
  return new Proxy(context, {
    get: (target, key, receiver) =>
      key === "tool"
        ? tool
        : key === "permission" && permission
          ? permission
          : domain(String(key), Reflect.get(target, key, receiver)),
  })
}

const isProjectPlugin = (value: unknown): value is ProjectPlugin => {
  const plugin = value as { id?: unknown; setup?: unknown } | null
  return !!plugin && typeof plugin === "object" && typeof plugin.id === "string" && typeof plugin.setup === "function"
}

/**
 * 加载项目 `.codepuppy/plugins/*.js`,以本 Location 的插件 Context 逐个调 `setup`,返回它们的 Cleanup(由 ext 的 Cleanup 一并调)。
 * 信任门:trusted=false → 直接返回 [](可执行物未 consent 不加载)。失败 loud 跳过(不阻断整体,也不让 ext 的 setup 失败)。
 */
export async function loadProjectPlugins(
  codepuppyRoot: string,
  /** 每个项目插件(按 id)各取一份插件 Context(ADR-041 的「自己的工具」按插件分)。 */
  contextFor: (plugin: string) => unknown,
  trusted: boolean,
  deps: FanoutDeps,
): Promise<ProjectPluginCleanup[]> {
  const host = runtimePluginHost()
  if (!trusted || !host || host.purpose === "automation") return []
  const dir = deps.join(codepuppyRoot, "plugins")
  if (!deps.verifyIdentity()) return []
  if (!deps.existsSync(dir)) return []
  let files: string[]
  try {
    if (!deps.verifyIdentity()) return []
    const all = deps.readdirSync(dir)
    // ADR-006 生 TS 雷拒收 loud:桌面运行时(Electron-Node)加载生 TS 必崩,只认自包含 ESM .js。
    for (const f of all)
      if (f.endsWith(".ts"))
        deps.error?.(
          `[@codepuppy/ext] project plugin ${f} is raw TypeScript — NOT loaded (desktop runtime can't run raw TS, ADR-006). Bundle it to a self-contained ESM .js first.`,
        )
    files = all.filter((f) => f.endsWith(".js"))
  } catch {
    return []
  }
  const cleanups: ProjectPluginCleanup[] = []
  for (const f of files) {
    const abs = deps.join(dir, f)
    let attempt: string | undefined
    try {
      if (!deps.verifyIdentity() || lstatSync(abs).isSymbolicLink()) continue
      const target = realpathSync(abs)
      const rel = relative(realpathSync(dir), target)
      if (isAbsolute(rel) || rel === ".." || rel.startsWith(".." + sep)) continue
      const admission = await host.admit({ target, directory: realpathSync(dirname(codepuppyRoot)) })
      if (admission.kind !== "admitted" || !await runtimePluginPolicyAllowed({ target, directory: realpathSync(dirname(codepuppyRoot)) }, admission)) continue
      const begun = await host.begin(admission, realpathSync(dirname(codepuppyRoot)))
      if (!begun.ok) continue
      attempt = begun.attemptId
      const mod = await deps.importModule(deps.pathToFileURL(target))
      const plugin = mod.default
      if (!isProjectPlugin(plugin)) {
        deps.error?.(
          `[@codepuppy/ext] project plugin ${f} skipped: its default export must be an OpenCode 2 plugin { id, setup } (a v1 function plugin has no hooks to run here)`,
        )
        await host.settle(attempt, { phase: "load-failed", reason: "load-failed" })
        continue
      }
      if (/^(opencode|codepuppy)(\.|$)/.test(plugin.id)) { await host.settle(attempt, { phase: "load-failed", reason: "reserved-id" }); continue }
      const cleanup = await plugin.setup(contextFor(plugin.id) as never)
      await host.settle(attempt, { phase: "setup-complete" })
      if (typeof cleanup === "function") cleanups.push(cleanup as ProjectPluginCleanup)
      deps.log?.(`[@codepuppy/ext] project plugin loaded (fan-out): ${plugin.id} ← ${abs}`)
    } catch (error) {
      if (attempt) await host.settle(attempt, { phase: "load-failed", reason: "load-failed" }).catch(() => undefined)
      deps.error?.(`[@codepuppy/ext] project plugin ${f} failed to load: ${error instanceof Error ? error.message : String(error)}`)
    }
  }
  return cleanups
}
