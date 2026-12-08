import { Show, createEffect, createSignal, onCleanup } from "solid-js"
import { RECOVERY_ACTIONS, type RecoveryActionResult, type RecoveryIncidentWire } from "../../shared/recovery"
import { enterModal } from "./modal-presence"
import { RecoverySurface } from "./RecoverySurface"

const [incident, setIncident] = createSignal<RecoveryIncidentWire>()
const [pending, setPending] = createSignal(false)
const [unavailable, setUnavailable] = createSignal(false)
/** 出错那一块的「重新加载」(Solid ErrorBoundary 的 reset);引擎类恢复没有。 */
const [reloadRegion, setReloadRegion] = createSignal<() => void>()

/**
 * Surface boundaries admit one promise into the sole runtime Recovery mount, together with the way to
 * re-render the failed region (UX-07: the overlay offers 重新加载此区域 / 关闭 instead of trapping the user).
 */
export function admitSurfaceRecovery(started: Promise<RecoveryIncidentWire>, reload?: () => void) {
  setPending(true)
  setUnavailable(false)
  setIncident(undefined)
  setReloadRegion(() => reload)
  void started.then(
    (wire) => {
      setIncident(wire)
      setPending(false)
    },
    () => {
      setPending(false)
      setUnavailable(true)
    },
  )
}

function closeRecovery() {
  setIncident(undefined)
  setPending(false)
  setUnavailable(false)
}

/**
 * The sole runtime Recovery mount. Main sends opaque incidents; the host never renders raw faults.
 * `onHome`:窗口给的「回到首页」(离开出错的页面);界面出错时恢复页给它,与「重新加载此区域 / 关闭」并列。
 */
export function RuntimeRecoveryHost(props: { onHome?: () => void } = {}) {
  onCleanup(
    window.api.recovery.onIncident((wire) => {
      setPending(false)
      setUnavailable(false)
      setReloadRegion(undefined)
      setIncident(wire)
    }),
  )
  const shown = () => pending() || unavailable() || incident()
  // 盖满窗口的恢复页是强模态:右栏的原生预览层让位。
  createEffect(() => {
    if (shown()) onCleanup(enterModal())
  })

  const applied = (result: RecoveryActionResult) => {
    if (!result.ok) return
    if (result.action === RECOVERY_ACTIONS.retryFailureSave) {
      const current = incident()
      if (!current) return
      setIncident({ ...current, plan: { ...current.plan, actions: [], retryable: false } })
      return
    }
    setIncident(undefined)
  }

  return (
    <Show when={shown()}>
      <RecoverySurface
        pending={pending()}
        unavailable={unavailable()}
        incident={incident()}
        submit={(incident, action) => window.api.recovery.submit({ incident, action })}
        onApplied={applied}
        onReload={
          reloadRegion()
            ? () => {
                const reload = reloadRegion()
                setReloadRegion(undefined)
                closeRecovery()
                reload?.()
              }
            : undefined
        }
        onHome={
          reloadRegion() && props.onHome
            ? () => {
                const reload = reloadRegion()
                setReloadRegion(undefined)
                closeRecovery()
                props.onHome?.()
                // 换到首页后那一块重新渲染新页面,不留出错时的提示。
                reload?.()
              }
            : undefined
        }
        onClose={closeRecovery}
      />
    </Show>
  )
}
