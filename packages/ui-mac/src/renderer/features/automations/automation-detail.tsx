// 任务详情(#shell-automations「任务详情」帧):页头 = 任务名 + 运行状态 + 一行「周期 · 位置 · 项目 · 权限」,右侧启用开关、
// 立即运行 / 停止本次、更多(删除);下面三个关键数字;页签 运行记录 / 任务内容 / 设置。设置与任务内容逐行自动保存,
// 行尾显示保存中 / 已保存 / 没保存成功(带重试)。
import { createEffect, createMemo, createSignal, on, onCleanup, Show, untrack } from "solid-js"
import { AUTOMATION_DEFAULTS, automationRunBlockCopy, type AutomationEdit, type AutomationRunRecord } from "../../../shared/automation-types"
import type { AuthState } from "../../../preload/types"
import { subscribeAuthState } from "../../auth-recovery"
import { recordWorkspaceOpen } from "../../codepuppy-ui/workspace-writable"
import { automationList, refreshAutomations, taskPaused, type ListedTask } from "../../automations/automation-list"
import { automationRunOpener } from "../../automations/automation-state"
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
  type SaveStatus,
} from "../../design-system"
import { t } from "../../i18n"
import { clockText, durationOptions, durationText, planFromSchedule, runStats, runStatus, scheduleFromPlan, scheduleText, startedText } from "./automation-plan"
import { PlanRows, projectName, StandardConfirm, type PlanDraft, type RowState } from "./automation-plan-rows"

type DetailTab = "runs" | "content" | "settings"
type RowKey = "time" | "execution" | "project" | "permission" | "notify" | "duration" | "name" | "prompt"

/** 运行表默认列出的条数;更早的点「查看全部」。 */
const RECENT = 10
const SAVED_HINT_MS = 1500

const draftOf = (task: ListedTask): PlanDraft => ({
  plan: planFromSchedule(task.schedule),
  execution: task.execution === "cloud" ? "cloud" : "local",
  projectDir: task.target.projectDir,
  permission: task.permissionProfile === "standard" ? "standard" : "readonly",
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
    default:
      if (record.blocked) return automationRunBlockCopy(record.blocked)
      return automationActionCopy(record.reasonCode) ?? "没能完成"
  }
}

type RunRow = { key: string; index: number; started: string; status: string; duration: string; result: string; act: string }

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
  const stop = async () => {
    setStopping(true)
    try {
      // 已经自己跑完的(not-running)不用说什么:清单刷新后这里就换回「立即运行」。
      await window.api.automations.stop(task().id)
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
  // 每行只把自己的改动交给 main,由它叠到写盘这一刻的那条任务上:前一行还在等平台时改下一行,不会把前一行改回去;
  // 改成「自动」还没确认时,别的行保存也不会把它带进去。
  const [draft, setDraft] = createSignal<PlanDraft>(draftOf(task()))
  const [maxMin, setMaxMin] = createSignal(task().budget.maxDurationMin)
  const [name, setName] = createSignal(task().name)
  const [prompt, setPrompt] = createSignal(task().prompt)
  const [rows, setRows] = createSignal<Partial<Record<RowKey, { status: SaveStatus; error?: string; retry?: () => void }>>>({})
  const [confirming, setConfirming] = createSignal(false)
  // 磁盘上的值变了(这里保存成功、或别处改了)⇒ 对应的行跟上;只是清单刷新(运行写回)不动用户正在改的字。
  // 「自动」还在等确认时,权限一行仍显示用户刚选的「自动」。
  createEffect(
    on(
      () => JSON.stringify(draftOf(task())),
      () => setDraft({ ...draftOf(task()), ...(untrack(confirming) ? { permission: "standard" as const } : {}) }),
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
    ...(patch.permission ? { permission: patch.permission } : {}),
    ...(patch.notify !== undefined ? { notify: patch.notify } : {}),
  })

  const changePlan = (patch: Partial<PlanDraft>, key: RowKey) => {
    setDraft({ ...draft(), ...patch })
    // 改成「自动」(无人值守可改文件、运行命令)先就地确认一次;确认了才保存。
    if (patch.permission === "standard" && task().permissionProfile !== "standard") return setConfirming(true)
    if (patch.permission === "readonly") {
      setConfirming(false)
      // 选了「自动」还没确认又改回「只读」:磁盘上本来就是只读,不用再存。
      if (task().permissionProfile !== "standard") return
    }
    void save(key, editOf(patch))
  }
  const revertPermission = () => {
    setConfirming(false)
    setDraft((value) => ({ ...value, permission: task().permissionProfile === "standard" ? "standard" : "readonly" }))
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
  const openSession = async (record: AutomationRunRecord) => {
    // 只有本机运行留下的会话可打开;旧记录(只有会话字段、没有 target)不推断。
    const sessionID = record.target?.kind === "local-session" ? record.target.sessionID : undefined
    if (!sessionID) return
    // 引擎地址在点击那一刻取:后台自动化引擎每次启动换端口。取不到 ⇒ 如实说,不挑一个服务器瞎跳。
    const connection = await window.api.automations.connection().catch(() => undefined)
    const key = connection?.serverKey
    const open = automationRunOpener()
    if (!key || !open) return void toast.error(t("codepuppy.home.engineUnavailable"))
    await recordWorkspaceOpen(key, task().target.projectDir)
    open({ serverKey: key, url: connection!.url }, sessionID)
  }

  const history = () => task().history ?? []
  const stats = createMemo(() => runStats(history()))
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
    return since ? [{ key: "running", index: -1, started: new Date(since).toISOString(), status: "运行中", duration: "", result: "正在运行", act: "" }, ...rows] : rows
  })
  const recordOf = (row: RunRow) => (row.index < 0 ? undefined : history()[row.index])

  const columns: DataColumn<RunRow>[] = [
    { key: "started", label: "开始时间", render: (row) => <span class="num">{startedText(row.started, now())}</span> },
    {
      key: "status",
      label: "状态",
      render: (row) => {
        const record = recordOf(row)
        return record ? <StatusIndicator {...runStatus(record)} /> : <StatusIndicator status="running" label="运行中" />
      },
    },
    { key: "duration", label: "用时", align: "right", render: (row) => (row.index < 0 ? elapsed() : row.duration) },
    {
      key: "result",
      label: "结果",
      render: (row) => {
        const record = recordOf(row)
        const failed = record?.status === "failed" || record?.status === "timeout"
        return (
          <span class={record ? undefined : "dim"}>
            {row.result}
            <Show when={failed}>
              <Button size="xs" variant="ghost" class="cp-auto-retry" loading={starting()} disabled={task().running} onClick={runNow}>
                重试
              </Button>
            </Show>
          </span>
        )
      },
    },
    {
      key: "act",
      label: "",
      render: (row) => {
        const record = recordOf(row)
        if (!record) return undefined
        return (
          <span class="cp-auto-row-acts">
            <Show when={record.target?.kind === "local-session"}>
              <IconButton size="sm" icon="arrow-up-right" label={t("codepuppy.auto.openSession")} onClick={() => void openSession(record)} />
            </Show>
            <Show when={record.target?.kind === "cloud-job" ? record.target : undefined}>
              {(job) => (
                <IconButton
                  size="sm"
                  icon="file-text"
                  label={t("codepuppy.auto.viewResult")}
                  onClick={() => setJobResult({ jobId: job().jobId, title: `${task().name} · ${startedText(record.at, now())}` })}
                />
              )}
            </Show>
            <Show when={record.runDir}>{(dir) => <IconButton size="sm" icon="folder-open" label={t("codepuppy.auto.openRun")} onClick={() => void window.api.openPath(dir())} />}</Show>
          </span>
        )
      },
    },
  ]

  const runButton = () => (
    <Show
      when={task().running}
      fallback={
        <Tooltip content={cloud() ? t("codepuppy.auto.runNowLocalHint") : t("codepuppy.auto.runNowHint", { cap: AUTOMATION_DEFAULTS.dailyRunCap })}>
          <Button size="sm" variant="secondary" icon="play" loading={starting()} data-automation-run-now={task().id} onClick={runNow}>
            {cloud() ? t("codepuppy.auto.runNowLocal") : t("codepuppy.auto.runNow")}
          </Button>
        </Tooltip>
      }
    >
      <Button size="sm" variant="secondary" icon="square" loading={stopping()} data-automation-stop={task().id} onClick={() => void stop()}>
        {t("codepuppy.auto.stopRun")}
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
              <StatusIndicator status="running" variant="pill" label={`运行中 ${elapsed()}`} />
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
              <Show when={!cloud()}>
                <span>
                  <Icon name={task().permissionProfile === "standard" ? "pencil" : "eye"} size={12} />{" "}
                  {task().permissionProfile === "standard" ? t("codepuppy.auto.permStandard") : t("codepuppy.auto.permReadonly")}
                </span>
              </Show>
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
              stats().runs > 0
                ? { label: `近 ${stats().runs} 次成功`, value: <span class="num">{`${stats().ok} / ${stats().runs}`}</span> }
                : { label: "成功次数", value: "还没运行过" },
              { label: "平均用时", value: stats().averageMs === null ? "—" : <span class="num">{durationText(stats().averageMs!)}</span> },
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
                <DataTable
                  label="运行记录"
                  columns={columns}
                  rows={runRows()}
                  rowKey={(row) => row.key}
                  footer={
                    <Show when={history().length > 0 || task().running} fallback={<span>还没运行过</span>}>
                      <span>{showAll() || history().length <= RECENT ? `共 ${history().length} 次` : `最近 ${RECENT} 次`}</span>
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
                  <Show when={confirming()}>
                    <StandardConfirm
                      onConfirm={() => {
                        setConfirming(false)
                        void save("permission", { permission: "standard" })
                      }}
                      onRevert={revertPermission}
                      onDismiss={revertPermission}
                    />
                  </Show>
                </>
              ),
            },
          ]}
        />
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
