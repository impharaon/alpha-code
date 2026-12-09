// CodePuppyOnboarding — first-run welcome (新外壳稿 #onboarding): the puppy mark, a 3-step progress
// (登录账号 → 选择模型 → 打开第一个项目) and a 继续 / 跳过 CTA, so new users no longer land on a
// bare empty state. Shown until dismissed (a localStorage flag); the steps reflect REAL auth state
// (logged-in flips step 1 to done). Mounted as a route-agnostic AppInterface child like CodePuppyHome.

import { Dialog as KDialog } from "@kobalte/core/dialog"
import { createEffect, createSignal, onCleanup, onMount, Show } from "solid-js"
import type { AuthState } from "../../preload/types"
import { t } from "../i18n"
import { subscribeAuthState } from "../auth-recovery"
import { requestComposer } from "../stores/composer-channel"
import { enterModal } from "./modal-presence"
import brandMark from "../brand/brand-mark.png"
import { Button } from "./Button"
import "./onboarding.css"

const DONE_KEY = "codepuppy.onboarding.done"

export function CodePuppyOnboarding() {
  const [dismissed, setDismissed] = createSignal(localStorage.getItem(DONE_KEY) === "1")
  const [auth, setAuth] = createSignal<AuthState>({ status: "logged-out", mode: "byok" })
  onMount(() => {
    const unsub = subscribeAuthState(setAuth)
    onCleanup(unsub)
  })
  // 开着时声明强模态:右栏的原生预览层让位,不盖在引导卡上。
  createEffect(() => {
    if (!dismissed()) onCleanup(enterModal())
  })
  const loggedIn = () => auth().status === "logged-in"
  let card: HTMLDivElement | undefined
  const finish = () => {
    try {
      localStorage.setItem(DONE_KEY, "1")
    } catch {}
    setDismissed(true)
  }
  // Primary CTA drives the active step: signed-out → start login (step 1); signed-in → finish onboarding
  // and open the home composer's model picker (step 2, #1947 — the step the card says is in progress).
  // With no workspace yet the composer's single "open model picker" path asks for one first (same as its chip).
  const primary = () => {
    if (!loggedIn()) {
      void window.api.auth.start()
      return
    }
    finish()
    requestComposer("openModelPicker", { kind: "home" })
  }
  return (
    <Show when={!dismissed()}>
      {/* U12:引导卡是模态对话框 —— 读屏读得出它是什么,Tab 不会跑到遮罩后面看不见的页面上。
          Esc 收起并记住(同「跳过」);点遮罩不收,免得误点丢掉引导。 */}
      <KDialog open modal>
        <KDialog.Portal>
          <div class="a-ui a-ob" data-codepuppy-onboarding>
            {/* 默认焦点放在卡片本身(中性元素):窗口一启动就在前台,误触的 Enter 不该落在「登录」上发起登录。 */}
            <KDialog.Content
              class="a-ob-card"
              aria-modal="true"
              ref={card}
              onOpenAutoFocus={(event) => {
                event.preventDefault()
                // 等焦点圈起来之后再落到卡片上:圈子记住它,焦点往外跑时就拉回这里。
                queueMicrotask(() => card?.focus())
              }}
              onEscapeKeyDown={(event) => {
                event.preventDefault()
                finish()
              }}
              onInteractOutside={(event) => event.preventDefault()}
            >
              <img class="a-ob-mark" src={brandMark} alt="" />
              <KDialog.Title as="h3" class="a-ob-title">
                {t("codepuppy.onboarding.title")}
              </KDialog.Title>
              <KDialog.Description as="p" class="a-ob-sub">
                {t("codepuppy.onboarding.subtitle")}
              </KDialog.Description>
              <div class="a-ob-steps">
                <div class="a-ob-step" classList={{ done: loggedIn(), now: !loggedIn() }}>
                  <span class="a-ob-n">
                    <Show when={loggedIn()} fallback={<>1</>}>
                      <svg class="a-ic a-ic-sm" viewBox="0 0 24 24">
                        <path d="M20 6L9 17l-5-5" />
                      </svg>
                    </Show>
                  </span>
                  {t("codepuppy.onboarding.signIn")}
                  <span class="a-ob-status" classList={{ accent: !loggedIn() }}>{loggedIn() ? t("codepuppy.onboarding.done") : t("codepuppy.onboarding.inProgress")}</span>
                </div>
                <div class="a-ob-step" classList={{ now: loggedIn() }}>
                  <span class="a-ob-n">2</span>
                  {t("codepuppy.onboarding.chooseModel")}
                  <Show when={loggedIn()}>
                    <span class="a-ob-status accent">{t("codepuppy.onboarding.inProgress")}</span>
                  </Show>
                </div>
                <div class="a-ob-step">
                  <span class="a-ob-n">3</span>
                  {t("codepuppy.onboarding.openFirstProject")}
                </div>
              </div>
              <Button variant="primary" size="lg" block onClick={primary}>
                {loggedIn() ? t("codepuppy.onboarding.continue") : t("codepuppy.onboarding.login")}
              </Button>
              <button type="button" class="a-ob-skip" onClick={finish}>
                {t("codepuppy.onboarding.skipByok")}
              </button>
            </KDialog.Content>
          </div>
        </KDialog.Portal>
      </KDialog>
    </Show>
  )
}
