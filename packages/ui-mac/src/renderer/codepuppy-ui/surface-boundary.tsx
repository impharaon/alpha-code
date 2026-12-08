// SurfaceBoundary — Code Puppy-only fatal surface recovery. A crash is admitted once with a stable
// renderer crashID; main turns it into one process-local incident and returns only the safe #434 DTO.
// The failed region never reloads on its own or swaps to a legacy surface; the user can re-render the same
// Code Puppy region (Solid ErrorBoundary reset) from the inline notice or the Recovery overlay (UX-07).
import { ErrorBoundary, type JSX } from "solid-js"
import type { SurfaceId } from "../../shared/codepuppy-surfaces"
import { admitSurfaceRecovery } from "./RuntimeRecoveryHost"
import { Button } from "../design-system"
import { t } from "../i18n"
import "./codepuppy-boundary.css"

export function SurfaceBoundary(props: { surface: SurfaceId; children: JSX.Element }) {
  return (
    <ErrorBoundary
      fallback={(_error, reset) => {
        admitSurfaceRecovery(
          window.api.surfaces.reportFailure({ crashID: globalThis.crypto.randomUUID(), surface: props.surface }),
          reset,
        )
        return (
          <div class="a-ui a-boundary a-boundary--surface" data-codepuppy-surface-error="isolated" role="status">
            <span class="a-boundary-name">{t("codepuppy.error.surfaceStopped")}</span>
            <span class="a-boundary-msg">{t("codepuppy.error.recoveryPrompt")}</span>
            <Button size="sm" onClick={reset}>
              {t("codepuppy.error.reloadRegion")}
            </Button>
          </div>
        )
      }}
    >
      {props.children}
    </ErrorBoundary>
  )
}
