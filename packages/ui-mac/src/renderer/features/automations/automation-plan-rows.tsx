// 「计划」设置行(#shell-automations):时间、运行位置、项目、权限、完成后通知我。新建表单与任务详情的「设置」页共用;
// 本机任务才有权限与通知(云端只带周期与任务内容)。
import { onCleanup, Show } from "solid-js"
import { Button, InlineNotice, SegmentedControl, Select, SettingRow, Switch, type SaveStatus } from "../../design-system"
import { t } from "../../i18n"
import { DOM_OPTIONS, DOW_OPTIONS, frequencyOptions, intervalOptions, timeOptions, type Plan } from "./automation-plan"

export type Execution = "local" | "cloud"
export type Permission = "readonly" | "standard"

export type PlanDraft = { plan: Plan; execution: Execution; projectDir: string; permission: Permission; notify: boolean }

export type PlanRowKey = "time" | "execution" | "project" | "permission" | "notify"

/** 一行自己的保存状态(详情的「设置」页逐行自动保存;新建表单不传)。 */
export type RowState = { status?: SaveStatus; error?: string; onRetry?: () => void }

export const projectName = (dir: string) => dir.split("/").filter(Boolean).pop() ?? dir

const BY_DAY = new Set(["daily", "workdays", "weekly", "monthly"])

export function PlanRows(props: {
  draft: PlanDraft
  onChange: (patch: Partial<PlanDraft>, row: PlanRowKey) => void
  onPickProject: () => void
  /** 已登录 Code Puppy 账户(云端运行要用账户)。 */
  signedIn: boolean
  /** 正在用平台额度(本机任务消耗平台额度)。 */
  platformMode: boolean
  onSignIn: () => void
  row?: (key: PlanRowKey) => RowState | undefined
}) {
  const plan = () => props.draft.plan
  // 选择框在选项重算时会把当前值再报一次:值没变就不当作一次修改(否则每次重算都触发一次保存)。
  const setPlan = (patch: Partial<Plan>) => {
    if ((Object.keys(patch) as Array<keyof Plan>).every((key) => plan()[key] === patch[key])) return
    props.onChange({ plan: { ...plan(), ...patch } }, "time")
  }
  const state = (key: PlanRowKey) => props.row?.(key) ?? {}
  const where = () =>
    props.draft.execution === "local" ? (
      `本机运行时需要 Code Puppy 保持打开${props.platformMode ? "，消耗平台额度" : ""}`
    ) : (
      <Show
        when={props.signedIn}
        fallback={
          <>
            {t("codepuppy.auto.cloudNeedsLogin")}{" "}
            <Button size="xs" variant="ghost" data-automation-sign-in onClick={() => props.onSignIn()}>
              {t("codepuppy.auth.signIn")}
            </Button>
          </>
        }
      >
        {`${t("codepuppy.auto.cloudRunOffline")}，${t("codepuppy.auto.cloudRunData")}，${t("codepuppy.auto.cloudRunResults")}，${t("codepuppy.auto.cloudRunLimit")}`}
      </Show>
    )
  return (
    <>
      <SettingRow
        title="时间"
        {...state("time")}
        control={
          <span class="cp-auto-time">
            <Select size="sm" hideLabel label="重复" value={plan().frequency} options={frequencyOptions(plan())} onChange={(frequency) => setPlan({ frequency })} />
            <Show when={plan().frequency === "weekly"}>
              <Select size="sm" hideLabel label="星期几" value={String(plan().dow)} options={DOW_OPTIONS} onChange={(value) => setPlan({ dow: Number(value) })} />
            </Show>
            <Show when={plan().frequency === "monthly"}>
              <Select size="sm" hideLabel label="几号" value={String(plan().dom)} options={DOM_OPTIONS} onChange={(value) => setPlan({ dom: Number(value) })} />
            </Show>
            <Show when={plan().frequency === "interval"}>
              <Select size="sm" hideLabel label="间隔" value={String(plan().everyMinutes)} options={intervalOptions(plan().everyMinutes)} onChange={(value) => setPlan({ everyMinutes: Number(value) })} />
            </Show>
            <Show when={BY_DAY.has(plan().frequency)}>
              <Select size="sm" hideLabel label="几点" value={plan().time} options={timeOptions(plan().time)} onChange={(time) => setPlan({ time })} />
            </Show>
          </span>
        }
      />
      <SettingRow
        title="运行位置"
        description={where()}
        {...state("execution")}
        control={
          <SegmentedControl
            label="运行位置"
            value={props.draft.execution}
            items={[
              { value: "local", label: t("codepuppy.auto.execLocal"), icon: "monitor" },
              { value: "cloud", label: t("codepuppy.auto.execCloud"), icon: "cloud" },
            ]}
            onChange={(execution) => execution !== props.draft.execution && props.onChange({ execution }, "execution")}
          />
        }
      />
      <SettingRow
        title="项目"
        {...state("project")}
        control={
          <Button size="sm" icon="folder" trailingIcon="chevrons-up-down" aria-label={`项目：${projectName(props.draft.projectDir) || "未选择"}`} onClick={() => props.onPickProject()}>
            {projectName(props.draft.projectDir) || "选择项目"}
          </Button>
        }
      />
      <Show when={props.draft.execution === "local"}>
        <SettingRow
          title="权限"
          description={props.draft.permission === "standard" ? t("codepuppy.auto.permStandardNote") : t("codepuppy.auto.permNote")}
          {...state("permission")}
          control={
            <Select
              size="sm"
              hideLabel
              label="权限"
              value={props.draft.permission}
              options={[
                { value: "readonly", label: t("codepuppy.auto.permReadonly"), icon: "eye" },
                { value: "standard", label: t("codepuppy.auto.permStandard"), icon: "pencil" },
              ]}
              onChange={(permission) => permission !== props.draft.permission && props.onChange({ permission }, "permission")}
            />
          }
        />
        <SettingRow title="完成后通知我" {...state("notify")} control={<Switch checked={props.draft.notify} onChange={(notify) => notify !== props.draft.notify && props.onChange({ notify }, "notify")} />} />
      </Show>
    </>
  )
}

/** 改成「自动」(可改文件、运行命令)前的确认:就地一条提示,「确定」才生效,「改回只读」退回。Esc 只收起这条确认。 */
export function StandardConfirm(props: { onConfirm: () => void; onRevert: () => void; onDismiss: () => void }) {
  return (
    <div class="cp-auto-confirm" role="alertdialog" aria-label={t("codepuppy.auto.standardConfirm")} data-automation-standard-confirm ref={(element) => escapeOnly(element, props.onDismiss)}>
      <InlineConfirm onConfirm={props.onConfirm} onRevert={props.onRevert} />
    </div>
  )
}

function InlineConfirm(props: { onConfirm: () => void; onRevert: () => void }) {
  return (
    <InlineNotice
      tone="warning"
      actions={
        <>
          <Button size="sm" variant="secondary" onClick={() => props.onRevert()}>
            {t("codepuppy.auto.standardConfirmRevert")}
          </Button>
          <Button size="sm" variant="primary" onClick={() => props.onConfirm()}>
            {t("codepuppy.auto.standardConfirmOk")}
          </Button>
        </>
      }
    >
      {t("codepuppy.auto.standardConfirm")}
    </InlineNotice>
  )
}

/** 确认在场时 Esc 先归它(捕获阶段先于页面的 Esc),页面不跟着退出。 */
function escapeOnly(_element: HTMLElement, dismiss: () => void) {
  const onKey = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || event.defaultPrevented) return
    event.preventDefault()
    dismiss()
  }
  document.addEventListener("keydown", onKey, true)
  onCleanup(() => document.removeEventListener("keydown", onKey, true))
}
