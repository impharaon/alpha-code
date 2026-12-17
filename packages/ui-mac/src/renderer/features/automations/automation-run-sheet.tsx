// 一次运行的结果抽屉(execution-feedback 样张 #result,SPEC-desktop-execution-feedback AC-03 / AC-13):状态与这次运行能做的事、
// 同次回复与已核实的文件(按来源打开:文件进原会话右栏的唯一预览、原会话、运行目录)、执行记录与脱敏诊断。
// 「重新查看」只核实原运行(R1 的 automations-recheck),「重新运行」才开始新的一次(既有立即运行)。读不到同次内容时,已有记录照常显示。
import { createMemo, createResource, createSignal, For, Show, type JSX } from "solid-js"
import type { AutomationObservationStage, AutomationRunRecord } from "../../../shared/automation-types"
import { automationSessionReader } from "../../automations/automation-state"
import {
  Button,
  CollapsibleGroup,
  DirectoryRow,
  DropdownMenu,
  Icon,
  InlineNotice,
  KeyValueCard,
  KeyValueList,
  Sheet,
  Skeleton,
  StatusIndicator,
  type MenuEntry,
} from "../../design-system"
import { clockText, runStatus } from "./automation-plan"
import { openableRunSession, readRunResult, runDirectory, type RunResult } from "./run-result"

/** 一次本机运行停在观察的哪一步(待确认、诊断里用)。 */
export const STAGE_COPY: Record<AutomationObservationStage, string> = {
  create: "准备会话",
  stage: "提交任务",
  activate: "开始执行",
  wait: "等待执行完成",
  background: "等待后台作业",
  result: "读取结果",
  stop: "停止收尾",
}

const pad = (n: number) => String(n).padStart(2, "0")
/** 诊断里的记录时刻:UTC,秒级。 */
export function utcText(at: string): string {
  const date = new Date(at)
  if (Number.isNaN(date.getTime())) return at
  return `${date.getUTCFullYear()}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())} ${pad(date.getUTCHours())}:${pad(date.getUTCMinutes())}:${pad(date.getUTCSeconds())} UTC`
}
/** 抽屉顶上的完整开始时间(本地)。 */
function localText(at: string): string {
  const date = new Date(at)
  if (Number.isNaN(date.getTime())) return at
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
}

/** 这条记录还要不要核实:待确认,或原暂存输入还要读一次并撤回。 */
export const needsRecheck = (record: AutomationRunRecord) =>
  Boolean(record.runId) && (record.status === "unconfirmed" || Boolean(record.stage))

export type RunSheetActions = {
  /** 「重新查看」:只读核实原运行;返回核实后的记录。 */
  recheck: (record: AutomationRunRecord) => Promise<AutomationRunRecord | undefined>
  /** 「重新运行」:开始新的一次。 */
  rerun: () => void
  stop: () => void
  /** `directory`:抽屉已读出的这次运行的落点;缺席时由打开方自己定位。 */
  openSession: (record: AutomationRunRecord, directory?: string) => void
  openFile: (record: AutomationRunRecord, relPath: string, directory: string) => void
  /** 运行目录:打开前经 main 守卫复验原项目、运行索引与文件,复验不过就说明。 */
  openRunDir: (record: AutomationRunRecord) => void
}

export function AutomationRunSheet(props: {
  taskName: string
  record: AutomationRunRecord
  /** 这一次正在本机运行:过程状态由调度器发布。 */
  active?: { stopping: boolean; elapsed: string }
  started: string
  failureText: string
  rerunBusy: boolean
  /** 有一次运行在跑时不能再开新的一次(原因写在按钮上)。 */
  rerunBlocked: boolean
  actions: RunSheetActions
  onClose: () => void
}): JSX.Element {
  const record = () => props.record
  const session = () => openableRunSession(record())
  const [checking, setChecking] = createSignal(false)
  /** 本次抽屉里做过的「重新查看」结局:settled = 读到了结局;still = 仍待确认。 */
  const [checked, setChecked] = createSignal<"settled" | "still">()
  const [rerunStarted, setRerunStarted] = createSignal(false)
  const [copied, setCopied] = createSignal(false)

  // 同次回复与文件:有会话就读原回合(读不唤醒);正在跑的那一次不读(过程在会话里)。
  // 清单刷新会换出新的记录对象:按字段比较,同一次运行不重复读。
  const readKey = createMemo(
    () => {
      const current = record()
      if (props.active || current.target?.kind !== "local-session") return undefined
      return {
        sessionID: current.target.sessionID,
        associated: current.association?.directory,
        promptId: current.association?.promptId,
        status: current.status,
      }
    },
    undefined,
    {
      equals: (a, b) =>
        a?.sessionID === b?.sessionID &&
        a?.associated === b?.associated &&
        a?.promptId === b?.promptId &&
        a?.status === b?.status,
    },
  )
  // 落点目录:记录里的关联;旧记录问原会话自己(不用任务现在的项目)。
  const [result, { refetch }] = createResource(readKey, async (key): Promise<RunResult & { directory: string }> => {
    const reader = automationSessionReader()
    if (!reader) throw new Error("no reader")
    const connection = await window.api.automations.connection()
    const directory = await runDirectory(record(), (sessionID) => reader.directory(connection, sessionID))
    if (!directory) throw new Error("no run directory")
    const read = await readRunResult({ directory, sessionID: key.sessionID, promptId: key.promptId }, (sessionID) =>
      reader.messages(connection, sessionID),
    )
    return { ...read, directory }
  })

  const recheck = async () => {
    if (checking()) return
    setChecking(true)
    setChecked(undefined)
    try {
      const next = await props.actions.recheck(record())
      setChecked(next && !needsRecheck(next) ? "settled" : "still")
    } finally {
      setChecking(false)
    }
  }
  const rerun = () => {
    props.actions.rerun()
    setRerunStarted(true)
  }

  /** 「重新查看」的提示跟着最新的同一条记录:手动补核仍待确认、随后后台补核结算了,就说已结算(不留过时的「仍没读到」)。 */
  const checkedState = () => {
    const done = checked()
    return done === "still" && !needsRecheck(record()) ? "settled" : done
  }
  const status = () =>
    props.active
      ? { status: "running" as const, label: props.active.stopping ? "正在停止" : "运行中" }
      : runStatus(record())
  const diagnostics = () => {
    const current = record()
    const stage = current.stage ? STAGE_COPY[current.stage] : props.active ? "执行中" : "已结束"
    return [
      { label: "记录类别", value: "本机运行" },
      { label: "所处环节", value: stage },
      {
        label: "结果归类",
        value: props.active
          ? status().label
          : current.status === "unconfirmed"
            ? "结果待确认"
            : `${runStatus(current).label}${current.status === "ok" ? "" : `:${props.failureText}`}`,
      },
      { label: "记录时刻", value: utcText(current.at) },
      // 运行中观察到的故障:结算后 stage 已清,环节与时刻只在 observed 里(AC-13)。
      ...(current.observed
        ? [
            { label: "出问题的环节", value: STAGE_COPY[current.observed.stage] },
            { label: "出问题的时刻", value: utcText(current.observed.at) },
          ]
        : []),
      { label: "参考号", value: current.runId ?? "这条旧记录没有参考号" },
      { label: "关联线索", value: session() ? "已关联原会话" : current.runDir ? "已关联运行目录" : "没有可打开的关联" },
    ]
  }
  const copyDiagnostics = () => {
    const text = diagnostics()
      .map((item) => `${item.label}:${item.value}`)
      .join("\n")
    void navigator.clipboard?.writeText(`${props.taskName}\n${text}`).then(
      () => setCopied(true),
      () => setCopied(false),
    )
  }

  const notice = (): { tone: "info" | "success" | "warning" | "error"; text: string } | undefined => {
    const current = record()
    if (props.active)
      return props.active.stopping
        ? { tone: "info", text: "已发出停止请求，等待原运行确认结束，结果会更新在同一条记录。" }
        : undefined
    if (checking()) return { tone: "info", text: "正在重新查看原会话与已保存的文件，不会重新运行。" }
    if (checkedState() === "settled")
      return {
        tone: current.status === "ok" ? "success" : "warning",
        text: `已重新查看原运行：${runStatus(current).label}，没有发起新的运行。`,
      }
    if (checkedState() === "still")
      return { tone: "warning", text: "已重新查看原运行，仍没读到最终结果，不会判定为失败，也没有发起新的运行。" }
    if (current.status === "unconfirmed")
      return {
        tone: "warning",
        text: `${current.stage ? `停在「${STAGE_COPY[current.stage]}」，` : ""}还没确认这次运行的结局，不会自动重新运行。`,
      }
    if (current.status === "failed" || current.status === "timeout") return { tone: "error", text: props.failureText }
    return undefined
  }

  const menu = (): MenuEntry[] => {
    const current = record()
    const entries: MenuEntry[] = []
    if (current.runDir)
      entries.push({
        label: "在访达中显示",
        icon: "folder-open",
        onSelect: () => props.actions.openRunDir(current),
      })
    entries.push({
      label: "重新运行",
      icon: "play",
      ...(props.rerunBlocked ? { disabledReason: { message: "这条任务正在运行" } } : {}),
      onSelect: rerun,
    })
    return entries
  }

  // 读失败时 `result.latest` 会把错误抛出来:先看 `result.error`。
  const loaded = () => (result.error ? undefined : result.latest)
  const read = () => {
    const latest = loaded()
    return latest?.found ? latest : undefined
  }
  const reply = () => read()?.reply || ""
  const files = () => read()?.files ?? []
  const missing = () => loaded()?.found === false

  return (
    <Sheet
      open={true}
      onOpenChange={(open) => {
        if (!open) props.onClose()
      }}
      title={`${props.taskName} · ${props.started}`}
    >
      <div class="cp-auto-sheet" data-automation-run-sheet={record().runId ?? record().at}>
        <div class="cp-auto-sheet-top">
          <StatusIndicator {...status()} variant="pill" />
          <span class="faint num">{localText(record().at)}</span>
          <span class="cp-auto-sheet-acts">
            <Show
              when={props.active}
              fallback={
                <>
                  <Show when={needsRecheck(record())}>
                    <Button
                      size="sm"
                      variant="primary"
                      icon="refresh"
                      loading={checking()}
                      data-automation-recheck={record().runId}
                      onClick={() => void recheck()}
                    >
                      {checking() ? "正在重新查看" : "重新查看"}
                    </Button>
                  </Show>
                  <Show when={session()}>
                    <Button
                      size="sm"
                      variant="secondary"
                      icon="arrow-up-right"
                      onClick={() => props.actions.openSession(record(), loaded()?.directory)}
                    >
                      打开会话
                    </Button>
                  </Show>
                  <DropdownMenu
                    label="本次结果更多操作"
                    triggerClass="ui-iconbtn bordered sm"
                    trigger={<Icon name="more" size={14} />}
                    entries={menu()}
                  />
                </>
              }
            >
              {(active) => (
                <Button
                  size="sm"
                  variant="secondary"
                  icon="square"
                  loading={active().stopping}
                  disabled={active().stopping}
                  onClick={() => props.actions.stop()}
                >
                  {active().stopping ? "正在停止" : "停止本次"}
                </Button>
              )}
            </Show>
          </span>
        </div>
        <Show when={notice()}>{(current) => <InlineNotice tone={current().tone}>{current().text}</InlineNotice>}</Show>
        <Show when={rerunStarted()}>
          <InlineNotice tone="info">已发起新的运行，这条记录保持不变。</InlineNotice>
        </Show>
        <KeyValueCard
          columns={3}
          items={[
            { label: "开始时间", value: <span class="num">{props.started}</span> },
            {
              label: "记录用时",
              value: (
                <span class="num">
                  {props.active
                    ? props.active.elapsed
                    : typeof record().durationMs === "number"
                      ? clockText(record().durationMs!)
                      : "—"}
                </span>
              ),
            },
            { label: "执行位置", value: "本机" },
          ]}
        />
        <Show when={props.active}>
          <InlineNotice tone="neutral">任务正在本机执行，结束后这里会显示本次的回复与文件。</InlineNotice>
        </Show>
        <Show when={!props.active && record().status === "stopped"}>
          <InlineNotice tone="neutral">这一轮已由你停止；已经产生的回复与文件仍列在下面。</InlineNotice>
        </Show>
        <Show when={!props.active && (record().status === "skipped-overlap" || record().status === "skipped-cap")}>
          <InlineNotice tone="neutral">{props.failureText}，这次没有运行，不计入成功次数。</InlineNotice>
        </Show>
        <Show when={readKey()}>
          <section class="cp-auto-sheet-sec" aria-label="本次回复">
            <h4 class="cp-auto-sheet-h">本次回复</h4>
            <Show when={!result.loading || result.latest} fallback={<Skeleton lines={3} />}>
              <Show
                when={!result.error}
                fallback={
                  <InlineNotice
                    tone="warning"
                    actions={
                      <Button size="xs" variant="secondary" icon="refresh" onClick={() => void refetch()}>
                        重试
                      </Button>
                    }
                  >
                    {/* 失败记录的摘要可能是原始报错(路径、引擎原文):只有已完成的那一条才带出保存的摘要。 */}
                    {record().status === "ok" && record().summary
                      ? `暂时读不到原会话，下面是记录里保存的摘要：${record().summary}`
                      : "暂时读不到原会话里的回复与文件。"}
                  </InlineNotice>
                }
              >
                <Show
                  when={!missing()}
                  fallback={
                    <div data-automation-original-missing>
                      <InlineNotice tone="warning">
                        原会话里已找不到这次运行的原输入（可能被编辑或删除），无法确认这次的回复与文件，也没有拿之后的内容代替。
                      </InlineNotice>
                    </div>
                  }
                >
                  <Show when={reply()} fallback={<p class="faint cp-auto-sheet-empty">原回合里没有文字回复。</p>}>
                    <div class="cp-auto-reply" data-automation-reply>
                      {reply()}
                    </div>
                  </Show>
                </Show>
              </Show>
            </Show>
          </section>
          <Show when={(read()?.unread ?? 0) > 0}>
            <div data-automation-unread>
              <InlineNotice
                tone="warning"
                actions={
                  <Button size="xs" variant="secondary" icon="refresh" onClick={() => void refetch()}>
                    重试
                  </Button>
                }
              >
                {`有 ${read()?.unread} 个子任务的记录暂时读不到，下面只列出已核实的内容。`}
              </InlineNotice>
            </div>
          </Show>
          <Show when={read()}>
            <section class="cp-auto-sheet-sec" aria-label="本次已核实文件">
              <h4 class="cp-auto-sheet-h">
                已核实文件 <span class="faint num">{files().length}</span>
              </h4>
              <Show
                when={files().length > 0}
                fallback={<p class="faint cp-auto-sheet-empty">这次运行没有写成或修改文件。</p>}
              >
                <div role="list" class="cp-auto-files">
                  <For each={files()}>
                    {(file) => (
                      <DirectoryRow
                        name={file.name}
                        description={file.path}
                        lead={<Icon name="file-text" size={16} class="muted" />}
                        action={
                          <Show when={session()}>
                            <Button
                              size="xs"
                              variant="ghost"
                              data-automation-open-file={file.path}
                              onClick={() => props.actions.openFile(record(), file.path, read()!.directory)}
                            >
                              预览
                            </Button>
                          </Show>
                        }
                      />
                    )}
                  </For>
                </div>
              </Show>
            </section>
          </Show>
        </Show>
        <Show when={!readKey() && !props.active && record().summary && record().status === "ok"}>
          <section class="cp-auto-sheet-sec" aria-label="本次回复">
            <h4 class="cp-auto-sheet-h">记录里保存的摘要</h4>
            <div class="cp-auto-reply">{record().summary}</div>
          </section>
        </Show>
        <div data-automation-diagnostics>
          <CollapsibleGroup title="执行记录与脱敏诊断" meta={record().runId ? "本机运行" : "旧记录"}>
            <div class="cp-auto-diag">
              <KeyValueList items={diagnostics()} />
              <div class="cp-auto-diag-foot">
                <Show when={record().runDir}>
                  <Button size="xs" variant="ghost" icon="folder-open" onClick={() => props.actions.openRunDir(record())}>
                    在访达中显示
                  </Button>
                </Show>
                <Button size="xs" variant="secondary" icon={copied() ? "check" : "copy"} onClick={copyDiagnostics}>
                  {copied() ? "已复制脱敏诊断" : "复制脱敏诊断"}
                </Button>
              </div>
            </div>
          </CollapsibleGroup>
        </div>
      </div>
    </Sheet>
  )
}
