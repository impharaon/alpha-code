// 横切组件:StatusIndicator(七态闭集)、Skeleton、AsyncBoundary(四态 + 短等待静默)。
import { createEffect, createMemo, createSignal, Match, onCleanup, Show, Switch, type JSX } from "solid-js"
import { QUIET_LOADING_MS, readStatus, STATUS_LABEL, type AsyncState, type Status } from "./contracts"
import { Icon } from "./icons"
import { Button } from "./primitives/button"

/**
 * 状态指示:dot = 圆点 + 文字;pill = 胶囊底;only = 只有圆点(文字仍给读屏)。
 * 运行时收到闭集外的值(IPC 漂移)显示为失败并带原值,不静默上色。
 */
export function StatusIndicator(props: { status: Status; label?: string; variant?: "dot" | "pill" | "only" }) {
  const read = () => readStatus(props.status)
  const text = () => props.label ?? (read().unknown === undefined ? STATUS_LABEL[read().status] : `未知状态:${read().unknown}`)
  return (
    <span
      class={["ui-status", read().status, props.variant === "pill" ? "pill" : "", props.variant === "only" ? "only" : ""].filter(Boolean).join(" ")}
      data-status={read().status}
      aria-label={props.variant === "only" ? text() : undefined}
    >
      <span class="d" aria-hidden="true" />
      <span class="lbl">{text()}</span>
    </span>
  )
}

export function Skeleton(props: { width?: string; height?: string; lines?: number }) {
  const lines = () => Array.from({ length: props.lines ?? 1 }, (_, i) => i)
  return (
    <span class="ui-skel-stack" aria-hidden="true">
      {lines().map((i) => (
        <span class="ui-skel" style={{ width: i === lines().length - 1 && lines().length > 1 ? "60%" : (props.width ?? "100%"), height: props.height ?? "12px" }} />
      ))}
    </span>
  )
}

/**
 * 四态边界。loading 先静默 QUIET_LOADING_MS,仍未结束才显示骨架(短等待不闪);error 显示原因与可选重试;
 * empty 只表示当前结果为空;ready 交给 children,并且始终画当前值:ready 期间值换了(重取、推送)就按新值重画,
 * 同一个值反复读不重画。loading 不渲染上一次的数据。
 */
export function AsyncBoundary<T>(props: {
  state: AsyncState<T>
  children: (value: T) => JSX.Element
  empty?: JSX.Element
  skeleton?: JSX.Element
  /** 测试与特殊场景可调;默认 QUIET_LOADING_MS。 */
  quietMs?: number
}) {
  const [showSkeleton, setShowSkeleton] = createSignal(false)
  const ready = createMemo<{ value: T } | undefined>(
    () => (props.state.phase === "ready" ? { value: props.state.value } : undefined),
    undefined,
    { equals: (previous, next) => previous === next || (previous !== undefined && next !== undefined && previous.value === next.value) },
  )
  createEffect(() => {
    if (props.state.phase !== "loading") return setShowSkeleton(false)
    setShowSkeleton(false)
    const timer = setTimeout(() => setShowSkeleton(true), props.quietMs ?? QUIET_LOADING_MS)
    onCleanup(() => clearTimeout(timer))
  })
  return (
    <Switch>
      <Match when={props.state.phase === "loading"}>
        <Show when={showSkeleton()}>
          <div class="ui-async-loading" aria-busy="true" data-phase="loading">
            {props.skeleton ?? <Skeleton lines={3} />}
          </div>
        </Show>
      </Match>
      <Match when={props.state.phase === "empty"}>
        <div data-phase="empty">{props.empty}</div>
      </Match>
      <Match when={props.state.phase === "error" && props.state}>
        {(error) => (
          <div class="ui-notice error" role="alert" data-phase="error">
            <Icon name="circle-alert" />
            <span class="tx">{error().message}</span>
            <Show when={error().retry}>
              {(retry) => (
                <span class="acts">
                  <Button size="sm" variant="secondary" icon="refresh" onClick={() => retry()()}>
                    重试
                  </Button>
                </span>
              )}
            </Show>
          </div>
        )}
      </Match>
      <Match when={ready()} keyed>
        {(current) => props.children(current.value)}
      </Match>
    </Switch>
  )
}
