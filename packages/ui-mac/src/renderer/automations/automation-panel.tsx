import { recordWorkspaceOpen } from "../codepuppy-ui/workspace-writable"
// 自动化(定时任务)面板 —— REQ-021 A1 的全部用户面:任务列表 / 一句话新建(确定性解析 →
// 预览卡逐字段可改)/ 详情(编辑 + 运行历史 + 回跳会话)。外壳的自动化模式页:页面根在主区宿主里随文档流
// 铺满(features/automations/automations-page.tsx,#1908);数据全走 window.api.automations(调度与执行在 main),
// 本组件零引擎耦合。
// 诚实边界(A1.3):应用未运行不执行 —— 页头常驻明示 +「登录时启动」开关。

import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js"
import { t } from "../i18n"
import { pushToast } from "../codepuppy-ui/Toast"
import type { AuthState } from "../../preload/types"
import type { AutomationRunRecord, AutomationSchedule, AutomationTask } from "../../shared/automation-types"
import { AUTOMATION_DEFAULTS } from "../../shared/automation-types"
import { describeSchedule, isValidCron, parseCron } from "../../shared/automation-schedule"
import { parseAutomationText } from "../../shared/automation-nl"
import { subscribeAuthState } from "../auth-recovery"
import { Svg } from "../extensions/ext-presentation"
import { automationFilter, automationMatchesFilter, automationOpen, automationRequest, automationRunOpener, clearAutomationRequest, setAutomationOpen } from "./automation-state"
import { automationActionCopy, scheduleRefusalCopy } from "./schedule-refusal-copy"
import { cloudDisabledReasonCopy } from "./cloud-disabled-reason-copy"
import { fmtWhen } from "./automation-when"
import { CloudJobResultSheet } from "./cloud-job-result"
import { Button, DirectoryRow } from "../design-system"
import "./automation-panel.css"

type ListedTask = AutomationTask & { nextFireAt: number | null; running: boolean }

// ── 表单模型:schedule ⇄ 可编辑字段 ──────────────────────────────────────────────────────────

type FormKind = "daily" | "weekly" | "monthly" | "interval" | "cron"
interface ScheduleForm {
  kind: FormKind
  time: string // "HH:mm"(daily/weekly/monthly)
  dows: number[] // weekly
  dom: number // monthly
  everyMinutes: number // interval
  cronExpr: string // cron
}

const DEFAULT_FORM: ScheduleForm = { kind: "daily", time: "09:00", dows: [1], dom: 1, everyMinutes: 60, cronExpr: "0 9 * * *" }

function pad(n: number): string {
  return String(n).padStart(2, "0")
}

/** cron → 表单形状(识别不了的保持 raw cron 可编辑,不丢信息)。 */
function toForm(schedule: AutomationSchedule): ScheduleForm {
  if (schedule.kind === "interval") return { ...DEFAULT_FORM, kind: "interval", everyMinutes: schedule.everyMinutes }
  if (schedule.kind === "once") return { ...DEFAULT_FORM, kind: "cron", cronExpr: "0 9 * * *" } // A1 UI 不产 once
  try {
    const spec = parseCron(schedule.expr)
    if (spec.minute.size === 1 && spec.hour.size === 1 && spec.month.size === 12) {
      const time = `${pad([...spec.hour][0])}:${pad([...spec.minute][0])}`
      if (spec.dom === null && spec.dow === null) return { ...DEFAULT_FORM, kind: "daily", time }
      if (spec.dom === null && spec.dow) return { ...DEFAULT_FORM, kind: "weekly", time, dows: [...spec.dow].sort() }
      if (spec.dow === null && spec.dom?.size === 1) return { ...DEFAULT_FORM, kind: "monthly", time, dom: [...spec.dom][0] }
    }
  } catch {
    /* fall through to raw */
  }
  return { ...DEFAULT_FORM, kind: "cron", cronExpr: schedule.expr }
}

function fromForm(form: ScheduleForm): AutomationSchedule | { error: string } {
  const [h, m] = form.time.split(":").map((n) => parseInt(n, 10))
  const timeOk = Number.isFinite(h) && Number.isFinite(m) && h >= 0 && h <= 23 && m >= 0 && m <= 59
  switch (form.kind) {
    case "daily":
      if (!timeOk) return { error: t("codepuppy.auto.errTime") }
      return { kind: "cron", expr: `${m} ${h} * * *` }
    case "weekly":
      if (!timeOk) return { error: t("codepuppy.auto.errTime") }
      if (form.dows.length === 0) return { error: t("codepuppy.auto.errDow") }
      return { kind: "cron", expr: `${m} ${h} * * ${[...form.dows].sort().join(",")}` }
    case "monthly":
      if (!timeOk) return { error: t("codepuppy.auto.errTime") }
      if (form.dom < 1 || form.dom > 31) return { error: t("codepuppy.auto.errDom") }
      return { kind: "cron", expr: `${m} ${h} ${form.dom} * *` }
    case "interval":
      if (!Number.isFinite(form.everyMinutes) || form.everyMinutes < AUTOMATION_DEFAULTS.minIntervalMinutes)
        return { error: t("codepuppy.auto.errInterval", { min: AUTOMATION_DEFAULTS.minIntervalMinutes }) }
      return { kind: "interval", everyMinutes: Math.round(form.everyMinutes) }
    case "cron":
      if (!isValidCron(form.cronExpr)) return { error: t("codepuppy.auto.errCron") }
      return { kind: "cron", expr: form.cronExpr.trim() }
  }
}

const DOW_LABELS = ["日", "一", "二", "三", "四", "五", "六"]

function statusDot(r: AutomationRunRecord | undefined): { cls: string; label: string } {
  if (!r) return { cls: "idle", label: t("codepuppy.auto.neverRan") }
  if (r.status === "ok") return { cls: "ok", label: t("codepuppy.auto.lastOk") }
  if (r.status === "skipped-overlap" || r.status === "skipped-cap") return { cls: "skip", label: t("codepuppy.auto.lastSkipped") }
  return { cls: "err", label: r.status === "timeout" ? t("codepuppy.auto.lastTimeout") : t("codepuppy.auto.lastFailed") }
}

export function AutomationPanel() {
  const [tasks, setTasks] = createSignal<ListedTask[]>([])
  const [pausedAll, setPausedAll] = createSignal(false)
  const [loginItem, setLoginItem] = createSignal(false)
  const [authState, setAuthState] = createSignal<AuthState>({ status: "logged-out", mode: "byok" })
  onCleanup(subscribeAuthState(setAuthState))

  // 视图:list(默认)/ edit(新建或编辑,editing=null 为新建)
  const [view, setView] = createSignal<"list" | "edit">("list")
  const [editing, setEditing] = createSignal<ListedTask | null>(null)
  /** 打开着的云作业结果(DESIGN-v033-plugins-preview-office §4.9):目录 = 任务项目,jobId 同时是结果 run 的 runId。 */
  const [jobResult, setJobResult] = createSignal<{ directory: string; jobId: string; title: string } | undefined>()

  // 新建一句话输入
  const [nlInput, setNlInput] = createSignal("")
  const [parseNote, setParseNote] = createSignal("")

  // 编辑表单
  const [fName, setFName] = createSignal("")
  const [fPrompt, setFPrompt] = createSignal("")
  const [fDir, setFDir] = createSignal("")
  const [fForm, setFForm] = createSignal<ScheduleForm>({ ...DEFAULT_FORM })
  const [fMaxMin, setFMaxMin] = createSignal<number>(AUTOMATION_DEFAULTS.maxDurationMin)
  const [fProfile, setFProfile] = createSignal<"readonly" | "standard">("readonly")
  const [fExec, setFExec] = createSignal<"local" | "cloud">("local")
  const [cloudStates, setCloudStates] = createSignal<Map<string, { enabled: boolean; disabled_reason: string | null }>>(new Map())
  const [llmBusy, setLlmBusy] = createSignal(false)
  const [runNowBusy, setRunNowBusy] = createSignal<string | null>(null)
  const [fNotify, setFNotify] = createSignal(true)
  const [fErr, setFErr] = createSignal("")
  const [saving, setSaving] = createSignal(false)
  // [#1592 AC5] 改成「可改文件」的确认在表单内完成(取代系统原生确认框):保存时需要确认就先亮出
  // 确认行;点「确定」记下确认再保存,点「改回只读」退回只读。改了权限 / 换了表单就作废。
  const [standardConfirmOpen, setStandardConfirmOpen] = createSignal(false)
  const [standardAcked, setStandardAcked] = createSignal(false)
  const setProfile = (profile: "readonly" | "standard") => {
    setFProfile(profile)
    setStandardConfirmOpen(false)
    setStandardAcked(false)
  }
  // [#1592 AC4] 云端执行要 Code Puppy 账户的登录令牌 —— 判据是**账户登录状态**,不是认证模式
  // (已登录、正在用自带 Key 的用户照样能存云端任务)。
  const accountSignedIn = () => authState().status === "logged-in"

  const refresh = async () => {
    try {
      const r = await window.api.automations.list()
      setTasks(r.tasks)
      setPausedAll(r.state.pausedAll)
      setLoginItem(r.loginItem)
      // A3:云档存在时回读 B 侧状态(熔断/停用原因)+ 拉回错过 run;离线保持本地态。
      if (r.tasks.some((t) => t.execution === "cloud")) {
        void window.api.automations.cloudSync().then((cs) => {
          if (cs.schedules) setCloudStates(new Map(cs.schedules.map((x) => [x.id, { enabled: x.enabled, disabled_reason: x.disabled_reason }])))
          if ("pulled" in cs.pulled && cs.pulled.pulled > 0) void window.api.automations.list().then((r2) => setTasks(r2.tasks))
        })
      }
    } catch {
      /* transient */
    }
  }
  void refresh()
  onCleanup(window.api.automations.onEvent(() => void refresh()))

  // 面板打开时刷新(nextFireAt 是快照)
  let wasOpen = false
  const openNow = createMemo(() => {
    const o = automationOpen()
    if (o && !wasOpen) void refresh()
    wasOpen = o
    return o
  })

  let pageRoot: HTMLElement | undefined
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || !automationOpen()) return
    // #1908:页面在外壳主区里,与 ⌘K、结果抽屉这类叠层并存。别处已经处理掉的 Esc,或页外还开着对话框时,
    // 这一下 Esc 归那一层。页面自己的内嵌确认(页内的 role="alertdialog")在场时,Esc 只收起这个确认,
    // 没保存的编辑原样留着;再按一次才从编辑退回列表。
    if (e.defaultPrevented) return
    if ([...document.querySelectorAll('[role="dialog"], [role="alertdialog"]')].some((overlay) => !pageRoot?.contains(overlay))) return
    if (standardConfirmOpen()) return void setStandardConfirmOpen(false)
    if (view() === "edit") return backToList()
    setAutomationOpen(false)
  }
  document.addEventListener("keydown", onKey)
  onCleanup(() => document.removeEventListener("keydown", onKey))

  const backToList = () => {
    setView("list")
    setEditing(null)
    setFErr("")
    setStandardConfirmOpen(false)
    setStandardAcked(false)
  }

  // REQ-071/ADR-025:新建任务目标目录默认 ~/Alpha(用户可改;真正落盘由 main 侧 lazy 供给)。
  const fillDefaultDir = () => {
    void window.api
      .workspaceDefaultDir()
      .then((d) => {
        if (!fDir()) setFDir(d)
      })
      .catch(() => {})
  }

  const startCreate = () => {
    const text = nlInput().trim()
    const parsed = parseAutomationText(text)
    setEditing(null)
    setFName(parsed.prompt.slice(0, 24) || t("codepuppy.auto.untitled"))
    setFPrompt(parsed.prompt)
    setFDir("")
    fillDefaultDir()
    setFForm(parsed.schedule ? toForm(parsed.schedule) : { ...DEFAULT_FORM })
    setParseNote(
      text
        ? parsed.schedule
          ? t("codepuppy.auto.parsed", { desc: describeSchedule(parsed.schedule) })
          : t("codepuppy.auto.parseFallback")
        : "",
    )
    setFMaxMin(AUTOMATION_DEFAULTS.maxDurationMin)
    setProfile("readonly")
    setFExec("local")
    setFNotify(true)
    setFErr("")
    setView("edit")
  }

  // REQ-071 T2:预置「每日总结」模板 —— 只预填表单,不自动保存/启用(默认不开,ADR-025);
  // standard 档(要写 Journal)在保存时照走既有确认门。
  const startDailyTemplate = () => {
    setEditing(null)
    setFName(t("codepuppy.auto.tplDailyName"))
    setFPrompt(t("codepuppy.auto.tplDailyPrompt"))
    setFDir("")
    fillDefaultDir()
    setFForm({ ...DEFAULT_FORM, kind: "daily", time: "21:00" })
    setParseNote("")
    setFMaxMin(AUTOMATION_DEFAULTS.maxDurationMin)
    setProfile("standard")
    setFExec("local")
    setFNotify(true)
    setFErr("")
    setView("edit")
  }

  // #1911 3A:左栏的筛选决定列哪些任务;左栏点一条任务或模板,这里取走请求并打开它。
  const visibleTasks = createMemo(() => tasks().filter((task) => automationMatchesFilter(task, automationFilter(), pausedAll())))
  const startEdit = (task: ListedTask) => {
    setEditing(task)
    setFName(task.name)
    setFPrompt(task.prompt)
    setFDir(task.target.projectDir)
    setFForm(toForm(task.schedule))
    setFMaxMin(task.budget.maxDurationMin)
    setProfile(task.permissionProfile === "standard" ? "standard" : "readonly")
    setFExec(task.execution === "cloud" ? "cloud" : "local")
    setFNotify(task.notify.system)
    setParseNote("")
    setFErr("")
    setView("edit")
  }

  createEffect(() => {
    const target = automationRequest()
    if (!target) return
    if (target.kind === "template") {
      clearAutomationRequest()
      startDailyTemplate()
      return
    }
    const task = tasks().find((item) => item.id === target.id)
    if (!task) return
    clearAutomationRequest()
    startEdit(task)
  })

  const pickDir = async () => {
    const picked = await window.api.openDirectoryPicker({ title: t("codepuppy.auto.pickProject") })
    const dir = Array.isArray(picked) ? picked[0] : picked
    if (dir) setFDir(dir)
  }

  const save = async () => {
    setFErr("")
    const schedule = fromForm(fForm())
    if ("error" in schedule) return setFErr(schedule.error)
    if (!fName().trim()) return setFErr(t("codepuppy.auto.errName"))
    if (!fPrompt().trim()) return setFErr(t("codepuppy.auto.errPrompt"))
    if (!fDir()) return setFErr(t("codepuppy.auto.errDir"))
    const prev = editing()
    // A2:standard(可写)档启用确认 —— 无人值守可写可执行,风险显式(命令黑名单非穷尽)
    if (fProfile() === "standard" && prev?.permissionProfile !== "standard" && !standardAcked()) {
      setStandardConfirmOpen(true)
      return
    }
    const task: AutomationTask = {
      id: prev?.id ?? `auto-${crypto.randomUUID().slice(0, 8)}`,
      name: fName().trim(),
      nlText: prev?.nlText ?? nlInput().trim(),
      schedule,
      target: { projectDir: fDir(), agent: fProfile() === "standard" ? AUTOMATION_DEFAULTS.agentStandard : AUTOMATION_DEFAULTS.agent },
      prompt: fPrompt().trim(),
      execution: fExec(),
      cloudScheduleId: prev?.cloudScheduleId,
      permissionProfile: fProfile(),
      budget: { maxDurationMin: fMaxMin() },
      overlapPolicy: "skip",
      catchUpPolicy: "skip",
      notify: { system: fNotify() },
      // U02:启停、运行记录与创建时间以 main 磁盘上的为准(编辑期间可能又跑了一次),这里不回传快照。
      enabled: prev?.enabled ?? true,
      createdAt: prev?.createdAt ?? new Date().toISOString(),
    }
    setSaving(true)
    try {
      const r = await window.api.automations.save(task)
      // [#969] 拒绝带**结构槽** `code`(云端注册被拒 / 改本地时云端删除被拒 / [#1001] 本机校验或落盘
      // 失败)—— 换成人话再上屏。`reason` 是 main 的日志串(英文或半英半中),**永不上屏**:万一没带
      // code,说一句通用的保存失败。
      if (!r.ok) return setFErr(r.code ? scheduleRefusalCopy(r.code, r.netLayer) : t("codepuppy.auto.saveFailed"))
      pushToast({ kind: "success", title: t("codepuppy.auto.saved") })
      setNlInput("")
      await refresh()
      backToList()
    } catch {
      // save threw (IPC/main) — without this catch the rejection is silent (saving clears, nothing
      // written, no feedback). Surface it in the form error + a toast.
      setFErr(t("codepuppy.auto.saveFailed"))
      pushToast({ kind: "error", title: t("codepuppy.auto.saveFailed") })
    } finally {
      setSaving(false)
    }
  }

  const remove = async (id: string) => {
    try {
      const r = await window.api.automations.remove(id)
      // [#994] 云端没删掉时 main 返回 `{ ok:false, code }` 而不是抛出 —— 过去这里整个丢弃,用户
      // 回到列表看见那条还在、没有任何解释,而云端那条照常按时跑。原因换成人话放进提示里。
      if (!r.ok) pushToast({ kind: "error", title: t("codepuppy.auto.removeFailed"), detail: r.code ? scheduleRefusalCopy(r.code, r.netLayer) : undefined })
    } catch {
      // remove threw (IPC/main) → toast so a failed delete isn't silent
      pushToast({ kind: "error", title: t("codepuppy.auto.removeFailed") })
      return
    }
    await refresh()
    backToList()
  }

  const openSession = async (task: ListedTask, rec: AutomationRunRecord) => {
    // `#1951`:只有本机运行留下的会话可打开;旧记录(只有会话字段、没有 target)不迁移、不推断。
    const sessionID = rec.target?.kind === "local-session" ? rec.target.sessionID : undefined
    if (!sessionID) return
    // #925:key 在点击那一刻取。缺席 ⇒ 引擎侧身份不成立(sidecar 未就绪/重启中)——run 列表走
    // IPC 照样能显示,所以这里**到得了**;如实提示,不挑一个 server 瞎跳(fail-closed)。
    const connection = await window.api.automations.connection().catch(() => undefined)
    const key = connection?.serverKey
    const open = automationRunOpener()
    if (!key || !open) {
      pushToast({ kind: "error", title: t("codepuppy.home.engineUnavailable") })
      return
    }
    await recordWorkspaceOpen(key, task.target.projectDir)
    setAutomationOpen(false)
    open({ serverKey: key, url: connection!.url }, sessionID)
  }

  const projectName = (dir: string) => dir.split("/").filter(Boolean).pop() ?? dir

  return (
    <Show when={openNow()}>
      <>
        <div class="a-ui codepuppy-page codepuppy-auto-page" role="region" data-top-level-page="automation" aria-label={t("codepuppy.sidebar.automation")} ref={(element) => (pageRoot = element)}>
          {/* 页头与定制中心 / 设置同一套(#automation `.phd`):一枚当前页签 + 底部发丝线;编辑页前面多一个返回面包屑。 */}
          <header class="codepuppy-auto-head">
            <div class="codepuppy-auto-head-t">
              <Show when={view() === "edit"}>
                <button class="codepuppy-auto-crumb" onClick={backToList}>
                  <Svg class="codepuppy-ic codepuppy-ic-sm" d="M14 6l-6 6 6 6" />
                  {t("codepuppy.sidebar.automation")}
                </button>
                <span class="codepuppy-auto-crumb-sep">/</span>
              </Show>
              <h1 class="codepuppy-auto-tab">{view() === "edit" ? (editing() ? t("codepuppy.auto.editTitle") : t("codepuppy.auto.newTitle")) : t("codepuppy.auto.allTasks")}</h1>
            </div>
          </header>

          <div class="codepuppy-auto-scroll">
            <div class="codepuppy-auto-center">
              <Show when={view() === "list"}>
                {/* 诚实边界 + 全局开关行 */}
                <div class="codepuppy-auto-note">
                  <span>{t("codepuppy.auto.offlineNote")}</span>
                  <span class="codepuppy-auto-note-grow" />
                  <label class="codepuppy-auto-check">
                    <input
                      class="codepuppy-settings-switch"
                      type="checkbox"
                      checked={loginItem()}
                      onChange={(e) => {
                        void window.api.automations.loginItem(e.currentTarget.checked).then((r) => setLoginItem(r.openAtLogin))
                      }}
                    />
                    {t("codepuppy.auto.loginItem")}
                  </label>
                  <label class="codepuppy-auto-check">
                    <input
                      class="codepuppy-settings-switch"
                      type="checkbox"
                      checked={pausedAll()}
                      onChange={(e) => {
                        const input = e.currentTarget
                        const pause = input.checked
                        void window.api.automations.pauseAll(pause).then((r) => {
                          // U01:云端任务没停住 / 没开起来 ⇒ 开关回到原位(状态没变,信号不会替它翻回去),并说明原因。
                          if (!r.ok) input.checked = !pause
                          if (!r.ok)
                            pushToast({
                              kind: "error",
                              title: pause ? t("codepuppy.auto.pauseAllFailed") : t("codepuppy.auto.resumeAllFailed"),
                              detail: r.code ? scheduleRefusalCopy(r.code, r.netLayer) : undefined,
                            })
                          void refresh()
                        })
                      }}
                    />
                    {t("codepuppy.auto.pauseAll")}
                  </label>
                </div>
                {/* `#1965`:额度说明按任务的执行位置:有本机任务(或还没有任务)说本机那句,有云端任务说云端那句,两种都有两句都在。 */}
                <Show when={authState().status === "logged-in" && authState().mode === "platform" && (tasks().length === 0 || tasks().some((task) => task.execution !== "cloud"))}>
                  <p class="codepuppy-auto-hint" data-codepuppy-auto-cost="local">
                    {t("codepuppy.auto.platformCost")}
                  </p>
                </Show>
                <Show when={tasks().some((task) => task.execution === "cloud")}>
                  <p class="codepuppy-auto-hint" data-codepuppy-auto-cost="cloud">
                    <b>{t("codepuppy.auto.cloudRunTitle")}</b> {t("codepuppy.auto.cloudRunLimit")}
                  </p>
                </Show>

                {/* 一句话新建 */}
                <div class="codepuppy-auto-new">
                  <input
                    class="codepuppy-auto-nl"
                    placeholder={t("codepuppy.auto.nlPlaceholder")}
                    value={nlInput()}
                    onInput={(e) => setNlInput(e.currentTarget.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && nlInput().trim()) startCreate()
                    }}
                  />
                  <button class="codepuppy-ext-add" data-variant="primary" onClick={startCreate}>
                    {t("codepuppy.auto.create")}
                  </button>
                </div>

                {/* REQ-071 T2:每日总结模板(预填表单,保存/启用仍由用户显式完成) */}
                <button class="codepuppy-auto-example" onClick={startDailyTemplate}>
                  {t("codepuppy.auto.tplDaily")}
                </button>

                <Show
                  when={tasks().length > 0}
                  fallback={
                    <div class="codepuppy-auto-empty">
                      <b>{t("codepuppy.auto.emptyTitle")}</b>
                      <p>{t("codepuppy.auto.emptySub")}</p>
                      <button class="codepuppy-auto-example" onClick={() => setNlInput(t("codepuppy.auto.exampleText"))}>
                        {t("codepuppy.auto.exampleText")}
                      </button>
                    </div>
                  }
                >
                  <div class="codepuppy-auto-grp">
                    {t("codepuppy.auto.tasks")}
                    <span class="codepuppy-auto-grp-n">{visibleTasks().length}</span>
                  </div>
                  <div class="codepuppy-auto-list" role="list" data-paused={pausedAll() ? "" : undefined}>
                    <For each={visibleTasks()}>
                      {(task) => {
                        const dot = () => statusDot(task.lastRun)
                        // §4.10(#1948):设计系统的目录行 —— 任务名是行的主按钮(键盘可达、回车打开详情),「立即运行」与开关在动作槽里并列。
                        return (
                          <DirectoryRow
                            name={task.name}
                            onOpen={() => startEdit(task)}
                            lead={
                              <span class="codepuppy-auto-mono" data-st={task.running ? "run" : dot().cls}>
                                <Svg d="M4 5.5h16v14.5H4zM4 10h16M8.5 3.5v4M15.5 3.5v4" />
                              </span>
                            }
                            // 每个任务一行:周期 · 项目 · 权限(云端任务另标「云端」)
                            description={[
                              describeSchedule(task.schedule),
                              projectName(task.target.projectDir),
                              task.permissionProfile === "standard" ? t("codepuppy.auto.permStandard") : t("codepuppy.auto.permReadonly"),
                              ...(task.execution === "cloud" ? [t("codepuppy.auto.execCloud")] : []),
                            ].join(" · ")}
                            meta={
                              <div class="codepuppy-auto-row-st" data-off={!task.enabled || pausedAll() ? "" : undefined}>
                                <span class="codepuppy-auto-when">
                                  {task.running
                                    ? t("codepuppy.auto.runningNow")
                                    : task.enabled && !pausedAll()
                                      ? `${t("codepuppy.auto.next")} ${fmtWhen(task.nextFireAt)}`
                                      : task.disabledReason === "consecutive_failures"
                                        ? t("codepuppy.auto.disabledBreaker", { n: AUTOMATION_DEFAULTS.failureBreaker })
                                        : t("codepuppy.auto.disabled")}
                                </span>
                                <small>
                                  <Show when={task.cloudScheduleId && cloudStates().get(task.cloudScheduleId!)?.disabled_reason}>
                                    {(reason) => (
                                      <>
                                        {/* [#778] 每个停用理由各说各的;不认识的走兜底,不归进任何已知理由 */}
                                        {cloudDisabledReasonCopy(reason())}
                                        <Show when={task.lastRun}>{" · "}</Show>
                                      </>
                                    )}
                                  </Show>
                                  <Show when={task.lastRun} fallback={dot().label}>
                                    {dot().label} · {fmtWhen(Date.parse(task.lastRun!.at))}
                                    {/* [#1592] 已知原因出人话;原始报错只留在运行记录,不上列表行。 */}
                                    <Show when={automationActionCopy(task.lastRun!.reasonCode)}>{(copy) => <> · {copy()}</>}</Show>
                                  </Show>
                                </small>
                              </div>
                            }
                            action={
                              <>
                                <button
                                  class="codepuppy-ext-inline-cta"
                                  disabled={task.running || runNowBusy() === task.id}
                                  data-codepuppy-auto-run-now={task.id}
                                  // [#1592 AC2] 云端任务的手动运行其实在本机执行(平台没有立即触发接口)—— 如实标注,行为不变。
                                  title={
                                    task.execution === "cloud"
                                      ? t("codepuppy.auto.runNowLocalHint")
                                      : t("codepuppy.auto.runNowHint", { cap: AUTOMATION_DEFAULTS.dailyRunCap })
                                  }
                                  onClick={() => {
                                    setRunNowBusy(task.id)
                                    void window.api.automations
                                      .runNow(task.id)
                                      .then((r) => {
                                        if (!r.ok) pushToast({ kind: "error", title: automationActionCopy(r.code) ?? t("codepuppy.auto.runNowFailed") })
                                      })
                                      .finally(() => {
                                        setRunNowBusy(null)
                                        void refresh()
                                      })
                                  }}
                                >
                                  {runNowBusy() === task.id
                                    ? t("codepuppy.auto.runNowBusy")
                                    : task.execution === "cloud"
                                      ? t("codepuppy.auto.runNowLocal")
                                      : t("codepuppy.auto.runNow")}
                                </button>
                                <button
                                  class="codepuppy-ext-sw"
                                  data-on={task.enabled ? "" : undefined}
                                  aria-label={task.enabled ? t("codepuppy.ext.enabled") : t("codepuppy.ext.disabled")}
                                  onClick={() => {
                                    void window.api.automations.toggle(task.id, !task.enabled).then((r) => {
                                      // [#994] 云端没停掉/没开起来:开关随 refresh 回到原状态,并说明原因(不再静默弹回)。
                                      if (!r.ok)
                                        pushToast({ kind: "error", title: t("codepuppy.auto.toggleFailed"), detail: r.code ? scheduleRefusalCopy(r.code, r.netLayer) : undefined })
                                      void refresh()
                                    })
                                  }}
                                />
                              </>
                            }
                          />
                        )
                      }}
                    </For>
                  </div>
                </Show>
              </Show>

              <Show when={view() === "edit"}>
                <Show when={parseNote()}>
                  <p class="codepuppy-auto-hint">
                    {parseNote()}
                    {/* A2:规则解析失败 → 用户显式点「用 AI 解析」(需先选项目;临时会话一次抽取即删) */}
                    <Show when={parseNote() === t("codepuppy.auto.parseFallback") && !editing()}>
                      {" "}
                      <button
                        class="codepuppy-ext-inline-cta"
                        disabled={llmBusy() || !fDir()}
                        title={fDir() ? undefined : t("codepuppy.auto.llmNeedsDir")}
                        onClick={() => {
                          if (llmBusy()) return
                          setLlmBusy(true)
                          void window.api.automations
                            .nlLlm(nlInput().trim(), fDir())
                            .then((r) => {
                              if (!r.ok) return setFErr(automationActionCopy(r.code) ?? t("codepuppy.auto.parseErrUnavailable"))
                              setFName(r.name)
                              setFPrompt(r.prompt)
                              setFForm(toForm(r.schedule))
                              setParseNote(t("codepuppy.auto.parsedLlm", { desc: describeSchedule(r.schedule) }))
                              setFErr("")
                            })
                            .finally(() => setLlmBusy(false))
                        }}
                      >
                        {llmBusy() ? t("codepuppy.auto.llmParsing") : t("codepuppy.auto.llmParse")}
                      </button>
                    </Show>
                  </p>
                </Show>
                <div class="codepuppy-auto-form">
                  <label class="codepuppy-auto-field">
                    <span>{t("codepuppy.auto.fName")}</span>
                    <input class="codepuppy-auto-input" value={fName()} onInput={(e) => setFName(e.currentTarget.value)} />
                  </label>

                  <div class="codepuppy-auto-field">
                    <span>{t("codepuppy.auto.fSchedule")}</span>
                    <div class="codepuppy-auto-seg">
                      <For each={["daily", "weekly", "monthly", "interval", "cron"] as FormKind[]}>
                        {(k) => (
                          <button data-on={fForm().kind === k ? "" : undefined} onClick={() => setFForm({ ...fForm(), kind: k })}>
                            {t(`codepuppy.auto.kind.${k}` as never)}
                          </button>
                        )}
                      </For>
                    </div>
                    <div class="codepuppy-auto-schedrow">
                      <Show when={fForm().kind === "weekly"}>
                        <div class="codepuppy-auto-dows">
                          <For each={[1, 2, 3, 4, 5, 6, 0]}>
                            {(d) => (
                              <button
                                data-on={fForm().dows.includes(d) ? "" : undefined}
                                onClick={() => {
                                  const cur = fForm().dows
                                  setFForm({ ...fForm(), dows: cur.includes(d) ? cur.filter((x) => x !== d) : [...cur, d] })
                                }}
                              >
                                {DOW_LABELS[d]}
                              </button>
                            )}
                          </For>
                        </div>
                      </Show>
                      <Show when={fForm().kind === "monthly"}>
                        <label class="codepuppy-auto-mini">
                          {t("codepuppy.auto.fDom")}
                          <input
                            class="codepuppy-auto-input"
                            type="number"
                            min="1"
                            max="31"
                            value={fForm().dom}
                            onInput={(e) => setFForm({ ...fForm(), dom: parseInt(e.currentTarget.value, 10) || 1 })}
                          />
                        </label>
                      </Show>
                      <Show when={["daily", "weekly", "monthly"].includes(fForm().kind)}>
                        <label class="codepuppy-auto-mini">
                          {t("codepuppy.auto.fTime")}
                          <input
                            class="codepuppy-auto-input"
                            type="time"
                            value={fForm().time}
                            onInput={(e) => setFForm({ ...fForm(), time: e.currentTarget.value })}
                          />
                        </label>
                      </Show>
                      <Show when={fForm().kind === "interval"}>
                        <label class="codepuppy-auto-mini">
                          {t("codepuppy.auto.fEvery")}
                          <input
                            class="codepuppy-auto-input"
                            type="number"
                            min={AUTOMATION_DEFAULTS.minIntervalMinutes}
                            value={fForm().everyMinutes}
                            onInput={(e) => setFForm({ ...fForm(), everyMinutes: parseInt(e.currentTarget.value, 10) || 0 })}
                          />
                          {t("codepuppy.auto.fMinutes")}
                        </label>
                      </Show>
                      <Show when={fForm().kind === "cron"}>
                        <input
                          class="codepuppy-auto-input codepuppy-mono"
                          placeholder="0 9 * * 1-5"
                          value={fForm().cronExpr}
                          onInput={(e) => setFForm({ ...fForm(), cronExpr: e.currentTarget.value })}
                        />
                      </Show>
                    </div>
                    <Show when={fForm().kind === "cron"}>
                      <p class="codepuppy-auto-preview">{t("codepuppy.auto.cronFormat")}</p>
                    </Show>
                    <p class="codepuppy-auto-preview">
                      {(() => {
                        const s = fromForm(fForm())
                        return "error" in s ? s.error : t("codepuppy.auto.schedPreview", { desc: describeSchedule(s) })
                      })()}
                    </p>
                  </div>

                  <label class="codepuppy-auto-field">
                    <span>{t("codepuppy.auto.fProject")}</span>
                    <div class="codepuppy-auto-dirrow">
                      <code class="codepuppy-auto-dir">{fDir() || t("codepuppy.auto.noDir")}</code>
                      <button class="codepuppy-ext-add" onClick={() => void pickDir()}>
                        {t("codepuppy.auto.pickDir")}
                      </button>
                    </div>
                  </label>

                  <label class="codepuppy-auto-field">
                    <span>{t("codepuppy.auto.fPrompt")}</span>
                    <textarea
                      class="codepuppy-auto-input codepuppy-auto-textarea"
                      value={fPrompt()}
                      onInput={(e) => setFPrompt(e.currentTarget.value)}
                    />
                  </label>

                  <div class="codepuppy-auto-field">
                    <span>{t("codepuppy.auto.fExecution")}</span>
                    <div class="codepuppy-auto-seg">
                      <button data-on={fExec() === "local" ? "" : undefined} onClick={() => setFExec("local")}>
                        {t("codepuppy.auto.execLocal")}
                      </button>
                      <button
                        data-on={fExec() === "cloud" ? "" : undefined}
                        disabled={!accountSignedIn()}
                        onClick={() => setFExec("cloud")}
                      >
                        {t("codepuppy.auto.execCloud")}
                      </button>
                    </div>
                    <Show when={!accountSignedIn()}>
                      <p class="codepuppy-auto-preview" data-codepuppy-auto-cloud-locked>
                        {t("codepuppy.auto.cloudNeedsLogin")} ·{" "}
                        <button class="codepuppy-ext-inline-cta" onClick={() => void window.api.auth.start()}>
                          {t("codepuppy.auth.signIn")}
                        </button>
                      </p>
                    </Show>
                  </div>

                  {/* A3 / [#1592 AC3]:云端只带名称、周期与执行内容 —— 权限、单次最长、通知它都不看,选云端时
                      收起这三项,换成四行运行条件(数据边界 ADR-021,强制展示);切回本机时原值仍在信号里。 */}
                  <Show when={fExec() === "cloud"}>
                    <div class="codepuppy-auto-cloud-note" data-codepuppy-auto-cloud-note>
                      <b>{t("codepuppy.auto.cloudRunTitle")}</b>
                      <span>{t("codepuppy.auto.cloudRunOffline")}</span>
                      <span>{t("codepuppy.auto.cloudRunData")}</span>
                      <span>{t("codepuppy.auto.cloudRunResults")}</span>
                      <span>{t("codepuppy.auto.cloudRunLimit")}</span>
                    </div>
                  </Show>
                  <Show when={fExec() === "local"}>
                    <div class="codepuppy-auto-inline" data-codepuppy-auto-local-fields>
                      <div class="codepuppy-auto-field">
                        <span>{t("codepuppy.auto.fPermission")}</span>
                        <div class="codepuppy-auto-seg">
                          <button data-on={fProfile() === "readonly" ? "" : undefined} onClick={() => setProfile("readonly")}>
                            {t("codepuppy.auto.permReadonly")}
                          </button>
                          <button data-on={fProfile() === "standard" ? "" : undefined} onClick={() => setProfile("standard")}>
                            {t("codepuppy.auto.permStandard")}
                          </button>
                        </div>
                        <p class="codepuppy-auto-preview">
                          {fProfile() === "standard" ? t("codepuppy.auto.permStandardNote") : t("codepuppy.auto.permNote")}
                        </p>
                      </div>
                      <label class="codepuppy-auto-mini">
                        {t("codepuppy.auto.fMaxMin")}
                        <input
                          class="codepuppy-auto-input"
                          type="number"
                          min="1"
                          max="120"
                          value={fMaxMin()}
                          onInput={(e) => setFMaxMin(parseInt(e.currentTarget.value, 10) || AUTOMATION_DEFAULTS.maxDurationMin)}
                        />
                        {t("codepuppy.auto.fMinutes")}
                      </label>
                      <label class="codepuppy-auto-check">
                        <input type="checkbox" checked={fNotify()} onChange={(e) => setFNotify(e.currentTarget.checked)} />
                        {t("codepuppy.auto.fNotify")}
                      </label>
                    </div>
                  </Show>

                  <Show when={standardConfirmOpen()}>
                    <div class="codepuppy-auto-confirm" role="alertdialog" data-codepuppy-auto-standard-confirm>
                      <span>{t("codepuppy.auto.standardConfirm")}</span>
                      <button
                        class="codepuppy-ext-add"
                        data-variant="primary"
                        onClick={() => {
                          setStandardAcked(true)
                          setStandardConfirmOpen(false)
                          void save()
                        }}
                      >
                        {t("codepuppy.auto.standardConfirmOk")}
                      </button>
                      <button class="codepuppy-ext-add" onClick={() => setProfile("readonly")}>
                        {t("codepuppy.auto.standardConfirmRevert")}
                      </button>
                    </div>
                  </Show>

                  {/* `#1965`:选云端时额度与时长的说明在上面四行运行条件里,这里不再说本机那句。 */}
                  <Show when={authState().status === "logged-in" && authState().mode === "platform" && fExec() === "local"}>
                    <p class="codepuppy-auto-hint" data-codepuppy-auto-cost="local">
                      {t("codepuppy.auto.platformCost")}
                    </p>
                  </Show>
                  <Show when={fErr()}>
                    <p class="codepuppy-auto-err">{fErr()}</p>
                  </Show>
                  <div class="codepuppy-auto-actions">
                    <button class="codepuppy-ext-add" data-variant="primary" disabled={saving()} onClick={() => void save()}>
                      {saving() ? t("codepuppy.auto.saving") : t("codepuppy.auto.save")}
                    </button>
                    <button class="codepuppy-ext-add" onClick={backToList}>
                      {t("codepuppy.ext.cancel")}
                    </button>
                    <Show when={editing()}>
                      <button class="codepuppy-ext-add" data-variant="danger" onClick={() => void remove(editing()!.id)}>
                        {t("codepuppy.auto.delete")}
                      </button>
                    </Show>
                  </div>
                </div>

                {/* 运行历史(编辑既有任务时;A1.7:时间/结果/摘要 + 回跳会话 + run 产物) */}
                <Show when={editing() && (editing()!.history?.length ?? 0) > 0}>
                  <div class="codepuppy-auto-hist">
                    <h3>{t("codepuppy.auto.history")}</h3>
                    <For each={editing()!.history}>
                      {(rec) => {
                        const dot = statusDot(rec)
                        const d = new Date(rec.at)
                        return (
                          <div class="codepuppy-auto-hist-row">
                            <span class="codepuppy-auto-dot" data-st={dot.cls} />
                            <span class="codepuppy-auto-hist-t">
                              {d.getMonth() + 1}/{d.getDate()} {pad(d.getHours())}:{pad(d.getMinutes())}
                            </span>
                            <span class="codepuppy-auto-hist-s">{dot.label}</span>
                            <span class="codepuppy-auto-hist-sum" title={rec.summary}>
                              {rec.summary ?? ""}
                            </span>
                            <Show when={rec.target?.kind === "local-session"}>
                              <button class="codepuppy-ext-link" onClick={() => openSession(editing()!, rec)}>
                                {t("codepuppy.auto.openSession")}
                              </button>
                            </Show>
                            <Show when={rec.target?.kind === "cloud-job" ? rec.target : undefined}>
                              {(job) => (
                                <Button
                                  size="xs"
                                  variant="ghost"
                                  onClick={() =>
                                    setJobResult({
                                      directory: editing()!.target.projectDir,
                                      jobId: job().jobId,
                                      title: `${editing()!.name} · ${d.getMonth() + 1}/${d.getDate()} ${pad(d.getHours())}:${pad(d.getMinutes())}`,
                                    })
                                  }
                                >
                                  {t("codepuppy.auto.viewResult")}
                                </Button>
                              )}
                            </Show>
                            <Show when={rec.runDir}>
                              <button class="codepuppy-ext-link" onClick={() => void window.api.openPath(rec.runDir!)}>
                                {t("codepuppy.auto.openRun")}
                              </button>
                            </Show>
                          </div>
                        )
                      }}
                    </For>
                  </div>
                </Show>
              </Show>
            </div>
          </div>
        </div>
        <Show when={jobResult()} keyed>
          {(result) => (
            <CloudJobResultSheet
              open={true}
              onOpenChange={(next) => {
                if (!next) setJobResult(undefined)
              }}
              directory={result.directory}
              jobId={result.jobId}
              title={result.title}
            />
          )}
        </Show>
      </>
    </Show>
  )
}
