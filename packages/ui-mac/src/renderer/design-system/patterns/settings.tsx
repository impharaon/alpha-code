// SettingGroup / SettingRow:设置页的分组卡与行。没有「保存」按钮 —— 改动由设置 store 串行提交,
// 行尾只显示这一行自己的保存状态;失败只标红这一行并给重试,其他行照常可改。
import { children, createUniqueId, Match, Show, Switch, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { Button } from "../primitives/button"
import { SettingRowLabelContext, type SettingRowLabel } from "../primitives/toggles"

export type SaveStatus = "idle" | "saving" | "saved" | "error"

/**
 * 分组卡的正文形态:`rows` = 一行一行的 SettingRow(默认);`padded` = 卡内留白,放表单、图表、额度条;
 * `bare` = 内容自带卡片外框(DataTable),标题下面不再套一层卡,避免卡中卡。
 */
export type SettingGroupBody = "rows" | "padded" | "bare"

export function SettingGroup(props: { title?: string; actions?: JSX.Element; body?: SettingGroupBody; children: JSX.Element }) {
  const id = createUniqueId()
  return (
    <section class={props.title ? "sg-group" : "sg-group untitled"} aria-labelledby={props.title ? `sg-${id}` : undefined}>
      <Show when={props.title}>
        <h3 class="sg-title" id={`sg-${id}`}>
          {props.title}
          <Show when={props.actions}>
            <span class="acts">{props.actions}</span>
          </Show>
        </h3>
      </Show>
      <Switch fallback={<div class="sg">{props.children}</div>}>
        <Match when={props.body === "padded"}>
          <div class="sg padded">{props.children}</div>
        </Match>
        <Match when={props.body === "bare"}>{props.children}</Match>
      </Switch>
    </section>
  )
}

export function SettingRow(props: {
  title: string
  description?: JSX.Element
  /** 行首图标或品牌标(32px)。 */
  lead?: JSX.Element
  /** 行首小图标(14px,弱色);长列表的紧凑行用它,不用 32px 的 lead。 */
  icon?: IconName
  /** 紧凑行(40px 高):长列表(例如工具清单)一屏多放几行。 */
  compact?: boolean
  /** 标题后的标记(例如「按次计费」)。 */
  badge?: JSX.Element
  /** 只读值(右侧灰字)。 */
  value?: JSX.Element
  /** 右侧控件。 */
  control?: JSX.Element
  status?: SaveStatus
  /** status 为 error 时显示的原因。 */
  error?: string
  onRetry?: () => void
  nested?: boolean
  /** 整行标红(例如服务商密钥被拒):原因与修复按钮由行自己给出,不占保存状态位。 */
  alert?: boolean
}) {
  const id = createUniqueId()
  // 说明只解析一次:既要渲染,又要决定行内控件的 aria-describedby 指不指向它。
  const description = children(() => props.description)
  // 行内开关没有自己的名字时以行标题为名,行说明落到它的 aria-describedby(#1941)。
  const label: SettingRowLabel = {
    titleId: `sr-${id}`,
    get descriptionId() {
      return description() ? `srd-${id}` : undefined
    },
  }
  return (
    <div
      class={["sr-row", props.compact ? "compact" : "", props.nested ? "nested" : "", props.status === "error" || props.alert ? "is-error" : ""].filter(Boolean).join(" ")}
      role="group"
      aria-labelledby={`sr-${id}`}
      data-save={props.status ?? "idle"}
    >
      <Show when={props.lead}>
        <span class="lead">{props.lead}</span>
      </Show>
      <Show when={props.icon}>{(icon) => <Icon name={icon()} size={14} class="ic" />}</Show>
      <div class="l">
        <div class="t" id={`sr-${id}`}>
          {props.title}
          {props.badge}
        </div>
        <Show when={description()}>
          <div class="s" id={`srd-${id}`}>
            {description()}
          </div>
        </Show>
      </div>
      <div class="r">
        <span aria-live="polite" class="save-slot">
          <Switch>
            <Match when={props.status === "saving"}>
              <span class="save">
                <Icon name="loader" size={12} class="spin" />
                正在保存
              </span>
            </Match>
            <Match when={props.status === "saved"}>
              <span class="save ok">
                <Icon name="check" size={12} />
                已保存
              </span>
            </Match>
            <Match when={props.status === "error"}>
              <span class="save err">
                <Icon name="circle-alert" size={12} />
                {props.error ?? "保存失败"}
              </span>
            </Match>
          </Switch>
        </span>
        <Show when={props.status === "error" && props.onRetry}>
          {(retry) => (
            <Button size="xs" variant="secondary" icon="refresh" onClick={() => retry()()}>
              重试
            </Button>
          )}
        </Show>
        <Show when={props.value}>
          <span class="val">{props.value}</span>
        </Show>
        <SettingRowLabelContext.Provider value={label}>{props.control}</SettingRowLabelContext.Provider>
      </div>
    </div>
  )
}
