// BuiltinControlsPanel — 定制中心的「内置(上游)」治理(REQ-037,即 REQ-019 递延的 V2 内置管理位)。
// 列原生 agent / 内置 command,逐项 隐藏·禁用·重写;保护项灰显并说明原因(C28 诚实控件);
// denylist/allowlist 可切;「重置治理」全量净除。`#1594`(批准稿 `#hub-skills`):住进技能页与助手页的
// 「系统」分段 —— `part="agents"` 列原生助手(连同名单模式与重置),`part="commands"` 列内置命令;
// 每行 = 名称 + 一行状态 +「…」(隐藏 / 停用 / 自定义)。
//
// 数据流:extIpc.builtinRead/builtinApply/builtinReset(main 校验+物化 home jsonc 受控叶子)→
// props.requestReload()(REQ-234 `#1529`:请 ext 调度器在会话空闲时重载)→ 重载之后的下一条消息生效 → props.reloadAgents() 刷新列表。

import { extensionError, MoreMenu } from "./ext-presentation"
import { createMemo, createSignal, For, onMount, Show } from "solid-js"
import type { CodePuppyBuiltinPolicy } from "../../preload/types"
import type { HubAgent } from "./use-extensions"
import { t } from "../i18n"
import { extIpc } from "./ext-ipc"
import { AlertDialog, Button, Dialog, Textarea } from "../design-system"
import { isInternalAgent } from "../features/extensions/installed"

/** 引擎内置 command(REQ-037 机制核实面;上游冻结,变更随 sync retro 复核)。 */
export const BUILTIN_COMMANDS = ["init", "review"]

const DEFAULT_GOV: CodePuppyBuiltinPolicy = {
  version: 1,
  mode: "denylist",
  agents: { hide: [], disable: [], allow: [], override: {} },
  skills: { deny: [], allowFactory: [] },
  commands: { override: {} },
}

export function BuiltinControlsPanel(props: {
  /** 只列哪一半;缺省两半都列。 */
  part?: "agents" | "commands"
  /** 定制中心搜索时:只列名字里有这段字的项,不带名单模式与「恢复默认设置」;一项都不匹配就什么都不画(#2000 UX-01)。 */
  query?: string
  /** 0.3.7 r2(样张 #hub-agents-list):行直接进频道的「已安装」网格,标「系统内置」;没有名单模式条,「恢复默认设置」在每行的「⋯」里。 */
  embedded?: boolean
  agents: HubAgent[]
  /** 请 ext 调度器重载(等会话空闲);false = 请求没被受理。 */
  requestReload: () => Promise<boolean>
  reloadAgents: () => Promise<void>
  flash: (msg: string, kind?: "success" | "error") => void
}) {
  const [gov, setGov] = createSignal(structuredClone(DEFAULT_GOV))
  const [protection, setProtection] = createSignal<{ hard: string[]; codepuppyInjected: string[]; confirm: string[] }>({ hard: [], codepuppyInjected: [], confirm: [] })
  const [busy, setBusy] = createSignal(false)
  const [err, setErr] = createSignal("")
  const [cmdEdit, setCmdEdit] = createSignal<{ name: string; template: string } | null>(null)
  const [agentEdit, setAgentEdit] = createSignal<{ name: string; prompt: string } | null>(null)
  // #2000 UX-13:停用默认助手与恢复默认都在应用内的确认框里问,不弹系统框。
  const [buildPending, setBuildPending] = createSignal<CodePuppyBuiltinPolicy | null>(null)
  const [resetAsked, setResetAsked] = createSignal(false)

  onMount(() => {
    void extIpc.builtinRead().then((r) => {
      setGov(r.gov)
      setProtection(r.protection)
    }).catch(() => {
      // load failed → keep the empty DEFAULT_GOV but say so, or the user might apply over real config
      setErr(t("codepuppy.builtin.loadFailed"))
    })
  })

  // 面板列出的 agent = 引擎可见原生 agent ∪ 治理中已隐藏/禁用的名字(否则藏了就找不回)
  const agentNames = createMemo(() => {
    const names = new Set<string>()
    for (const a of props.agents) if (a.native !== false) names.add(a.name)
    for (const n of gov().agents.hide) names.add(n)
    for (const n of gov().agents.disable) names.add(n)
    const q = props.query?.trim().toLowerCase()
    // 权限档位与自动化用的内部助手不是用户挑的助手,不列(样张 r2:助手频道不露内部档位助手)。
    return [...names].filter((name) => !isInternalAgent(name) && (!q || name.toLowerCase().includes(q))).sort()
  })
  const commandNames = () => {
    const q = props.query?.trim().toLowerCase()
    return BUILTIN_COMMANDS.filter((name) => !q || `/${name}`.includes(q))
  }
  const visibleAgentNames = createMemo(() => props.agents.map((a) => a.name))

  const protectedReason = (name: string): string | null => {
    const p = protection()
    if (p.hard.includes(name)) return t("codepuppy.builtin.protHard")
    if (p.codepuppyInjected.includes(name)) return t("codepuppy.builtin.protCodePuppy")
    return null
  }

  const apply = async (next: CodePuppyBuiltinPolicy, confirmBuild = false) => {
    if (busy()) return // codex M2:硬闸 —— 全量快照式 apply 并发会互相覆盖(last-write-wins 丢改动)
    setBusy(true)
    setErr("")
    try {
      const r = await extIpc.builtinApply(next, visibleAgentNames(), confirmBuild)
      if (!r.ok) {
        setErr(extensionError(r.reason, "codepuppy.ext.error.builtinApply"))
        props.flash(extensionError(r.reason, "codepuppy.ext.error.builtinApply"), "error")
        return
      }
      setGov(next)
      const refreshed = await props.requestReload()
      void props.reloadAgents()
      props.flash(refreshed ? t("codepuppy.builtin.applied") : t("codepuppy.builtin.appliedPendingReload"), "success")
    } catch {
      // builtinApply threw (IPC/main error) — callers do `void apply(...)`, so without this catch the
      // rejection is silent: busy clears but nothing changed and no feedback (silent-failure class).
      setErr(t("codepuppy.builtin.applyFailed"))
      props.flash(t("codepuppy.builtin.applyFailed"), "error")
    } finally {
      setBusy(false)
    }
  }

  const toggle = (list: "hide" | "disable", name: string) => {
    const g = structuredClone(gov())
    const arr = g.agents[list]
    const i = arr.indexOf(name)
    if (i >= 0) arr.splice(i, 1)
    else arr.push(name)
    const needConfirm = list === "disable" && arr.includes(name) && protection().confirm.includes(name)
    if (needConfirm) return void setBuildPending(g)
    void apply(g)
  }
  const toggleAllow = (name: string) => {
    const g = structuredClone(gov())
    const i = g.agents.allow.indexOf(name)
    if (i >= 0) g.agents.allow.splice(i, 1)
    else g.agents.allow.push(name)
    void apply(g)
  }
  const saveCmdOverride = () => {
    const e = cmdEdit()
    if (!e) return
    const g = structuredClone(gov())
    if (e.template.trim()) g.commands.override[e.name] = { template: e.template }
    else delete g.commands.override[e.name]
    setCmdEdit(null)
    void apply(g)
  }
  const saveAgentOverride = () => {
    const e = agentEdit()
    if (!e) return
    const g = structuredClone(gov())
    if (e.prompt.trim()) g.agents.override[e.name] = { ...(g.agents.override[e.name] ?? {}), prompt: e.prompt }
    else {
      const o = { ...(g.agents.override[e.name] ?? {}) }
      delete o.prompt
      if (Object.keys(o).length) g.agents.override[e.name] = o
      else delete g.agents.override[e.name]
    }
    setAgentEdit(null)
    void apply(g)
  }
  const switchMode = (mode: "denylist" | "allowlist") => {
    if (gov().mode === mode) return
    const g = structuredClone(gov())
    g.mode = mode
    if (mode === "allowlist" && g.agents.allow.length === 0) g.agents.allow = visibleAgentNames() // 起步 = 现状全允许,避免一键全隐
    void apply(g)
  }
  const reset = async () => {
    setBusy(true)
    try {
      const r = await extIpc.builtinReset()
      if (!r.ok) {
        setErr(extensionError(r.reason, "codepuppy.ext.error.builtinReset"))
        return
      }
      setGov(structuredClone(DEFAULT_GOV))
      await props.requestReload()
      void props.reloadAgents()
      props.flash(t("codepuppy.builtin.resetDone"), "success")
    } finally {
      setBusy(false)
    }
  }

  const g = gov
  const showAgents = () => props.part !== "commands"
  const showCommands = () => props.part !== "agents"
  const searching = () => !!props.query?.trim()
  const listed = () => (showAgents() ? agentNames().length : 0) + (showCommands() ? commandNames().length : 0)
  return (
    <Show when={!searching() || listed() > 0}>
    <div class="codepuppy-gov" data-builtin-search={searching() ? "" : undefined} data-embedded={props.embedded ? "" : undefined}>
      <Show when={showAgents() && !searching() && !props.embedded}>
        <div class="codepuppy-gov-bar">
          <span class="codepuppy-gov-mode">
            <button data-on={g().mode === "denylist" ? "" : undefined} disabled={busy()} onClick={() => switchMode("denylist")}>
              {t("codepuppy.builtin.denylist")}
            </button>
            <button data-on={g().mode === "allowlist" ? "" : undefined} disabled={busy()} onClick={() => switchMode("allowlist")}>
              {t("codepuppy.builtin.allowlist")}
            </button>
          </span>
          <button class="codepuppy-ext-inline-cta" disabled={busy()} onClick={() => setResetAsked(true)}>
            {t("codepuppy.builtin.reset")}
          </button>
        </div>
      </Show>
      <Show when={err()}>
        <p class="codepuppy-ext-import-err">{err()}</p>
      </Show>

      <div class="codepuppy-ext-grid">
        {/* agents */}
        <Show when={showAgents()}>
          <For each={agentNames()}>
            {(name) => {
              const prot = () => protectedReason(name)
              const hidden = () => g().agents.hide.includes(name)
              const disabled = () => g().agents.disable.includes(name)
              const overridden = () => !!g().agents.override[name]?.prompt
              const allowed = () => g().agents.allow.includes(name)
              const state = () =>
                [
                  hidden() ? t("codepuppy.builtin.stateHidden") : "",
                  disabled() ? t("codepuppy.builtin.stateDisabled") : "",
                  overridden() ? t("codepuppy.builtin.stateOverridden") : "",
                  g().mode === "allowlist" ? (allowed() ? t("codepuppy.builtin.inAllow") : t("codepuppy.builtin.notInAllow")) : "",
                ]
                  .filter(Boolean)
                  .join(" · ") || t("codepuppy.ext.builtinAgentLabel")
              return (
                <div class="codepuppy-ext-kit" data-gov-dim={disabled() || hidden() ? "" : undefined} data-builtin-agent={name}>
                  <span class="codepuppy-ext-kit-ic">
                    {(name[0] ?? "?").toUpperCase()}
                  </span>
                  <div class="codepuppy-ext-kit-body">
                    <div class="codepuppy-ext-kit-ttl">
                      <b class="codepuppy-ext-man-name">{name}</b>
                      <Show when={props.embedded || searching()}>
                        <span class="ui-badge src" data-provenance="builtin">系统内置</span>
                      </Show>
                    </div>
                    <div class="codepuppy-ext-kit-desc" title={prot() ?? undefined}>
                      {prot() ? `${t("codepuppy.builtin.protected")} · ${prot()}` : props.embedded && state() === t("codepuppy.ext.builtinAgentLabel") ? (props.agents.find((a) => a.name === name)?.description ?? state()) : state()}
                    </div>
                  </div>
                  <span class="codepuppy-ext-kit-act">
                  <Show when={!prot()}>
                    <MoreMenu
                      id={`builtin-agent:${name}`}
                      label={`系统内置 ${name} ${t("codepuppy.ext.more")}`}
                      disabled={busy()}
                      items={[
                        ...(g().mode === "allowlist"
                          ? [{ key: "allow", label: allowed() ? t("codepuppy.builtin.deny") : t("codepuppy.builtin.allow"), onSelect: () => toggleAllow(name) }]
                          : []),
                        { key: "hide", label: hidden() ? t("codepuppy.builtin.unhide") : t("codepuppy.builtin.hide"), onSelect: () => toggle("hide", name) },
                        { key: "disable", label: disabled() ? t("codepuppy.builtin.enable") : t("codepuppy.builtin.disable"), onSelect: () => toggle("disable", name) },
                        {
                          key: "override",
                          label: t("codepuppy.builtin.override"),
                          onSelect: () => setAgentEdit({ name, prompt: String(g().agents.override[name]?.prompt ?? "") }),
                        },
                        ...(props.embedded ? [{ key: "reset", label: t("codepuppy.builtin.reset"), danger: true, onSelect: () => setResetAsked(true) }] : []),
                      ]}
                    />
                  </Show>
                  </span>
                </div>
              )
            }}
          </For>
        </Show>

        {/* builtin commands */}
        <Show when={showCommands()}>
          <For each={commandNames()}>
            {(name) => {
              const overridden = () => !!g().commands.override[name]
              return (
                <div class="codepuppy-ext-kit" data-builtin-command={name}>
                  <span class="codepuppy-ext-kit-ic">
                    /
                  </span>
                  <div class="codepuppy-ext-kit-body">
                    <div class="codepuppy-ext-kit-ttl">
                      <b class="codepuppy-ext-man-name">/{name}</b>
                      <Show when={props.embedded || searching()}>
                        <span class="ui-badge src" data-provenance="builtin">系统内置</span>
                      </Show>
                    </div>
                    <div class="codepuppy-ext-kit-desc" title={t("codepuppy.builtin.cmdNote")}>
                      {overridden() ? t("codepuppy.builtin.stateOverridden") : t("codepuppy.ext.typeCommand")}
                    </div>
                  </div>
                  <span class="codepuppy-ext-kit-act">
                  <MoreMenu
                    id={`builtin-command:${name}`}
                    label={`系统内置 /${name} ${t("codepuppy.ext.more")}`}
                    disabled={busy()}
                    items={[
                      {
                        key: "override",
                        label: overridden() ? t("codepuppy.builtin.editOverride") : t("codepuppy.builtin.override"),
                        onSelect: () => setCmdEdit({ name, template: g().commands.override[name]?.template ?? "" }),
                      },
                    ]}
                  />
                  </span>
                </div>
              )
            }}
          </For>
        </Show>
      </div>

      {/* 重写编辑器:模态对话框(焦点进框、按钮在右下),空 = 恢复默认。关上即卸载。 */}
      <Show when={cmdEdit()}>
        {(e) => (
          <Dialog
            open
            onOpenChange={(open) => !open && setCmdEdit(null)}
            title={`${t("codepuppy.builtin.override")} /${e().name}`}
            width="lg"
            footer={
              <>
                <Button variant="ghost" onClick={() => setCmdEdit(null)}>{t("codepuppy.builtin.cancel")}</Button>
                <Button variant="primary" loading={busy()} onClick={saveCmdOverride} data-gov-save="">{t("codepuppy.builtin.save")}</Button>
              </>
            }
          >
            <Textarea
              label={t("codepuppy.builtin.cmdTemplate")}
              rows={8}
              value={e().template}
              onChange={(template) => setCmdEdit({ ...e(), template })}
              placeholder={t("codepuppy.builtin.cmdPlaceholder")}
            />
          </Dialog>
        )}
      </Show>
      <Show when={agentEdit()}>
        {(e) => (
          <Dialog
            open
            onOpenChange={(open) => !open && setAgentEdit(null)}
            title={`${t("codepuppy.builtin.override")} ${e().name}`}
            width="lg"
            footer={
              <>
                <Button variant="ghost" onClick={() => setAgentEdit(null)}>{t("codepuppy.builtin.cancel")}</Button>
                <Button variant="primary" loading={busy()} onClick={saveAgentOverride} data-gov-save="">{t("codepuppy.builtin.save")}</Button>
              </>
            }
          >
            <Textarea
              label={t("codepuppy.builtin.agentPrompt")}
              rows={8}
              value={e().prompt}
              onChange={(prompt) => setAgentEdit({ ...e(), prompt })}
              placeholder={t("codepuppy.builtin.agentPromptPlaceholder")}
            />
          </Dialog>
        )}
      </Show>
      <Show when={buildPending()}>
        {(next) => (
          <AlertDialog
            open
            onOpenChange={(open) => !open && setBuildPending(null)}
            title={t("codepuppy.builtin.buildConfirmTitle")}
            description={t("codepuppy.builtin.buildConfirm")}
            confirmLabel={t("codepuppy.builtin.disable")}
            cancelLabel={t("codepuppy.builtin.cancel")}
            tone="danger"
            onConfirm={() => apply(next(), true)}
          />
        )}
      </Show>
      <Show when={resetAsked()}>
        <AlertDialog
          open
          onOpenChange={setResetAsked}
          title={t("codepuppy.builtin.resetConfirmTitle")}
          description={t("codepuppy.builtin.resetConfirm")}
          confirmLabel={t("codepuppy.builtin.reset")}
          cancelLabel={t("codepuppy.builtin.cancel")}
          tone="danger"
          onConfirm={reset}
        />
      </Show>
    </div>
    </Show>
  )
}
