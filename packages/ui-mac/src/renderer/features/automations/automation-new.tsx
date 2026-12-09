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
import { DEFAULT_PLAN, planFromSchedule, scheduleFromPlan, upcomingLabel, upcomingRuns } from "./automation-plan"
import { PlanRows, StandardConfirm, type PlanDraft } from "./automation-plan-rows"

type Template = { name: string; icon: IconName; text: string; permission?: "standard" }

/** #shell-automations 的四个模板 + 既有的「每日总结」(写当天的 Journal,要可改文件)。 */
const templates = (): Template[] => [
  { name: "每日站会摘要", icon: "message", text: "每个工作日早上 9 点，汇总昨天合并的拉取请求和还没关闭的议题" },
  { name: "依赖安全巡检", icon: "shield-check", text: "每天凌晨 2 点，检查本项目依赖里有没有已知的安全漏洞，列出需要升级的包" },
  { name: "竞品周报", icon: "globe", text: "每周五下午 6 点，整理竞品这一周的更新和新闻，写成一份周报" },
  { name: "清理临时分支", icon: "git-branch", text: "每周一早上 9 点，列出已经合并、可以删除的临时分支" },
  { name: t("codepuppy.auto.tplDailyName"), icon: "notebook", text: `每天晚上 9 点，${t("codepuppy.auto.tplDailyPrompt")}`, permission: "standard" },
]

/** AI 识别出的名称、周期与指令(只对识别时那一句有效;句子一改就作废)。 */
type Recognized = { forText: string; name: string; prompt: string; schedule: AutomationTask["schedule"] }

export function AutomationNewForm(props: { onCreated: (id: string) => void; onCancel: () => void }) {
  const [auth, setAuth] = createSignal<AuthState>({ status: "logged-out", mode: "byok" })
  onCleanup(subscribeAuthState(setAuth))

  const [text, setText] = createSignal("")
  const [templateName, setTemplateName] = createSignal<string>()
  const [draft, setDraft] = createSignal<PlanDraft>({ plan: DEFAULT_PLAN, execution: "local", projectDir: "", permission: "readonly", notify: true })
  const [recognized, setRecognized] = createSignal<Recognized>()
  const [recognizing, setRecognizing] = createSignal(false)
  const [error, setError] = createSignal("")
  const [saving, setSaving] = createSignal(false)
  const [confirming, setConfirming] = createSignal(false)

  void window.api
    .workspaceDefaultDir()
    .then((dir) => setDraft((current) => (current.projectDir ? current : { ...current, projectDir: dir })))
    .catch(() => {})

  const parsed = createMemo(() => parseAutomationText(text()))
  /** 句子里认出新的时间时,「时间」一行跟着换;用户随后手动改的时间在句子不变时留着。 */
  let lastHeard = ""
  const hear = (value: string) => {
    setText(value)
    setError("")
    const result = parseAutomationText(value)
    const heard = result.schedule ? describeSchedule(result.schedule) : ""
    if (heard && heard !== lastHeard) setDraft((current) => ({ ...current, plan: planFromSchedule(result.schedule!) }))
    lastHeard = heard
  }
  const useTemplate = (template: Template) => {
    hear(template.text)
    setTemplateName(template.name)
    setDraft((current) => ({ ...current, permission: template.permission ?? "readonly" }))
  }

  const current = () => {
    const ai = recognized()?.forText === text() ? recognized() : undefined
    const prompt = ai?.prompt ?? parsed().prompt
    const name = ai?.name ?? (templateName() && templates().some((item) => item.name === templateName() && item.text === text()) ? templateName()! : prompt.slice(0, 24))
    return { prompt, name: name || t("codepuppy.auto.untitled") }
  }
  const upcoming = createMemo(() => upcomingRuns(scheduleFromPlan(draft().plan), new Date()))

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

  const create = async (acknowledged = false) => {
    setError("")
    const { prompt, name } = current()
    if (!prompt.trim()) return setError(t("codepuppy.auto.errPrompt"))
    if (!draft().projectDir) return setError(t("codepuppy.auto.errDir"))
    // 「自动」档(无人值守可改文件、运行命令)先在表单里确认一次。
    if (draft().execution === "local" && draft().permission === "standard" && !acknowledged) return setConfirming(true)
    const value = draft()
    const task: AutomationTask = {
      id: `auto-${crypto.randomUUID().slice(0, 8)}`,
      name: name.trim(),
      nlText: text().trim(),
      schedule: scheduleFromPlan(value.plan),
      target: { projectDir: value.projectDir, agent: value.permission === "standard" ? AUTOMATION_DEFAULTS.agentStandard : AUTOMATION_DEFAULTS.agent },
      prompt: prompt.trim(),
      execution: value.execution,
      permissionProfile: value.permission,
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
      <Textarea label="要定时做的事" value={text()} onChange={hear} rows={3} placeholder={t("codepuppy.auto.nlPlaceholder")} class="cp-auto-sentence" />
      <Show when={text().trim() && !parsed().schedule && recognized()?.forText !== text()}>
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
          onChange={(patch) => {
            setDraft((value) => ({ ...value, ...patch }))
            if (patch.permission === "readonly") setConfirming(false)
          }}
          onPickProject={() => void pickProject()}
          signedIn={auth().status === "logged-in"}
          platformMode={auth().status === "logged-in" && auth().mode === "platform"}
          onSignIn={() => void window.api.auth.start()}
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
      <Show when={confirming()}>
        <StandardConfirm
          onConfirm={() => {
            setConfirming(false)
            void create(true)
          }}
          onRevert={() => {
            setConfirming(false)
            setDraft((value) => ({ ...value, permission: "readonly" }))
          }}
          onDismiss={() => setConfirming(false)}
        />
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
        <Button variant="primary" loading={saving()} onClick={() => void create()}>
          创建
        </Button>
      </div>
    </PageScaffold>
  )
}
