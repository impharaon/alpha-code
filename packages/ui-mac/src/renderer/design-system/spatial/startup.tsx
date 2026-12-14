// StartupScreen(0.3.7 样张 #startup-screen / #startup-failed):打开应用到工作台出现的唯一一屏,启动引导与引擎连接门共用。
// 底色与顶栏拖拽区同 AppShell,就绪后工作台原地出现,不跳;44×44 品牌图外一圈发丝线缓慢起伏,不发光、不报假进度。
// 失败时同一屏换成标题、可选一行(远程引擎地址)与恢复动作。品牌图地址由调用方给(设计系统不导入品牌资源)。
import { Show, type JSX } from "solid-js"

export function StartupScreen(props: {
  /** 品牌图地址。 */
  mark: string
  /** 启动中的一句状态。 */
  label?: string
  /** 失败态:换成标题、可选的一行与动作。 */
  failed?: boolean
  title?: string
  detail?: string
  actions?: JSX.Element
}) {
  return (
    <div class="ui-startup" classList={{ "is-failed": props.failed === true }} role={props.failed ? "alert" : "status"} aria-live="polite">
      <div class="tb" aria-hidden="true" />
      <div class="mark">
        <img src={props.mark} alt="" width={44} height={44} />
      </div>
      <Show when={props.failed} fallback={<div class="lbl">{props.label}</div>}>
        <div class="title">{props.title}</div>
        <Show when={props.detail}>{(detail) => <div class="lbl err">{detail()}</div>}</Show>
        <div class="acts">{props.actions}</div>
      </Show>
    </div>
  )
}
