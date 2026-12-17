import { composerModel } from "../../codepuppy-ui/composer-state"
// 新建自动化(#shell-automations「新建」帧):一句话描述即可创建 —— 句子里认出的时间直接变成下面可改的「时间」一行;
// 模板一点就填好一句;「接下来」列出接下来三次运行;取消 / 创建在右下。
import { createMemo, createSignal, For, onCleanup, Show } from "solid-js"
import { AUTOMATION_DEFAULTS, type AutomationTask } from "../../../shared/automation-types"
import { describeSchedule } from "../../../shared/automation-schedule"
import { parseAutomationText } from "../../../shared/automation-nl"
import { subscribeAuthState } from "../../auth-recovery"
import { automationActionCopy, scheduleRefusalCopy } from "../../automations/schedule-refusal-copy"
import { refreshAutomations } from "../../automations/automation-list"
import { Badge, Button, FilterBar, FilterChip, Icon, InlineNotice, PageScaffold, SettingGroup, Textarea, type IconName } from "../../design-system"
import { t } from "../../i18n"
import type { AuthState } from "../../../preload/types"
import { DEFAULT_PLAN, planFromSchedule, planReady, scheduleFromPlan, upcomingLabel, upcomingRuns } from "./automation-plan"
import { PlanRows, type PlanDraft } from "./automation-plan-rows"

type Template = { name: string; icon: IconName; text: string }

/** #shell-automations 的四个模板 + 既有的「每日总结」(写当天的 Journal)。 */
const templates = (): Template[] => [
  { name: "每日站会摘要", icon: "message", text: "每个工作日早上 9 点，汇总昨天合并的拉取请求和还没关闭的议题" },
  { name: "依赖安全巡检", icon: "shield-check", text: "每天凌晨 2 点，检查本项目依赖里有没有已知的安全漏洞，列出需要升级的包" },
  { name: "竞品周报", icon: "globe", text: "每周五下午 6 点，整理竞品这一周的更新和新闻，写成一份周报" },
  { name: "清理临时分支", icon: "git-branch", text: "每周一早上 9 点，列出已经合并、可以删除的临时分支" },
  { name: t("codepuppy.auto.tplDailyName"), icon: "notebook", text: `每天晚上 9 点，${t("codepuppy.auto.tplDailyPrompt")}` },
]

/** AI 识别出的名称、周期与指令(只对识别时那一句有效;句子一改就作废)。 */
type Recognized = { forText: string; name: string; prompt: string; schedule: AutomationTask["schedule"] }

export function AutomationNewForm(props: { projectDir?: string; onCreated: (id: string) => void; onCancel: () => void }) {
  const [auth, setAuth] = createSignal<AuthState>({ status: "logged-out", mode: "byok" })
  onCleanup(subscribeAuthState(setAuth))

  const [text, setText] = createSignal("")
  const [templateName, setTemplateName] = createSignal<string>()
  const [draft, setDraft] = createSignal<PlanDraft>({ plan: DEFAULT_PLAN, execution: "local", projectDir: props.projectDir ?? "", notify: true })
  const [recognized, setRecognized] = createSignal<Recognized>()
  const [recognizing, setRecognizing] = createSignal(false)
  const [error, setError] = createSignal("")
  const [saving, setSaving] = createSignal(false)

  void window.api
    .workspaceDefaultDir()
    .then((dir) => setDraft((current) => (current.projectDir ? current : { ...current, projectDir: dir })))
    .catch(() => {})

  const parsed = createMemo(() => parseAutomationText(text()))
  /**
   * 句子里认出新的时间时,「时间」一行跟着换;用户随后手动改的时间在句子不变时留着。
   * 句子里写了越界时刻(AC-09):周期照认,「几点」清空等用户在原控件里重选 —— 不折成 09:00、不交给 AI、不留上一次的预览。
   */
  let lastHeard = ""
  const hear = (value: string) => {
    setText(value)
    setError("")
    const result = parseAutomationText(value)
    const invalid = result.time.kind === "invalid-time" ? value.slice(result.time.start, result.time.end) : undefined
    const heard = result.schedule ? (invalid ? `invalid:${result.schedule.kind === "cron" ? result.schedule.expr : ""}:${invalid}` : describeSchedule(result.schedule)) : ""
    if (heard && heard !== lastHeard) setDraft((current) => ({ ...current, plan: invalid ? { ...planFromSchedule(result.schedule!), time: "" } : planFromSchedule(result.schedule!) }))
    lastHeard = heard
  }
  /** 句子里越界的时刻片段;用户在原控件里选好时刻后不再标出(画面上的计划就是要保存的)。 */
  const badTime = () => {
    const time = parsed().time
    return time.kind === "invalid-time" && !planReady(draft().plan) ? text().slice(time.start, time.end) : undefined
  }
  const useTemplate = (template: Template) => {
    hear(template.text)
    setTemplateName(template.name)
  }

  const current = () => {
    const ai = recognized()?.forText === text() ? recognized() : undefined
    const prompt = ai?.prompt ?? parsed().prompt
    const name = ai?.name ?? (templateName() && templates().some((item) => item.name === templateName() && item.text === text()) ? templateName()! : prompt.slice(0, 24))
    return { prompt, name: name || t("codepuppy.auto.untitled") }
  }
  const upcoming = createMemo(() => (planReady(draft().plan) ? upcomingRuns(scheduleFromPlan(draft().plan), new Date()) : []))
  /** 画面上实际要保存的计划(句子认出了时间时回显;时刻待重选时不回显)。 */
  const heardPlan = () => (parsed().schedule && planReady(draft().plan) ? describeSchedule(scheduleFromPlan(draft().plan)) : undefined)

  const recognize = async () => {
    setRecognizing(true)
    setError("")
    const sentence = text()
    try {
      const result = await window.api.automations.nlLlm(sentence.trim(), draft().projectDir)
      if (!result.ok) return setError(automationActionCopy(result.code) ?? t("codepuppy.auto.parseErrUnavailable"))
      setRecognized({ forText: sentence, name: result.name, prompt: result.prompt, schedule: result.schedule })
      setDraft((value) => ({ ...value, plan: planFromSchedule(result.schedule) }))
    } catch {
      setError(t("codepuppy.auto.parseErrUnavailable"))
    } finally {
      setRecognizing(false)
    }
  }

  const pickProject = async () => {
    const picked = await window.api.openDirectoryPicker({ title: t("codepuppy.auto.pickProject") })
    const dir = Array.isArray(picked) ? picked[0] : picked
    if (dir) setDraft((value) => ({ ...value, projectDir: dir }))
  }

  const create = async () => {
    setError("")
    const { prompt, name } = current()
    if (!prompt.trim()) return setError(t("codepuppy.auto.errPrompt"))
    if (!draft().projectDir) return setError(t("codepuppy.auto.errDir"))
    const value = draft()
    if (!planReady(value.plan)) return
    const task: AutomationTask = {
      id: `auto-${crypto.randomUUID().slice(0, 8)}`,
      name: name.trim(),
      nlText: text().trim(),
      schedule: scheduleFromPlan(value.plan),
      target: { projectDir: value.projectDir, ...(composerModel() ? { model: `${composerModel()!.providerID}/${composerModel()!.id}` } : {}) },
      prompt: prompt.trim(),
      execution: value.execution,
      budget: { maxDurationMin: AUTOMATION_DEFAULTS.maxDurationMin },
      overlapPolicy: "skip",
      catchUpPolicy: "skip",
      notify: { system: value.notify },
      enabled: true,
      createdAt: new Date().toISOString(),
    }
    setSaving(true)
    try {
      const result = await window.api.automations.save(task)
      // 拒绝带结构码 `code`,换成人话;main 的 reason 是日志串,永不上屏。
      if (!result.ok) return setError(result.code ? scheduleRefusalCopy(result.code, result.netLayer) : t("codepuppy.auto.saveFailed"))
      await refreshAutomations()
      props.onCreated(task.id)
    } catch {
      setError(t("codepuppy.auto.saveFailed"))
    } finally {
      setSaving(false)
    }
  }

  return (
    <PageScaffold title="新建自动化" variant="centered">
      <Textarea
        label="要定时做的事"
        value={text()}
        onChange={hear}
        rows={3}
        placeholder={t("codepuppy.auto.nlPlaceholder")}
        class="cp-auto-sentence"
        error={badTime() ? `未识别的时刻「${badTime()}」，请在下方重新选择，不会自动改为 09:00` : undefined}
        description={heardPlan() ? `已识别为 ${heardPlan()}` : undefined}
      />
      <Show when={text().trim() && !parsed().schedule && parsed().time.kind !== "invalid-time" && recognized()?.forText !== text()}>
        <p class="cp-auto-heard">
          没认出时间，可在下面选，或
          <Button size="xs" variant="ghost" icon="zap" loading={recognizing()} onClick={() => void recognize()}>
            {recognizing() ? t("codepuppy.auto.llmParsing") : t("codepuppy.auto.llmParse")}
          </Button>
        </p>
      </Show>
      <Show when={recognized()?.forText === text() ? recognized() : undefined}>
        {(ai) => <p class="cp-auto-heard">{t("codepuppy.auto.parsedLlm", { desc: describeSchedule(ai().schedule) })}</p>}
      </Show>
      <div class="cp-auto-templates">
        <FilterBar label="模板">
          <span class="cp-auto-templates-l">模板</span>
          <For each={templates()}>{(template) => <FilterChip label={template.name} icon={template.icon} active={templateName() === template.name && text() === template.text} onClick={() => useTemplate(template)} />}</For>
        </FilterBar>
      </div>
      <SettingGroup title="计划">
        <PlanRows
          draft={draft()}
          onChange={(patch) => setDraft((value) => ({ ...value, ...patch }))}
          onPickProject={() => void pickProject()}
          signedIn={auth().status === "logged-in"}
          platformMode={auth().status === "logged-in" && auth().mode === "platform"}
          onSignIn={() => void window.api.auth.start()}
          row={(key) => (key === "time" && !planReady(draft().plan) ? { alert: true } : undefined)}
        />
      </SettingGroup>
      <Show when={upcoming().length > 0}>
        <div class="cp-auto-upcoming" aria-label="接下来几次运行">
          <Icon name="calendar" size={14} class="faint" />
          <span class="faint">接下来</span>
          <For each={upcoming()}>
            {(at) => (
              <Badge tone="outline">
                <span class="num">{upcomingLabel(at)}</span>
              </Badge>
            )}
          </For>
        </div>
      </Show>
      <Show when={error()}>
        <div class="cp-auto-error" data-automation-error>
          <InlineNotice tone="error">{error()}</InlineNotice>
        </div>
      </Show>
      <div class="cp-auto-actions">
        <Button variant="secondary" onClick={() => props.onCancel()}>
          取消
        </Button>
        <Button
          variant="primary"
          loading={saving()}
          disabledReason={planReady(draft().plan) ? undefined : { message: "选好时刻后即可创建" }}
          onClick={() => void create()}
        >
          创建
        </Button>
      </div>
    </PageScaffold>
  )
}
