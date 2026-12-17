// 「计划」设置行(#shell-automations):时间、运行位置、项目、完成后通知我。新建表单与任务详情的「设置」页共用;
// 本机任务才有通知(云端只带周期与任务内容)。定时任务一律按自动档运行(owner 2026-12-09),这里不选权限。
import { Show } from "solid-js"
import { Button, SegmentedControl, Select, SettingRow, Switch, type SaveStatus } from "../../design-system"
import { t } from "../../i18n"
import { DOM_OPTIONS, DOW_OPTIONS, frequencyOptions, intervalOptions, timeOptions, type Plan } from "./automation-plan"

export type Execution = "local" | "cloud"

export type PlanDraft = { plan: Plan; execution: Execution; projectDir: string; notify: boolean }

export type PlanRowKey = "time" | "execution" | "project" | "notify"

/** 一行自己的保存状态(详情的「设置」页逐行自动保存);`alert` = 整行标红(新建表单里时刻待重选)。 */
export type RowState = { status?: SaveStatus; error?: string; onRetry?: () => void; alert?: boolean }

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
              <Select size="sm" hideLabel label="几点" placeholder="请选择时刻" value={plan().time || undefined} options={timeOptions(plan().time)} onChange={(time) => setPlan({ time })} />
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
        <SettingRow title="完成后通知我" {...state("notify")} control={<Switch checked={props.draft.notify} onChange={(notify) => notify !== props.draft.notify && props.onChange({ notify }, "notify")} />} />
      </Show>
    </>
  )
}
