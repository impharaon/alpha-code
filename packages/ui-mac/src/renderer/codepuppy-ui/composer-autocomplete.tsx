// composer-autocomplete — slash-command (/) and @-mention menus for the ALPHA home composer
// (REQ-038 目标①②). The home composer is a plain alpha <textarea>: the upstream in-session
// prompt-input is provider-bound and cannot mount on the home route (memory
// [[codepuppy-composer-provider-topology]]), so these menus are reimplemented against the SAME data
// sources the session page uses — behaviour parity, not a second behaviour:
//
//   slash items = useCommand().options (builtin; filter parity with upstream prompt-input.tsx
//                 slashCommands(): !disabled && !id.startsWith("suggested.") && slash)
//               + SDK v2 command.list({directory}) (custom: config commands + skill/MCP generated —
//                 the SAME source upstream reads as sync().data.command)
//   @ items     = SDK v2 agent.list (!hidden && mode !== "primary", parity with upstream agentList())
//               + SDK v2 find.files({directory, query}) (file tier — the workspace chip supplies the
//                 directory, so file references are in scope on home too)
//
// Selection semantics mirror upstream handleSlashSelect/handleAtSelect exactly:
//   custom command → refill the input with "/name " · builtin → clear + command.trigger(id, "slash")
//   agent/file     → insert "@…" text AND record a real prompt part (type agent/file) so the home
//                    submit sends the same parts the session composer would (text-only @ would be
//                    decoration — the engine only honours explicit parts).
//
// Rendered inside .a-comp (position:relative) reusing the existing .a-pop* styles, so the menu is
// visually the alpha popover family. Zero upstream edits (ADR-005/016).

import { createEffect, createMemo, createResource, createSignal, For, on, onCleanup, Show, type Accessor, type JSX } from "solid-js"
import type { EngineClient } from "../services/engine-client"
import { pluginsLoaded } from "../../shared/engine-plugins-loaded"
import { useCommand } from "./providers"
import { claimOverlay, releaseOverlay } from "./overlay-stack"
import { Tooltip } from "./Tooltip"
import { setExtHubOpen, setHubSection } from "../extensions/ext-hub-state"
import { composerAgent, composerPerm, INTERNAL_AGENTS, permLocksAgent, setComposerAgent, type PermMode } from "./composer-state"

/** 装配弹窗里「计划行被哪一档压住」的点名用标签(与 codepuppy-composer.tsx 的 PERM_TEXT 同一组键;穷举,少一档 typecheck 红)。 */
const PERM_LABEL_KEY: Record<PermMode, "codepuppy.composer.permAllow" | "codepuppy.composer.permAsk" | "codepuppy.composer.permReadonly" | "codepuppy.composer.permUnsandboxed"> = {
  allow: "codepuppy.composer.permAllow",
  ask: "codepuppy.composer.permAsk",
  readonly: "codepuppy.composer.permReadonly",
  unsandboxed: "codepuppy.composer.permUnsandboxed",
}
import {
  applyMention,
  buildAssembleRows,
  mcpResourceMention,
  buildSlashList,
  commandOrigin,
  detectTrigger,
  displayDescription,
  filterBuiltinDenied,
  slashSection,
  sourceTag,
  triggerSignature,
  type AssembleRow,
  type CommandOrigin,
  type MentionPart,
  type SlashSection,
  type SourceTag,
  type TriggerView,
} from "./composer-autocomplete-core"
import { t } from "../i18n"

type Client = EngineClient
type CommandApi = ReturnType<typeof useCommand>
type CommandOption = ReturnType<CommandApi["options"]>[number]

export type { MentionPart } from "./composer-autocomplete-core"

type SlashItem = {
  kind: "slash"
  id: string
  trigger: string
  title: string
  description?: string
  custom: boolean
  origin: CommandOrigin // REQ-066 T2 数据源(内置/技能/项目/MCP/导入)
  section: SlashSection // REQ-072:分节 = 类型维度
  tag: SourceTag // REQ-072:行尾来源 = 归属四档(内置/个人/项目/MCP)
}
/** REQ-073:@/+ 统一装配弹窗 —— at 模式的条目即 core 的 AssembleRow(动作/模式/agent/文件)。 */
type Item = SlashItem | AssembleRow

/** REQ-072 B 案:`/agents` 单条管理入口(agent 不平铺进 `/`,指派走 `@`,GLOSSARY「输入语法分工」)。 */
const AGENTS_ENTRY_ID = "codepuppy.slash.agents"
let autocompleteSeq = 0

export function createComposerAutocomplete(opts: {
  text: Accessor<string>
  setText: (v: string) => void
  textarea: () => HTMLTextAreaElement | undefined
  directory: Accessor<string | undefined>
  command: CommandApi
  sdk: () => Client | undefined
  onMention: (m: MentionPart) => void
  /** Full IME guard from the host (event flags + its composition signal). The menu's Enter/Tab must
   *  not consume a composition-committing Enter (codex audit: event flags alone miss the case where
   *  only the host's compositionstart signal knows we're composing). */
  isComposing?: (e: KeyboardEvent) => boolean
  /** Which trigger modes to serve (default both). */
  modes?: Array<"slash" | "at">
  /** 宿主表面:终端行只在 session 出现(home 无 terminal.new 注册,REQ-078 T1 不摆死行)。 */
  surface?: "home" | "session"
  /** 「添加附件」行的真通道(宿主打开自己的文件选择器,REQ-078 T2);缺省时该行仍显示但为
   *  no-op —— 唯一消费方 CodePuppyComposer 恒传。 */
  onAttach?: () => void
}) {
  const listboxId = `a-composer-autocomplete-${++autocompleteSeq}`
  const [active, setActive] = createSignal(0)
  // Esc dismisses the menu for the CURRENT token only; typing anything re-opens (upstream parity).
  const [dismissed, setDismissed] = createSignal<string | null>(null)
  const [fileResults, setFileResults] = createSignal<string[]>([])
  // REQ-073:+ 按钮打开同一装配弹窗(button 模式,无 token;有 @token 时 token 视图优先)。
  const [buttonOpen, setButtonOpen] = createSignal(false)
  // 界面优化 BR-04:同一个弹窗两个入口 —— 「+」按钮(添加附件 / 计划模式 / 助手)与托盘「文件」(只有文件一节)。
  const [buttonScope, setButtonScope] = createSignal<"plus" | "files">("plus")

  // ── trigger detection (derived from text + caret; caret read lazily is fine because every
  //    caret-moving interaction also fires onInput/onKeyDown which re-runs the memo via text/version)
  const [version, setVersion] = createSignal(0)
  const bump = () => setVersion((v) => v + 1)

  const view = createMemo<TriggerView | null>(() => {
    version()
    const t = opts.text()
    const ta = opts.textarea()
    const caret = ta ? ta.selectionStart ?? t.length : t.length
    const v = detectTrigger(t, caret)
    if (v) {
      if (opts.modes && !opts.modes.includes(v.mode)) return null
      if (dismissed() === triggerSignature(v, t)) return null
      return v
    }
    // button 模式:合成零宽 at 视图(tokenStart = caret → 引用类选中即在光标处插入,拍板②)
    if (buttonOpen() && (!opts.modes || opts.modes.includes("at"))) return { mode: "at", query: "", tokenStart: caret, caret }
    return null
  })
  // 弹窗由按钮打开(「+」/ 托盘「文件」)而不是键入 `@`:列表按入口收窄、版式按「+」菜单(窄、说明列左对齐、无键位页脚)。
  const viaButton = createMemo(() => {
    const v = view()
    return !!v && v.mode === "at" && buttonOpen() && v.query === "" && v.tokenStart === v.caret
  })

  // ── data sources ────────────────────────────────────────────────────────────
  // custom commands per directory (config + skill/MCP generated). 读不到 = 空(菜单不崩)。
  // #2000 item 21:目录还没定(首页默认目录在解析)就不问 —— 不带目录的请求没有 Location,引擎会为它的临时目录起整套实例
  // 与远端连接器;与下面 MCP 资源读取同一条规则:没有目录 / 客户端 ⇒ 空,不留别的工作区的结果。
  const [customCmds, { refetch: refetchCmds }] = createResource(
    () => (opts.sdk() ? (opts.directory() ?? "") : undefined),
    async (dir) => {
      const c = opts.sdk()
      if (!c || !dir) return []
      return c.catalog.commands(dir).catch(() => [])
    },
  )
  // REQ-066:治理禁用集(T1)+ 导入技能集(T2 来源标注)。每次斜杠菜单打开时刷新(AgentChip
  // 同款节奏)—— 治理面板解禁 / 新装技能后免重启恢复(dispose 使引擎侧已重扫,这里拉新即可)。
  // 读取失败 → 保留上次集合(初始为空 = 不过滤):诚实退化回 REQ-037 占位缓解态,菜单不崩。
  const [deniedSkills, setDeniedSkills] = createSignal<ReadonlySet<string>>(new Set())
  const [importedSkills, setImportedSkills] = createSignal<ReadonlySet<string>>(new Set())
  // REQ-072:出厂技能名单 —— 「技能」节里区分 内置(出厂)vs 个人(自装/导入)的归属真源。
  const [factorySkills, setFactorySkills] = createSignal<ReadonlySet<string>>(new Set())
  const refreshBuiltinDenied = async () => {
    const ext = window.api?.ext
    if (!ext) return
    const [gov, installs, factory] = await Promise.all([
      ext.builtinRead().catch(() => null),
      ext.listInstalls(opts.directory()).catch(() => null),
      ext.factorySkillIds().catch(() => null),
    ])
    if (factory) setFactorySkills(new Set(factory))
    // REQ-067:有效禁用集 = 用户自禁(deny)∪ 出厂默认禁(factoryDenied,main 已减去用户解禁)
    if (gov?.gov?.skills?.deny) setDeniedSkills(new Set([...gov.gov.skills.deny, ...(gov.factoryDenied ?? [])]))
    if (installs)
      setImportedSkills(
        new Set(
          [...(installs.global ?? []), ...(installs.project ?? [])]
            .filter((r) => r.type === "skill" && r.origin.startsWith("imported")) // imported / imported-claude / imported-agents(REQ-063)
            .map((r) => r.name),
        ),
      )
  }
  let wasSlash = false
  createEffect(() => {
    const isSlash = view()?.mode === "slash"
    if (isSlash && !wasSlash) {
      void refreshBuiltinDenied()
      void refetchCmds() // 解禁后的占位残描述 / 新装技能 → 打开菜单即拉新(resource 刷新期间保留旧值,无闪烁)
    }
    wasSlash = isSlash
  })
  const [agents] = createResource(
    () => (opts.sdk() ? (opts.directory() ?? "") : undefined),
    async (dir) => {
      const c = opts.sdk()
      if (!c || !dir) return [] // 同上:目录未定不问
      // 2.x agent list ("/api/agent"); agents are keyed by `id`
      const location = { directory: dir }
      await pluginsLoaded(() => c.api.plugin.list({ location })) // read once per folder, so an early empty answer would stay
      return c.api.agent.list({ location }).then((listed) => listed.data, () => [])
    },
  )
  // file search — debounced on the @ query (parity: upstream searches on every keystroke via its
  // filtered-list plumbing; 120ms keeps the engine happy from a plain textarea)
  let fileTimer: ReturnType<typeof setTimeout> | undefined
  createEffect(() => {
    const v = view()
    if (!v || v.mode !== "at" || !v.query) {
      setFileResults([])
      return
    }
    const dir = opts.directory()
    const c = opts.sdk()
    if (!dir || !c) {
      setFileResults([]) // no directory/client → never show stale paths from a previous workspace
      return
    }
    const q = v.query
    if (fileTimer) clearTimeout(fileTimer)
    fileTimer = setTimeout(async () => {
      // error → clear rather than leaving a previous query's results selectable (codex audit)
      setFileResults(await c.file.find(dir, q, { limit: 20 }).catch(() => []))
    }, 120)
  })
  onCleanup(() => fileTimer && clearTimeout(fileTimer))
  // REQ-078 T3:零查询钉「git 变更文件」—— @/+ 弹窗打开瞬间拉一次 vcs.status(refreshBuiltinDenied
  // 同节奏);失败/无目录/非 git → 空(退回纯提示行,不崩不留陈旧路径)。
  // 注意端点选型:`/file/status` 在上游引擎是恒返 [] 的存根(handlers/file.ts:127-129,SDK 有形
  // 引擎无实,dev 实测),真实现是 `/vcs/status`(handlers/instance.ts:47-49 → Vcs.Service)。
  const [changedFiles, setChangedFiles] = createSignal<string[]>([])
  const refreshChanged = async () => {
    const dir = opts.directory()
    const c = opts.sdk()
    if (!dir || !c) {
      setChangedFiles([])
      return
    }
    const data = await c.file.status(dir).catch(() => undefined)
    const base = dir.replace(/\/$/, "")
    const rel = (p: string) => (p.startsWith(base + "/") ? p.slice(base.length + 1) : p)
    setChangedFiles(data ? data.map((f) => rel(f.file)).slice(0, 10) : [])
  }
  // I-02:已连接 MCP 服务的资源与资源模板 —— 与 git 变更文件同节奏,@ 弹窗打开时拉一次;失败 / 无目录 → 空(不留上个工作区的)。
  const [mcpResources, setMcpResources] = createSignal<Array<{ server: string; name: string; uri: string }>>([])
  let resourceRequest = 0
  const refreshResources = async () => {
    const request = ++resourceRequest
    const dir = opts.directory()
    const c = opts.sdk()
    if (!dir || !c) {
      setMcpResources([])
      return
    }
    const data = await c.api.mcp.resource.catalog({ location: { directory: dir } }).then((listed) => listed.data, () => undefined)
    if (request !== resourceRequest || dir !== opts.directory()) return
    setMcpResources(
      data
        ? [
            ...data.resources.map((r) => ({ server: r.server, name: r.name, uri: r.uri })),
            ...data.templates.map((r) => ({ server: r.server, name: r.name, uri: r.uriTemplate })),
          ]
        : [],
    )
  }
  let wasAt = false
  createEffect(() => {
    const isAt = view()?.mode === "at"
    if (isAt && !wasAt) {
      void refreshChanged()
    }
    wasAt = isAt
  })

  const resourceMenuOpen = createMemo(() => view()?.mode === "at" && !viaButton())
  createEffect(() => {
    opts.directory()
    resourceRequest++
    onCleanup(() => { resourceRequest++ })
    setMcpResources([])
    if (resourceMenuOpen()) void refreshResources()
  })

  // ── item lists ──────────────────────────────────────────────────────────
  // REQ-072 根因②③修复:全量不截断(原 slice(0,12) 使排后技能永不可见);过滤/排序/分组走
  // core 的 buildSlashList(名称+简介都搜、前缀优先、无查询分节字母序)。
  const toSlashItem = (base: Omit<SlashItem, "kind" | "section" | "tag">): SlashItem => ({
    kind: "slash",
    ...base,
    section: slashSection(base.origin),
    tag: sourceTag(base.origin, base.trigger, factorySkills()),
  })
  const slashData = createMemo(() => {
    const v = view()
    if (!v || v.mode !== "slash") return null
    const entries: SlashItem[] = [
      ...filterBuiltinDenied(customCmds() ?? [], deniedSkills()).map((c) =>
        toSlashItem({
          id: `custom.${c.name}`,
          trigger: c.name,
          title: c.name,
          description: c.description,
          custom: true,
          origin: commandOrigin(c, importedSkills()),
        }),
      ),
      ...opts.command.options()
        .filter((o: CommandOption) => !o.disabled && !o.id.startsWith("suggested.") && o.slash)
        .map((o: CommandOption) =>
          toSlashItem({
            id: o.id,
            trigger: o.slash!,
            title: o.title,
            description: o.description,
            custom: false,
            origin: "builtin", // alpha 应用命令面板项 = 内置(与引擎内置同标)
          }),
        ),
    ]
    // REQ-072 B 案:单条 /agents 管理入口(引擎同名命令存在时让位,不造重名)
    if (!entries.some((e) => e.trigger === "agents"))
      entries.push(toSlashItem({ id: AGENTS_ENTRY_ID, trigger: "agents", title: t("codepuppy.autocomplete.agentManagement"), custom: false, origin: "builtin" }))
    return buildSlashList(entries, v.query)
  })
  // REQ-073:装配弹窗数据(添加/AGENT/文件/扩展 四节)。agent 列表不再预滤 primary ——
  // 子 agent 进 AGENT 节,第三方主档(非 build/plan)进「添加」节动态模式项(拍板⑤)。
  const assembleData = createMemo(() => {
    const v = view()
    if (!v || v.mode !== "at") return null
    const list = (agents() ?? []).filter((a) => !a.hidden && !INTERNAL_AGENTS.has(a.id))
    return buildAssembleRows({
      query: v.query,
      planOn: composerAgent() === "plan",
      agentLocked: permLocksAgent(composerPerm()),
      activeMode: composerAgent(),
      subAgents: list.filter((a) => a.mode !== "primary").map((a) => ({ name: a.id, description: a.description })),
      primaries: list.filter((a) => a.mode === "primary" && a.id !== "build" && a.id !== "plan").map((a) => a.id),
      files: fileResults(),
      changedFiles: changedFiles(),
      resources: mcpResources(),
      terminal: opts.surface === "session",
      scope: viaButton() ? buttonScope() : "at",
    })
  })
  const items = createMemo<Item[]>(() => {
    const v = view()
    if (!v) return []
    if (v.mode === "slash") return slashData()?.flat ?? []
    return assembleData()?.flat ?? []
  })
  // REQ-072 根因①修复:active 只在列表**内容**变化时归零。原实现对 items() 引用变化归零,而
  // onKeyDown 每键 bump → memo 重算出新引用 → ↑↓ 刚设的选中被微任务重置回 0(键盘导航貌似失效)。
  const itemIdentity = (it: Item) =>
    it.kind === "slash"
      ? `s:${it.id}`
      : it.kind === "action"
        ? `x:${it.id}`
        : it.kind === "mode"
          ? `m:${it.id}`
          : it.kind === "agent"
            ? `a:${it.name}`
            : it.kind === "resource"
              ? `r:${mcpResourceMention(it)}`
              : `f:${it.path}`
  const itemKey = (it: Item) =>
    it.kind === "action"
      ? `${itemIdentity(it)}:${it.label}`
      : it.kind === "mode"
        ? `${itemIdentity(it)}:${it.on}`
        : itemIdentity(it)
  const optionId = (item: Item) => `${listboxId}-option-${encodeURIComponent(itemIdentity(item))}`
  const itemsSig = createMemo(() => items().map(itemKey).join("\u0000"))
  createEffect(on(itemsSig, () => setActive(0)))

  // 空态可见(根因③,两菜单同语义):有查询 + 零命中 → 菜单保留显示「无匹配」,不再闪没。
  const open = createMemo(() => {
    const v = view()
    if (!v) return false
    if (items().length > 0) return true
    // 托盘「文件」在没有变更文件时仍要打开,把「输入 @关键词 搜索」的提示摆出来 —— 不留一个点了没反应的按钮。
    if (viaButton()) return true
    return v.query.length > 0
  })
  // #1476:与芯片菜单共用「同时只开一个」—— 本列表打开时关掉开着的芯片菜单;反之芯片打开时关掉本列表。
  const overlayOwner = {}
  const closeFromOverlay = () => {
    if (!open()) return
    if (buttonOpen()) {
      setButtonOpen(false)
      return
    }
    const v = view()
    if (v) setDismissed(triggerSignature(v, opts.text()))
  }
  createEffect(on(open, (isOpen) => (isOpen ? claimOverlay(overlayOwner, closeFromOverlay) : releaseOverlay(overlayOwner))))
  onCleanup(() => releaseOverlay(overlayOwner))

  const activeDescendant = createMemo(() => {
    const item = items()[active()]
    return open() && item ? optionId(item) : undefined
  })

  // ── selection ───────────────────────────────────────────────────────────────
  const focusEnd = (pos?: number) => {
    queueMicrotask(() => {
      const ta = opts.textarea()
      if (!ta) return
      ta.focus()
      const p = pos ?? ta.value.length
      ta.setSelectionRange(p, p)
      bump()
    })
  }

  // 动作类选中后:token 模式清掉 @token 文本;button 模式关弹窗(拍板②)。
  const finishAction = (v: TriggerView) => {
    setButtonOpen(false)
    if (v.caret > v.tokenStart) {
      const t = opts.text()
      opts.setText(t.slice(0, v.tokenStart) + t.slice(v.caret))
      focusEnd(v.tokenStart)
    }
  }
  const runCommand = (id: string) => {
    try {
      opts.command.trigger(id)
    } catch {
      /* command may be unregistered in some states */
    }
  }

  const select = (it: Item) => {
    const v = view()
    if (!v) return
    // ── REQ-073 装配弹窗:动作 / 模式 ────────────────────────────────────────
    if (it.kind === "action") {
      if (it.disabled) return
      // REQ-078 T1/T2:附件走宿主真通道(此前 runCommand("file.attach") 在 home 静默 no-op、在
      // session 落进被隐藏的上游 prompt store —— 两处 placebo,已根除)。
      if (it.id === "plan") setComposerAgent(composerAgent() === "plan" ? null : "plan")
      else if (it.id === "attach") opts.onAttach?.()
      else if (it.id === "terminal") runCommand("terminal.new")
      else if (it.id === "ext-market") setExtHubOpen(true)
      finishAction(v)
      return
    }
    if (it.kind === "mode") {
      setComposerAgent(it.on ? null : it.id)
      finishAction(v)
      return
    }
    if (it.kind === "slash") {
      // REQ-072 B 案:/agents = 管理入口,打开定制中心 Agent 页(不发消息、不展开模板)
      if (it.id === AGENTS_ENTRY_ID) {
        opts.setText("")
        focusEnd(0)
        setHubSection("agents")
        setExtHubOpen(true)
        return
      }
      if (it.custom) {
        // upstream handleSlashSelect: custom command refills the editor with "/name "
        const next = `/${it.trigger} `
        opts.setText(next)
        focusEnd(next.length)
      } else {
        // builtin: clear + trigger with slash provenance (upstream parity)
        opts.setText("")
        focusEnd(0)
        try {
          opts.command.trigger(it.id, "slash")
        } catch {
          /* command may be unregistered in some states */
        }
      }
      return
    }
    // I-02:MCP 资源只插引用文本(2.x 的附件只收本地文件);模型按服务与 URI 去读它,不记 mention part。
    if (it.kind === "resource") {
      const applied = applyMention(opts.text(), v, mcpResourceMention(it))
      opts.setText(applied.text)
      focusEnd(applied.caret)
      return
    }
    // @ mention: replace the @token [tokenStart, caret) with "@name " and record the real part
    const t = opts.text()
    const content = it.kind === "agent" ? `@${it.name}` : `@${it.path}`
    const applied = applyMention(t, v, content)
    opts.setText(applied.text)
    opts.onMention(
      it.kind === "agent"
        ? { type: "agent", name: it.name, content }
        : { type: "file", path: it.path, content },
    )
    focusEnd(applied.caret)
  }

  // Returns true when the key was consumed by the menu (caller must NOT also submit on Enter).
  const onKeyDown = (e: KeyboardEvent): boolean => {
    // caret may move via arrows/home/end even without input — re-derive on the next microtask
    queueMicrotask(bump)
    if (!open()) return false
    // 按钮入口、没有可选行(只有提示):回车 / 方向键属于输入框,不被菜单吞掉;Esc 仍然关菜单。
    if (items().length === 0 && viaButton() && e.key !== "Escape") return false
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault()
      const n = items().length
      setActive((a) => (a + (e.key === "ArrowDown" ? 1 : n - 1)) % n)
      return true
    }
    if (e.key === "Enter" || (e.key === "Tab" && !e.shiftKey)) {
      // Shift+Tab 让位给计划模式切换(REQ-073,composer 层处理)
      if (opts.isComposing ? opts.isComposing(e) : e.isComposing || e.keyCode === 229) return false
      e.preventDefault()
      const it = items()[active()]
      if (it) select(it)
      return true
    }
    if (e.key === "Escape") {
      e.preventDefault()
      if (buttonOpen()) {
        setButtonOpen(false)
        return true
      }
      const v = view()
      if (v) setDismissed(triggerSignature(v, opts.text()))
      return true
    }
    return false
  }

  const onInput = () => {
    setDismissed(null)
    setButtonOpen(false) // button 模式下开始打字 = 回到正常输入(要过滤请用 @token)
    bump()
  }

  // 点弹窗外关闭(popover-hit 同精神:composer 树内的点击不算外部)。#1476:与芯片菜单同一条规则 ——
  // 「+」打开的装配列表与打字触发的「/ @」列表都适用(此前只有前者会关)。
  const onDocDown = (e: MouseEvent) => {
    if (!open()) return
    const t = e.target as Element | null
    if (t && t.closest(".a-comp-wrap")) return
    closeFromOverlay()
  }
  document.addEventListener("mousedown", onDocDown)
  onCleanup(() => document.removeEventListener("mousedown", onDocDown))

  /** REQ-073:+ 按钮打开/收起统一装配弹窗(与 @ 同一组件;焦点回输入框保键盘导航)。 */
  const toggleAssemble = (scope: "plus" | "files" = "plus") => {
    setDismissed(null)
    // 已开着同一入口的弹窗 = 收起;开着另一个入口的 = 就地换成这个入口的列表。
    const next = !(buttonOpen() && buttonScope() === scope)
    setButtonScope(scope)
    setButtonOpen(next)
    if (next) opts.textarea()?.focus()
  }

  // ── menu rendering ──────────────────────────────────────────────────────
  // 类型 icon(16px 线性,定稿 v1):❯ 命令 · ✦ 技能 · ▤ 项目 · ⌁ MCP · agent · 文件
  const SECTION_ICON: Record<SlashSection, string> = {
    builtin: "M3 4.5 6.5 8 3 11.5 M8.5 12H13",
    skill: "M8 1.8l1.6 4.1 4.1 1.6-4.1 1.6L8 13.2 6.4 9.1 2.3 7.5l4.1-1.6z",
    project: "M1.8 4.2c0-.6.4-1 1-1h3.4l1.4 1.6h5.6c.6 0 1 .4 1 1v6c0 .6-.4 1-1 1H2.8c-.6 0-1-.4-1-1z",
    mcp: "M6 2v3.2 M10 2v3.2 M4.5 5.2h7v2.6a3.5 3.5 0 0 1-7 0z M8 11.3V14",
  }
  // 装配弹窗里的图标(界面优化稿 #plus-menu 的线性图标,24 栅格;斜杠命令的节图标仍是上面 16 栅格那一套)。
  const AT_ICON: Record<"agent" | "file" | "resource", string> = {
    agent: "M8.4 12a3.6 3.6 0 1 0 7.2 0 3.6 3.6 0 1 0-7.2 0M15.6 8.5v4.8a2.6 2.6 0 0 0 5.2 0V12a8.8 8.8 0 1 0-3.5 7",
    file: "M14 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.5ZM14 3.5v5h5",
    resource: "M9 3.5V8M15 3.5V8M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0ZM12 17v3.5",
  }
  // 装配弹窗动作/模式行 icon(回形针 / 终端 / 清单 / 插件 / 模式)
  const ACTION_ICON: Record<string, string> = {
    attach: "m20 11.5-8 8a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7L9.7 17.2a1.7 1.7 0 0 1-2.4-2.4l7.5-7.5",
    terminal: "m5.5 8 4 4-4 4M12 16.5h6.5",
    plan: "M10.5 6.5H20M10.5 12H20M10.5 17.5H20M4 6.5l1.4 1.4L8 5.3M4 12l1.4 1.4L8 10.8M4 17.5l1.4 1.4L8 16.3",
    "ext-market": "M9 3.5V8M15 3.5V8M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0ZM12 17v3.5",
    mode: "M10.5 6.5H20M10.5 12H20M10.5 17.5H20M4 6.5l1.4 1.4L8 5.3M4 12l1.4 1.4L8 10.8M4 17.5l1.4 1.4L8 16.3",
  }
  const Ic = (p: { d: string; wide?: boolean }) => (
    <svg
      class="a-auto-ic"
      viewBox={p.wide ? "0 0 24 24" : "0 0 16 16"}
      fill="none"
      stroke="currentColor"
      stroke-width={p.wide ? 1.8 : 1.5}
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d={p.d} />
    </svg>
  )

  const slashDescription = (item: SlashItem) => {
    const descriptions = {
      init: "codepuppy.autocomplete.descInit",
      review: "codepuppy.autocomplete.descReview",
      agents: "codepuppy.autocomplete.descAgents",
      "skill-creator": "codepuppy.autocomplete.descSkillCreator",
      "agent-creator": "codepuppy.autocomplete.descAgentCreator",
      "customize-codepuppy": "codepuppy.autocomplete.descCustomizeCodePuppy",
      "integrate-project": "codepuppy.autocomplete.descIntegrateProject",
      "codepuppy-workspace": "codepuppy.autocomplete.descCodePuppyWorkspace",
    } as const
    const key = descriptions[item.trigger as keyof typeof descriptions]
    if (key) return t(key)
    return displayDescription(item)
  }
  const actionLabel = (item: Extract<AssembleRow, { kind: "action" }>) => {
    if (item.id === "attach") return t("codepuppy.autocomplete.attach")
    if (item.id === "terminal") return t("codepuppy.autocomplete.openTerminal")
    if (item.id === "ext-market") return t("codepuppy.autocomplete.extensionMarket")
    return composerAgent() === "plan" ? t("codepuppy.autocomplete.disablePlan") : t("codepuppy.autocomplete.planMode")
  }
  const actionDescription = (item: Extract<AssembleRow, { kind: "action" }>) => {
    if (item.disabled) return t("codepuppy.autocomplete.permLockedPlan", { tier: t(PERM_LABEL_KEY[composerPerm()]) })
    if (item.id === "attach") return t("codepuppy.autocomplete.attachDesc")
    if (item.id === "terminal") return t("codepuppy.autocomplete.openTerminalDesc")
    if (item.id === "ext-market") return t("codepuppy.autocomplete.extensionMarketDesc")
    return composerAgent() === "plan" ? t("codepuppy.autocomplete.disablePlanDesc") : t("codepuppy.autocomplete.planModeDesc")
  }
  const agentDescription = (item: Extract<AssembleRow, { kind: "agent" }>) => {
    if (item.name === "general") return t("codepuppy.autocomplete.agentGeneral")
    if (item.name === "explore") return t("codepuppy.autocomplete.agentExplore")
    return item.desc
  }
  const groupHint = (hint: string | undefined) => {
    if (!hint) return ""
    if (hint.startsWith("git ")) return t("codepuppy.autocomplete.changedFilesHint")
    return t("codepuppy.autocomplete.searchFilesHint")
  }

  let scrollEl: HTMLDivElement | undefined
  // 键盘选中跟随滚动(全量列表配套;nearest 不跳动)
  createEffect(() => {
    const i = active()
    queueMicrotask(() => scrollEl?.querySelector(`[data-idx="${i}"]`)?.scrollIntoView({ block: "nearest" }))
  })

  const RowBody = (p: { it: Item }): JSX.Element => {
    const it = p.it
    if (it.kind === "slash")
      return (
        <>
          <Ic d={SECTION_ICON[it.section]} />
          <span class="a-auto-trig">/{it.trigger}</span>
          <Tooltip label={slashDescription(it)}>
            <span class="a-auto-desc">{slashDescription(it)}</span>
          </Tooltip>
          <span class="a-auto-tag" data-personal={it.tag === "个人" ? "" : undefined}>
            {sourceLabel(it.tag)}
          </span>
        </>
      )
    if (it.kind === "action")
      return (
        <>
          <Ic wide d={ACTION_ICON[it.id]} />
          <span class="a-auto-nm">{actionLabel(it)}</span>
          <Tooltip label={actionDescription(it)}>
            <span class="a-auto-desc">{actionDescription(it)}</span>
          </Tooltip>
          <Show when={it.kbd && !viaButton()}>
            <span class="a-auto-tag">{it.kbd}</span>
          </Show>
        </>
      )
    if (it.kind === "mode")
      return (
        <>
          <Ic wide d={ACTION_ICON.mode} />
          <span class="a-auto-nm">{t("codepuppy.autocomplete.mode", { name: it.id })}</span>
          <Tooltip label={t("codepuppy.autocomplete.modeDesc")}>
            <span class="a-auto-desc">{t("codepuppy.autocomplete.modeDesc")}</span>
          </Tooltip>
          <Show when={it.on}>
            <span class="a-auto-tag" data-personal="">
              {t("codepuppy.autocomplete.enabled")}
            </span>
          </Show>
        </>
      )
    if (it.kind === "agent")
      return (
        <>
          <Ic wide d={AT_ICON.agent} />
          <span class="a-auto-trig">{viaButton() ? "" : "@"}{it.name}</span>
          <Tooltip label={agentDescription(it)}>
            <span class="a-auto-desc">{agentDescription(it)}</span>
          </Tooltip>
          <Show when={!viaButton()}>
            <span class="a-auto-tag" data-personal={it.tag === "个人" ? "" : undefined}>
              {sourceLabel(it.tag)}
            </span>
          </Show>
        </>
      )
    if (it.kind === "resource")
      return (
        <>
          <Ic wide d={AT_ICON.resource} />
          <span class="a-auto-nm">{it.name}</span>
          <Tooltip label={it.uri}>
            <span class="a-auto-desc">{it.template ? t("codepuppy.autocomplete.mcpResourceTemplate", { server: it.server }) : `${it.server} · ${it.uri}`}</span>
          </Tooltip>
          <span class="a-auto-tag">MCP</span>
        </>
      )
    return (
      <>
        <Ic wide d={AT_ICON.file} />
        <span class="a-auto-file">{it.path}</span>
        <span class="a-auto-desc">{t("codepuppy.autocomplete.file")}</span>
      </>
    )
  }

  // Chromium 在列表重渲染时会于光标原地**合成** mousemove(hover 校准)——每次按键都重建行
  // 节点,若物理鼠标恰好悬在弹窗上,合成事件会把键盘选中拽回悬停行(键盘导航被劫持,CDP 实测)。
  // 只认坐标真变化的 mousemove(标准 combobox 手法)。
  let lastMouseX = Number.NaN
  let lastMouseY = Number.NaN
  const isRealMouseMove = (e: MouseEvent) => {
    const calibrated = !Number.isNaN(lastMouseX)
    const moved = e.clientX !== lastMouseX || e.clientY !== lastMouseY
    lastMouseX = e.clientX
    lastMouseY = e.clientY
    return calibrated && moved // 首个事件只校准坐标(它可能就是合成事件),不算移动
  }

  const Row = (p: { it: Item; idx: number }): JSX.Element => {
    const disabled = () => p.it.kind === "action" && !!p.it.disabled
    return (
      <button
        id={optionId(p.it)}
        class="a-pop-item a-auto-row"
        classList={{ "is-active": p.idx === active() && !disabled() }}
        role="option"
        aria-selected={p.idx === active()}
        aria-disabled={disabled() || undefined}
        data-disabled={disabled() ? "" : undefined}
        data-idx={p.idx}
        onMouseDown={(e) => e.preventDefault()}
        onMouseMove={(e) => isRealMouseMove(e) && !disabled() && p.idx >= 0 && setActive(p.idx)}
        onClick={() => select(p.it)}
      >
        <RowBody it={p.it} />
      </button>
    )
  }

  // 界面优化 BR-04:弹窗高度封顶在窗口内可用的空间里(首页朝下:到窗口下缘;对话页朝上:到窗口上缘),内部滚动。
  const fitHeight = () => {
    const el = document.getElementById(listboxId)
    const wrap = el?.closest<HTMLElement>("[data-codepuppy-composer-wrap]")
    if (!el || !wrap) return
    const r = wrap.getBoundingClientRect()
    const room = wrap.dataset.codepuppyComposerWrap === "home" ? window.innerHeight - r.bottom - 14 : r.top - 14
    el.style.maxHeight = `${Math.max(120, Math.min(380, Math.floor(room)))}px`
  }
  createEffect(() => {
    if (open()) queueMicrotask(fitHeight)
  })
  window.addEventListener("resize", fitHeight)
  onCleanup(() => window.removeEventListener("resize", fitHeight))

  const Menu = (): JSX.Element => (
    <Show when={open()}>
      <div
        id={listboxId}
        class="a-pop a-comp-auto"
        role="listbox"
        data-via={viaButton() ? "button" : "token"}
        data-scope={viaButton() ? buttonScope() : undefined}
      >
        <div class="a-comp-auto-scroll" ref={scrollEl}>
          <Show
            when={items().length > 0 || (view()?.mode === "at" && !view()?.query)}
            fallback={
              <div class="a-comp-empty" role="status">
                <b>{t("codepuppy.autocomplete.noMatches")}</b>{t("codepuppy.autocomplete.noMatchesHint")}
              </div>
            }
          >
            <Show
              when={view()?.mode === "slash"}
              fallback={
                /* REQ-073 装配弹窗:添加 / AGENT / 文件 / 扩展(禁用行可见不可选;文件节无查询给提示) */
                <For each={assembleData()?.groups ?? []}>
                  {(g, i) => (
                    <>
                      {/* 「+」菜单(稿 #plus-menu):第一组(添加附件 / 计划模式)不写标题,后面的组之间一条分隔线 */}
                      <Show when={viaButton() && i() > 0}>
                        <div class="a-pop-sep" role="separator" />
                      </Show>
                      <Show when={!(viaButton() && g.label === "添加")}>
                        <div class="a-comp-sec" role="presentation">{groupLabel(g.label)}</div>
                      </Show>
                      <Show when={g.hint}>
                        <div class="a-comp-hint">{groupHint(g.hint)}</div>
                      </Show>
                      <For each={g.rows}>{(it) => <Row it={it} idx={(assembleData()?.flat ?? []).indexOf(it)} />}</For>
                    </>
                  )}
                </For>
              }
            >
              <Show
                when={(slashData()?.groups.length ?? 0) > 0}
                fallback={<For each={items()}>{(it, i) => <Row it={it} idx={i()} />}</For>}
              >
                {/* 无查询:分节渲染(节内序即 flat 序,idx 用 flat.indexOf 保持键盘索引一致) */}
                <For each={slashData()!.groups}>
                  {(g) => (
                    <>
                      <div class="a-comp-sec" role="presentation">{groupLabel(g.label)}</div>
                      <For each={g.items}>{(it) => <Row it={it} idx={(slashData()?.flat ?? []).indexOf(it)} />}</For>
                    </>
                  )}
                </For>
              </Show>
            </Show>
          </Show>
        </div>
        <Show when={!viaButton()}>
          <div class="a-comp-foot">
            <span>{t("codepuppy.autocomplete.selectHint")}</span>
            <span>{t("codepuppy.autocomplete.confirmHint")}</span>
            <span>{t("codepuppy.autocomplete.closeHint")}</span>
            <span class="a-comp-foot-grow" />
            <span class="a-comp-foot-hint">{view()?.mode === "slash" ? t("codepuppy.autocomplete.mentionHint") : t("codepuppy.autocomplete.commandHint")}</span>
            <Show when={items().length > 0}>
              <span>{t("codepuppy.autocomplete.itemCount", { count: items().length })}</span>
            </Show>
          </div>
        </Show>
      </div>
    </Show>
  )

  /** 按钮入口的弹窗开着吗(可指定入口:`plus` = 「+」,`files` = 托盘「文件」)。 */
  const assembleOpen = (scope?: "plus" | "files") => viaButton() && (!scope || buttonScope() === scope)
  return { open, assembleOpen, activeDescendant, listboxId, onKeyDown, onInput, Menu, toggleAssemble }
}

function sourceLabel(tag: SourceTag) {
  if (tag === "内置") return t("codepuppy.autocomplete.sourceBuiltin")
  if (tag === "个人") return t("codepuppy.autocomplete.sourcePersonal")
  if (tag === "项目") return t("codepuppy.autocomplete.sourceProject")
  return tag
}

function groupLabel(label: string) {
  if (label === "内置命令") return t("codepuppy.autocomplete.groupBuiltin")
  if (label === "技能") return t("codepuppy.autocomplete.groupSkills")
  if (label === "项目") return t("codepuppy.autocomplete.groupProject")
  if (label === "AGENT") return t("codepuppy.autocomplete.groupAgent")
  if (label === "添加") return t("codepuppy.autocomplete.groupAdd")
  if (label === "文件") return t("codepuppy.autocomplete.groupFiles")
  if (label === "MCP 资源") return t("codepuppy.autocomplete.groupMcpResources")
  if (label === "扩展") return t("codepuppy.autocomplete.groupExtensions")
  return label
}
