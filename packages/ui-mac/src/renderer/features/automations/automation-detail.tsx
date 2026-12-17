// 任务详情(#shell-automations「任务详情」帧):页头 = 任务名 + 运行状态 + 一行「周期 · 位置 · 项目」,右侧启用开关、
// 立即运行 / 停止本次、更多(删除);下面三个关键数字;页签 运行记录 / 任务内容 / 设置。设置与任务内容逐行自动保存,
// 行尾显示保存中 / 已保存 / 没保存成功(带重试)。
import { createEffect, createMemo, createSignal, on, onCleanup, Show } from "solid-js"
import { automationRunBlockCopy, type AutomationEdit, type AutomationRunRecord } from "../../../shared/automation-types"
import type { AuthState } from "../../../preload/types"
import { subscribeAuthState } from "../../auth-recovery"
import { recordWorkspaceOpen } from "../../codepuppy-ui/workspace-writable"
import { automationList, refreshAutomations, taskPaused, type ListedTask } from "../../automations/automation-list"
import { automationRunOpener, automationSessionReader } from "../../automations/automation-state"
import { requestPreview } from "../preview"
import { fmtWhen } from "../../automations/automation-when"
import { automationActionCopy, scheduleRefusalCopy } from "../../automations/schedule-refusal-copy"
import { cloudDisabledReasonCopy } from "../../automations/cloud-disabled-reason-copy"
import { CloudJobResultSheet } from "../../automations/cloud-job-result"
import {
  Button,
  DataTable,
  DropdownMenu,
  EntityDetailHeader,
  Icon,
  IconButton,
  Input,
  InlineNotice,
  KeyValueCard,
  Select,
  SettingGroup,
  SettingRow,
  StatusIndicator,
  Switch,
  Tabs,
  Textarea,
  Tooltip,
  toast,
  type DataColumn,
  type MenuEntry,
  type SaveStatus,
} from "../../design-system"
import { t } from "../../i18n"
import { clockText, durationOptions, durationText, planFromSchedule, runStats, runStatus, scheduleFromPlan, scheduleText, startedText } from "./automation-plan"
import { PlanRows, projectName, type PlanDraft, type RowState } from "./automation-plan-rows"
import { AutomationRunSheet, needsRecheck } from "./automation-run-sheet"
import { openableRunSession, runDirectory, runFolderTarget } from "./run-result"

type DetailTab = "runs" | "content" | "settings"
type RowKey = "time" | "execution" | "project" | "notify" | "duration" | "name" | "prompt"

/** 运行表默认列出的条数;更早的点「查看全部」。 */
const RECENT = 10
const SAVED_HINT_MS = 1500

const draftOf = (task: ListedTask): PlanDraft => ({
  plan: planFromSchedule(task.schedule),
  execution: task.execution === "cloud" ? "cloud" : "local",
  projectDir: task.target.projectDir,
  notify: task.notify.system,
})

/** 一次运行在「结果」一栏写什么:成功写回复首行;失败只写认得出的原因(停在哪一步、已知原因码;原始报错只进日志)。 */
function resultText(record: AutomationRunRecord): string {
  switch (record.status) {
    case "ok":
      return record.summary?.trim() || "已完成"
    case "timeout":
      return "超过了单次最长运行时间"
    case "stopped":
      return "你停止了这次运行"
    case "skipped-overlap":
      return "上一次还没跑完，这次跳过了"
    case "skipped-cap":
      return "今天的运行次数到上限了，这次跳过了"
    case "unconfirmed":
      return "结果待确认"
    default:
      if (record.blocked) return automationRunBlockCopy(record.blocked)
      return automationActionCopy(record.reasonCode) ?? "没能完成"
  }
}

type RunRow = { key: string; index: number; started: string; status: string; duration: string; result: string; act: string }

/** 运行表下面的计数(BR-04,样张 #runs):已结束、待确认、已跳过、运行中各按自己的口径写。 */
function countsText(stats: { runs: number; unconfirmed: number; skipped: number }, running: number): string {
  const parts = [`已结束 ${stats.runs} 次`]
  if (stats.unconfirmed > 0) parts.push(`待确认 ${stats.unconfirmed} 次`)
  if (stats.skipped > 0) parts.push(`已跳过 ${stats.skipped} 次`)
  if (running > 0) parts.push(`运行中 ${running} 次`)
  return parts.join("，")
}

export function AutomationDetail(props: { task: ListedTask; onDeleted: () => void }) {
  const task = () => props.task
  const [auth, setAuth] = createSignal<AuthState>({ status: "logged-out", mode: "byok" })
  onCleanup(subscribeAuthState(setAuth))
  const signedIn = () => auth().status === "logged-in"
  const platformMode = () => signedIn() && auth().mode === "platform"
  const paused = () => taskPaused(task(), automationList.pausedAll())
  const cloud = () => task().execution === "cloud"

  // 有一次运行在跑时每秒走一次表(页头与运行表里的已用时)。
  const [now, setNow] = createSignal(Date.now())
  createEffect(() => {
    if (!task().running) return
    setNow(Date.now())
    const timer = setInterval(() => setNow(Date.now()), 1000)
    onCleanup(() => clearInterval(timer))
  })
  const elapsed = () => clockText(now() - (task().runningSince ?? now()))

  const [tab, setTab] = createSignal<DetailTab>("runs")
  const [jobResult, setJobResult] = createSignal<{ jobId: string; title: string }>()
  const [showAll, setShowAll] = createSignal(false)

  // ── 启用、立即运行 / 停止本次、删除:按钮原地转圈,结果回来才定;没做成说原因 ─────────────────────────
  const [toggling, setToggling] = createSignal(false)
  const toggle = async (enabled: boolean) => {
    setToggling(true)
    try {
      const result = await window.api.automations.toggle(task().id, enabled)
      if (!result.ok) toast.error(t("codepuppy.auto.toggleFailed"), result.code ? scheduleRefusalCopy(result.code, result.netLayer) : undefined)
    } catch {
      toast.error(t("codepuppy.auto.toggleFailed"), "请再试一次。")
    } finally {
      setToggling(false)
      void refreshAutomations()
    }
  }

  const [starting, setStarting] = createSignal(false)
  const runNow = () => {
    if (starting()) return
    setStarting(true)
    void window.api.automations
      .runNow(task().id)
      .then((result) => {
        if (!result.ok) toast.error(automationActionCopy(result.code) ?? t("codepuppy.auto.runNowFailed"))
      })
      .catch(() => toast.error(t("codepuppy.auto.runNowFailed")))
      .finally(() => {
        setStarting(false)
        void refreshAutomations()
      })
  }

  const [stopping, setStopping] = createSignal(false)
  /** 停止已发出、等原运行确认结束(调度器发布的过程状态,或本页刚点过停止)。 */
  const stopPending = () => stopping() || task().activeRun?.progress.status === "stopping"
  const stop = async () => {
    setStopping(true)
    try {
      // 已经自己跑完的(not-running)不用说什么:清单刷新后这里就换回「立即运行」。
      const runId = task().activeRun?.runId
      if (runId) await window.api.automations.stop(task().id, runId)
    } catch {
      toast.error(t("codepuppy.auto.stopFailed"), "请再试一次。")
    } finally {
      setStopping(false)
      void refreshAutomations()
    }
  }

  const remove = async () => {
    try {
      const result = await window.api.automations.remove(task().id)
      // 云端没删掉时说明原因;那条任务留在左栏、照常按时跑。
      if (!result.ok) return void toast.error(t("codepuppy.auto.removeFailed"), result.code ? scheduleRefusalCopy(result.code, result.netLayer) : undefined)
    } catch {
      return void toast.error(t("codepuppy.auto.removeFailed"), "请再试一次。")
    } finally {
      void refreshAutomations()
    }
    props.onDeleted()
  }

  // ── 设置与任务内容:逐行自动保存 ─────────────────────────────────────────────────────────────
  // 草稿只盖住正在改的那几行;保存成功后清单刷新,草稿随之回到磁盘上的值。没保存成功的行留着用户的选择与原因,可重试。
  // 每行只把自己的改动交给 main,由它叠到写盘这一刻的那条任务上:前一行还在等平台时改下一行,不会把前一行改回去。
  const [draft, setDraft] = createSignal<PlanDraft>(draftOf(task()))
  const [maxMin, setMaxMin] = createSignal(task().budget.maxDurationMin)
  const [name, setName] = createSignal(task().name)
  const [prompt, setPrompt] = createSignal(task().prompt)
  const [rows, setRows] = createSignal<Partial<Record<RowKey, { status: SaveStatus; error?: string; retry?: () => void }>>>({})
  // 磁盘上的值变了(这里保存成功、或别处改了)⇒ 对应的行跟上;只是清单刷新(运行写回)不动用户正在改的字。
  createEffect(
    on(
      () => JSON.stringify(draftOf(task())),
      () => setDraft(draftOf(task())),
      { defer: true },
    ),
  )
  createEffect(on(() => task().budget.maxDurationMin, setMaxMin, { defer: true }))
  createEffect(on(() => task().name, setName, { defer: true }))
  createEffect(on(() => task().prompt, setPrompt, { defer: true }))

  const setRow = (key: RowKey, value: { status: SaveStatus; error?: string; retry?: () => void } | undefined) => setRows((all) => ({ ...all, [key]: value }))

  const save = async (key: RowKey, edit: AutomationEdit) => {
    setRow(key, { status: "saving" })
    const attempt = () => void save(key, edit)
    try {
      const result = await window.api.automations.edit(task().id, edit)
      // 拒绝带结构码 `code`,换成人话;main 的 reason 是日志串,永不上屏。
      if (!result.ok) return setRow(key, { status: "error", error: result.code ? scheduleRefusalCopy(result.code, result.netLayer) : t("codepuppy.auto.saveFailed"), retry: attempt })
      await refreshAutomations()
      setRow(key, { status: "saved" })
      setTimeout(() => {
        if (rows()[key]?.status === "saved") setRow(key, undefined)
      }, SAVED_HINT_MS)
    } catch {
      setRow(key, { status: "error", error: t("codepuppy.auto.saveFailed"), retry: attempt })
    }
  }

  /** 这一行改了什么(只带这一行的字段)。 */
  const editOf = (patch: Partial<PlanDraft>): AutomationEdit => ({
    ...(patch.plan ? { schedule: scheduleFromPlan(patch.plan) } : {}),
    ...(patch.execution ? { execution: patch.execution } : {}),
    ...(patch.projectDir !== undefined ? { projectDir: patch.projectDir } : {}),
    ...(patch.notify !== undefined ? { notify: patch.notify } : {}),
  })

  const changePlan = (patch: Partial<PlanDraft>, key: RowKey) => {
    setDraft({ ...draft(), ...patch })
    void save(key, editOf(patch))
  }

  const pickProject = async () => {
    const picked = await window.api.openDirectoryPicker({ title: t("codepuppy.auto.pickProject") })
    const dir = Array.isArray(picked) ? picked[0] : picked
    if (dir) changePlan({ projectDir: dir }, "project")
  }

  const rowState = (key: RowKey): RowState | undefined => {
    const row = rows()[key]
    return row ? { status: row.status, error: row.error, onRetry: row.retry } : undefined
  }

  const commitName = (value: string) => {
    const next = value.trim()
    if (!next) return setRow("name", { status: "error", error: t("codepuppy.auto.errName") })
    if (next !== task().name) void save("name", { name: next })
  }
  const commitPrompt = (value: string) => {
    const next = value.trim()
    if (!next) return setRow("prompt", { status: "error", error: t("codepuppy.auto.errPrompt") })
    if (next !== task().prompt) void save("prompt", { prompt: next })
  }

  // ── 打开一次运行的结果 ────────────────────────────────────────────────────────────────────
  // `directory`:这次运行的落点(见 resolveRunDirectory),不是任务现在的项目。`relPath`:同次文件 —— 一次性预览请求绑定原会话,
  // 原会话右栏取走后在唯一预览位打开(DESIGN-desktop-execution-feedback §4.2 第 2 条)。
  const openSession = async (record: AutomationRunRecord, directory: string, relPath?: string) => {
    // 只有可交互的本机运行会话可打开:原输入还没唤起、或停止后还要撤回的不给入口;旧记录(没有 target)不推断。
    const sessionID = openableRunSession(record)
    if (!sessionID) return
    // 引擎地址在点击那一刻取:后台自动化引擎每次启动换端口。取不到 ⇒ 如实说,不挑一个服务器瞎跳。
    const connection = await window.api.automations.connection().catch(() => undefined)
    const key = connection?.serverKey
    const open = automationRunOpener()
    if (!key || !open) return void toast.error(t("codepuppy.home.engineUnavailable"))
    await recordWorkspaceOpen(key, directory)
    if (relPath) requestPreview({ directory, target: { kind: "WorkspaceFile", relPath }, session: { serverKey: key, sessionID } })
    open({ serverKey: key, url: connection!.url }, sessionID)
  }

  /** 这次运行的落点:记录里的关联;旧记录问原会话自己所在的目录(任务后来改了项目不改历史落点)。读不到 ⇒ undefined。 */
  const resolveRunDirectory = async (record: AutomationRunRecord) => {
    const reader = automationSessionReader()
    if (record.association?.directory || !reader) return record.association?.directory
    const connection = await window.api.automations.connection().catch(() => undefined)
    return connection ? runDirectory(record, (sessionID) => reader.directory(connection, sessionID)).catch(() => undefined) : undefined
  }
  /** 打开这次运行的原会话(带同次文件时一并预览);落点由抽屉给,没有就现场定位,定位不到就说明、不打开。 */
  const openRun = async (record: AutomationRunRecord, relPath?: string, known?: string) => {
    const directory = known ?? (await resolveRunDirectory(record))
    if (!directory) return void toast.error("读不到这次运行所在的项目，没有打开。")
    await openSession(record, directory, relPath)
  }
  /**
   * 运行目录:只在它正是原项目里这次运行的目录时,交给 main 守卫复验后在访达里显示;复验不过就说明。
   * 定位不到原目录(待确认、暂存的记录不带关联)时拿任务的项目当候选根 —— 只有它与调度器写下的 runDir 逐字对上才算,
   * 项目改过就对不上、如实说明,不会打开别处。
   */
  const openRunFolder = async (record: AutomationRunRecord) => {
    const located = record.target?.kind === "cloud-job" ? undefined : await resolveRunDirectory(record)
    const target = runFolderTarget(record, located) ?? runFolderTarget(record, task().target.projectDir)
    const result = target ? await window.api.workspaceFile.reveal(target.directory, target.relPath).catch(() => undefined) : undefined
    if (!result?.ok) toast.error("这次运行的目录已不在原处或无法访问，没有打开。")
  }

  // ── 结果抽屉:哪一次的结果开着(runId,旧记录用触发时刻;正在跑的那一次用 "running")─────────────────
  const [sheetKey, setSheetKey] = createSignal<string>()
  const recordKey = (record: AutomationRunRecord) => record.runId ?? record.at
  const recheckRun = async (record: AutomationRunRecord) => {
    if (!record.runId) return undefined
    try {
      const result = await window.api.automations.recheck(task().id, record.runId)
      return result.ok ? result.record : undefined
    } catch {
      return undefined
    } finally {
      void refreshAutomations()
    }
  }

  // 正在跑的那一次在结算前已有一条同 runId 的记录:运行行代表它,历史里不重复列出。
  const history = () => (task().history ?? []).filter((record) => !task().running || !record.runId || record.runId !== task().activeRun?.runId)
  const stats = createMemo(() => runStats(history()))
  const runningCount = () => (task().running ? 1 : 0)
  const runningLabel = () => (stopPending() ? "正在停止" : "运行中")
  const runRows = createMemo<RunRow[]>(() => {
    const listed = showAll() ? history() : history().slice(0, RECENT)
    const rows = listed.map((record, index) => ({
      key: `${record.at}-${index}`,
      index,
      started: record.at,
      status: runStatus(record).label,
      duration: typeof record.durationMs === "number" ? clockText(record.durationMs) : "",
      result: resultText(record),
      act: "",
    }))
    const since = task().running ? task().runningSince : undefined
    return since ? [{ key: "running", index: -1, started: new Date(since).toISOString(), status: runningLabel(), duration: "", result: stopPending() ? "正在停止，等待原运行确认结束" : "正在运行", act: "" }, ...rows] : rows
  })
  const recordOf = (row: RunRow) => (row.index < 0 ? undefined : history()[row.index])
  /** 「查看结果」:云端运行打开云作业结果;本机运行(含正在跑的那一次)打开结果抽屉。 */
  const viewResult = (row: RunRow) => {
    const record = recordOf(row)
    if (record?.target?.kind === "cloud-job") return setJobResult({ jobId: record.target.jobId, title: `${task().name} · ${startedText(record.at, now())}` })
    // 正在跑的那一次按 runId 开:结算后同一 runId 的记录接上,抽屉不关、直接显示结局。
    setSheetKey(record ? recordKey(record) : (task().activeRun?.runId ?? "running"))
  }
  const rowMenu = (row: RunRow): MenuEntry[] => {
    const record = recordOf(row)
    if (!record) return stopPending() ? [] : [{ label: t("codepuppy.auto.stopRun"), icon: "square", danger: true, onSelect: () => void stop() }]
    const entries: MenuEntry[] = []
    if (needsRecheck(record)) entries.push({ label: "重新查看", icon: "refresh", onSelect: () => setSheetKey(recordKey(record)) })
    if (openableRunSession(record)) entries.push({ label: t("codepuppy.auto.openSession"), icon: "arrow-up-right", onSelect: () => void openRun(record) })
    if (record.runDir) entries.push({ label: "在访达中显示", icon: "folder-open", onSelect: () => void openRunFolder(record) })
    if (entries.length) entries.push({ kind: "separator" })
    entries.push({ label: "重新运行", icon: "play", ...(task().running ? { disabledReason: { message: "这条任务正在运行" } } : {}), onSelect: runNow })
    return entries
  }

  const columns: DataColumn<RunRow>[] = [
    { key: "started", label: "开始时间", render: (row) => <span class="num">{startedText(row.started, now())}</span> },
    {
      key: "status",
      label: "状态",
      render: (row) => {
        const record = recordOf(row)
        return record ? <StatusIndicator {...runStatus(record)} /> : <StatusIndicator status="running" label={runningLabel()} />
      },
    },
    { key: "duration", label: "用时", align: "right", render: (row) => <span class="num">{row.index < 0 ? elapsed() : row.duration}</span> },
    { key: "result", label: "结果", render: (row) => <span class={["cp-auto-run-summary", recordOf(row) ? "" : "dim"].filter(Boolean).join(" ")}>{row.result}</span> },
    {
      key: "act",
      label: "操作",
      align: "right",
      render: (row) => (
        <span class="cp-auto-row-acts">
          <Button size="xs" variant="ghost" data-automation-view-result={row.key} onClick={() => viewResult(row)}>
            {t("codepuppy.auto.viewResult")}
          </Button>
          <Show when={rowMenu(row).length > 0}>
            <DropdownMenu label={`更多操作 ${startedText(row.started, now())}`} triggerClass="ui-iconbtn sm" trigger={<Icon name="more" size={14} />} entries={rowMenu(row)} />
          </Show>
        </span>
      ),
    },
  ]

  /** 抽屉开着的是不是正在跑的那一次(没有 runId 的旧运行用 "running")。 */
  const sheetActive = () => {
    const key = sheetKey()
    return task().running && (key === "running" || (key !== undefined && key === task().activeRun?.runId))
  }
  /** 结果抽屉里那一次:按 runId(旧记录按触发时刻)取记录;正在跑、还没有记录时按开始时刻拼一条。 */
  const sheetRecord = () => {
    const key = sheetKey()
    if (!key) return undefined
    const own = key === "running" ? undefined : (task().history ?? []).find((record) => recordKey(record) === key)
    if (own) return own
    if (!sheetActive()) return undefined
    const runId = task().activeRun?.runId
    return { at: new Date(task().runningSince ?? now()).toISOString(), status: "unconfirmed" as const, ...(runId ? { runId } : {}) }
  }

  const runButton = () => (
    <Show
      when={task().running}
      fallback={
        <Tooltip content={cloud() ? t("codepuppy.auto.runNowLocalHint") : t("codepuppy.auto.runNowHint")}>
          <Button size="sm" variant="secondary" icon="play" loading={starting()} data-automation-run-now={task().id} onClick={runNow}>
            {cloud() ? t("codepuppy.auto.runNowLocal") : t("codepuppy.auto.runNow")}
          </Button>
        </Tooltip>
      }
    >
      <Button size="sm" variant="secondary" icon="square" loading={stopPending()} disabled={stopPending()} data-automation-stop={task().id} onClick={() => void stop()}>
        {stopPending() ? "正在停止" : t("codepuppy.auto.stopRun")}
      </Button>
    </Show>
  )

  return (
    <div class="page ui-scroll-y">
      <div class="page-in fluid" data-automation-detail={task().id}>
        <EntityDetailHeader
          title={task().name}
          lead={
            <span class="ui-logo lg quiet">
              <Icon name={cloud() ? "cloud" : "clock"} size={20} />
            </span>
          }
          badge={
            <Show when={task().running} fallback={paused() ? <StatusIndicator status="idle" variant="pill" label="已暂停" /> : undefined}>
              <StatusIndicator status="running" variant="pill" label={stopPending() ? "正在停止" : `运行中 ${elapsed()}`} />
            </Show>
          }
          meta={
            <>
              <span>
                <Icon name="clock" size={12} /> {scheduleText(task().schedule)}
              </span>
              <span>
                <Icon name={cloud() ? "cloud" : "monitor"} size={12} /> {cloud() ? t("codepuppy.auto.execCloud") : t("codepuppy.auto.execLocal")}
              </span>
              <span>
                <Icon name="folder" size={12} /> {projectName(task().target.projectDir)}
              </span>
            </>
          }
          actions={
            <>
              <Switch ariaLabel="启用" checked={task().enabled} pending={toggling()} disabled={toggling()} onChange={(next) => void toggle(next)} />
              {runButton()}
              <DropdownMenu
                label="更多"
                triggerClass="ui-iconbtn bordered"
                trigger={<Icon name="more" />}
                entries={[{ label: t("codepuppy.auto.delete"), icon: "trash", danger: true, onSelect: () => void remove() }]}
              />
            </>
          }
        />
        <Show when={cloud() ? task().cloudDisabledReason : undefined}>
          {(reason) => (
            <div class="cp-auto-notice" data-automation-cloud-disabled>
              <InlineNotice tone="warning">{cloudDisabledReasonCopy(reason())}</InlineNotice>
            </div>
          )}
        </Show>
        <div class="cp-auto-kv">
          <KeyValueCard
            items={[
              { label: "下次运行", value: paused() ? "已暂停" : fmtWhen(task().nextFireAt, now()) },
              {
                label: "已结束成功",
                value: (
                  <span class="cp-auto-kv-v">
                    <span class="num">{stats().runs > 0 ? `${stats().ok} / ${stats().runs}` : history().length > 0 || task().running ? "尚无已结束记录" : "还没运行过"}</span>
                    <Show when={history().length > 0}>
                      <small class="faint">含停止，不含跳过与待确认</small>
                    </Show>
                  </span>
                ),
              },
              {
                label: "成功平均用时",
                value: (
                  <span class="cp-auto-kv-v">
                    <span class="num">{stats().averageMs === null ? "—" : durationText(stats().averageMs!)}</span>
                    <Show when={history().length > 0}>
                      <small class="faint">仅计有记录的已完成</small>
                    </Show>
                  </span>
                ),
              },
            ]}
          />
        </div>
        <Tabs
          label="任务详情"
          class="cp-auto-tabs"
          value={tab()}
          onChange={setTab}
          items={[
            {
              value: "runs",
              label: "运行记录",
              content: () => (
                <div class="cp-auto-runs">
                <DataTable
                  label="运行记录"
                  columns={columns}
                  rows={runRows()}
                  rowKey={(row) => row.key}
                  footer={
                    <Show when={history().length > 0 || task().running} fallback={<span>还没运行过</span>}>
                      <span class="num" data-automation-counts>
                        {countsText(stats(), runningCount())}
                        {showAll() || history().length <= RECENT ? "" : `（列出最近 ${RECENT} 次）`}
                      </span>
                      <Show when={!showAll() && history().length > RECENT}>
                        <span class="acts">
                          <Button size="xs" variant="ghost" onClick={() => setShowAll(true)}>
                            查看全部
                          </Button>
                        </span>
                      </Show>
                    </Show>
                  }
                />
                </div>
              ),
            },
            {
              value: "content",
              label: "任务内容",
              content: () => (
                <div class="cp-auto-content" data-automation-content>
                  <Input label={t("codepuppy.auto.fName")} value={name()} onChange={setName} onCommit={commitName} error={rows().name?.status === "error" ? rows().name?.error : undefined} />
                  <Textarea label="要做的事" value={prompt()} onChange={setPrompt} onCommit={commitPrompt} rows={5} error={rows().prompt?.status === "error" ? rows().prompt?.error : undefined} />
                  <span class="cp-auto-content-save faint" aria-live="polite">
                    {rows().name?.status === "saving" || rows().prompt?.status === "saving" ? "正在保存" : rows().name?.status === "saved" || rows().prompt?.status === "saved" ? "已保存" : ""}
                  </span>
                </div>
              ),
            },
            {
              value: "settings",
              label: "设置",
              content: () => (
                <>
                  <SettingGroup>
                    <PlanRows
                      draft={draft()}
                      onChange={changePlan}
                      onPickProject={() => void pickProject()}
                      signedIn={signedIn()}
                      platformMode={platformMode()}
                      onSignIn={() => void window.api.auth.start()}
                      row={rowState}
                    />
                    <Show when={draft().execution === "local"}>
                      <SettingRow
                        title={t("codepuppy.auto.fMaxMin")}
                        {...(rowState("duration") ?? {})}
                        control={
                          <Select
                            size="sm"
                            hideLabel
                            label={t("codepuppy.auto.fMaxMin")}
                            value={String(maxMin())}
                            options={durationOptions(maxMin())}
                            onChange={(value) => {
                              const minutes = Number(value)
                              if (minutes === maxMin()) return
                              setMaxMin(minutes)
                              void save("duration", { maxDurationMin: minutes })
                            }}
                          />
                        }
                      />
                    </Show>
                  </SettingGroup>
                </>
              ),
            },
          ]}
        />
        <Show when={sheetRecord()}>
          {(record) => (
            <AutomationRunSheet
              taskName={task().name}
              record={record()}
              active={sheetActive() ? { stopping: stopPending(), elapsed: elapsed() } : undefined}
              started={startedText(record().at, now())}
              failureText={resultText(record())}
              rerunBusy={starting()}
              rerunBlocked={task().running}
              actions={{
                recheck: recheckRun,
                rerun: runNow,
                stop: () => void stop(),
                openSession: (target, directory) => void openRun(target, undefined, directory),
                openFile: (target, relPath, directory) => void openRun(target, relPath, directory),
                openRunDir: (target) => void openRunFolder(target),
              }}
              onClose={() => setSheetKey(undefined)}
            />
          )}
        </Show>
        <Show when={jobResult()} keyed>
          {(result) => (
            <CloudJobResultSheet
              open={true}
              onOpenChange={(next) => {
                if (!next) setJobResult(undefined)
              }}
              directory={task().target.projectDir}
              jobId={result.jobId}
              title={result.title}
            />
          )}
        </Show>
      </div>
    </div>
  )
}
