// SessionElicitationCard —— I-01:MCP 服务端要用户输入(表单模式逐字段填,网址模式去浏览器里完成)。交互照上游 packages/app 的
// SessionElicitationDock:提交 / 拒绝 / 暂不处理三个出口,回复在途时按钮不可点,一个不回的请求 30 秒后把卡还给用户。外观沿用提问卡。
// 纯呈现:请求与回复通道都从 props 进来。

import { createMemo, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js"
import type { ElicitationField, McpElicitationReply, McpElicitationRequest } from "../../../engine-adapter/contract/elicitation"
import { t } from "../../i18n"
import { elicitationAnswer, elicitationComplete, elicitationDraft, elicitationFieldValid, type ElicitationDraft } from "./session-dock-core"

/** 一次回复迟迟不回,过了这么久把卡还给用户(与上游 ELICITATION_REQUEST_TIMEOUT_MS 同值)。 */
export const ELICITATION_REQUEST_TIMEOUT_MS = 30_000

const INPUT_TYPES = { email: "email", uri: "url", date: "date", "date-time": "datetime-local" } as const

export function SessionElicitationCard(props: {
  request: McpElicitationRequest
  reply: (reply: McpElicitationReply) => Promise<void>
  openLink: (url: string) => void
}) {
  const [draft, setDraft] = createSignal<ElicitationDraft>(elicitationDraft(props.request.fields))
  const [sending, setSending] = createSignal(false)
  const [failed, setFailed] = createSignal(false)
  const complete = createMemo(() => elicitationComplete(props.request.fields, draft()))
  const urlMode = () => props.request.fields.every((field) => field.type === "external")
  const set = (key: string, value: string | boolean | readonly string[]) => setDraft((previous) => ({ ...previous, [key]: value }))
  const labelID = (field: ElicitationField) => `codepuppy-elicitation-${props.request.id}-${field.key}`

  let attempt = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  onCleanup(() => clearTimeout(timer))
  const send = (reply: McpElicitationReply) => {
    if (sending()) return
    const mine = ++attempt
    setSending(true)
    setFailed(false)
    const giveBack = () => {
      if (mine !== attempt) return
      attempt++
      clearTimeout(timer)
      setSending(false)
      setFailed(true)
    }
    timer = setTimeout(giveBack, ELICITATION_REQUEST_TIMEOUT_MS)
    // 成功后卡由上层撤下;失败或超时把卡还给用户,草稿不丢。
    props.reply(reply).then(() => mine === attempt && clearTimeout(timer), giveBack)
  }

  return (
    <section
      class="a-swk-card a-swk-question"
      data-codepuppy-session-elicitation={props.request.id}
      role="group"
      aria-label={t("codepuppy.session.elicitationTitle", { server: props.request.server })}
    >
      <header class="a-swk-question-head">
        <span class="a-swk-question-kicker">{t("codepuppy.session.elicitationTitle", { server: props.request.server })}</span>
        <Show when={props.request.message}>{(message) => <span class="a-swk-question-text">{message()}</span>}</Show>
      </header>
      <For each={props.request.fields}>
        {(field) => (
          <div class="a-swk-question-item">
            <Show when={field.type !== "boolean" && (field.title || field.description)}>
              <span class="a-swk-question-text" id={labelID(field)}>
                {field.title ?? field.description}
              </span>
            </Show>
            <Switch>
              <Match when={field.type === "external" && field}>
                {(external) => (
                  <div class="a-swk-question-options">
                    <span class="a-swk-question-text">{external().url}</span>
                    <button type="button" class="a-swk-btn" disabled={sending()} onClick={() => {
                      const url = external().url
                      if (!URL.canParse(url)) return
                      const protocol = new URL(url).protocol
                      if (protocol === "http:" || protocol === "https:") props.openLink(url)
                    }}>
                      {t("codepuppy.session.elicitationOpen")}
                    </button>
                  </div>
                )}
              </Match>
              <Match when={field.type === "boolean" && field}>
                {(flag) => (
                  <label class="a-swk-question-text">
                    <input
                      type="checkbox"
                      checked={draft()[flag().key] === true}
                      disabled={sending()}
                      onChange={(event) => set(flag().key, event.currentTarget.checked)}
                    />{" "}
                    {flag().title ?? flag().description ?? flag().key}
                  </label>
                )}
              </Match>
              <Match when={field.type === "multiselect" && field}>
                {(multi) => (
                  <div class="a-swk-question-options" role="group" aria-labelledby={labelID(multi())}>
                    <For each={multi().options}>
                      {(option) => {
                        const picked = () => (draft()[multi().key] as readonly string[] | undefined) ?? []
                        return (
                          <label class="a-swk-question-text">
                            <input
                              type="checkbox"
                              checked={picked().includes(option.value)}
                              disabled={sending()}
                              onChange={(event) =>
                                set(
                                  multi().key,
                                  event.currentTarget.checked
                                    ? [...picked(), option.value]
                                    : picked().filter((value) => value !== option.value),
                                )
                              }
                            />{" "}
                            {option.label}
                          </label>
                        )
                      }}
                    </For>
                  </div>
                )}
              </Match>
              <Match when={field.type === "string" && field.options?.length ? field : undefined}>
                {(choice) => (
                  <select
                    class="a-swk-question-custom"
                    aria-labelledby={labelID(choice())}
                    value={(draft()[choice().key] as string | undefined) ?? ""}
                    disabled={sending()}
                    onChange={(event) => set(choice().key, event.currentTarget.value)}
                  >
                    <option value="">{t("codepuppy.session.elicitationSelect")}</option>
                    <For each={choice().options}>{(option) => <option value={option.value}>{option.label}</option>}</For>
                  </select>
                )}
              </Match>
              <Match when={(field.type === "string" || field.type === "number" || field.type === "integer") && field}>
                {(input) => {
                  const value = () => (draft()[input().key] as string | undefined) ?? ""
                  const field = input()
                  return (
                    <>
                      <input
                        class="a-swk-question-custom"
                        aria-labelledby={labelID(field)}
                        type={field.type === "string" ? (field.format ? INPUT_TYPES[field.format] : "text") : "number"}
                        step={field.type === "integer" ? 1 : field.type === "number" ? "any" : undefined}
                        placeholder={field.type === "string" ? field.placeholder : undefined}
                        value={value()}
                        disabled={sending()}
                        aria-invalid={value().trim() !== "" && !elicitationFieldValid(field, value())}
                        onInput={(event) => set(field.key, event.currentTarget.value)}
                      />
                      <Show when={value().trim() !== "" && !elicitationFieldValid(field, value())}>
                        <p class="a-swk-question-error">{t("codepuppy.session.elicitationInvalid")}</p>
                      </Show>
                    </>
                  )
                }}
              </Match>
            </Switch>
            <Show when={field.title && field.description}>
              <p class="a-swk-question-text">{field.description}</p>
            </Show>
          </div>
        )}
      </For>
      <div class="a-swk-question-actions">
        <button
          type="button"
          class="a-swk-btn a-swk-btn--primary"
          disabled={sending() || !complete()}
          onClick={() => send({ action: "accept", content: elicitationAnswer(props.request.fields, draft()) })}
        >
          {urlMode() ? t("codepuppy.session.elicitationDone") : t("codepuppy.session.elicitationSubmit")}
        </button>
        <button type="button" class="a-swk-btn" disabled={sending()} onClick={() => send({ action: "decline" })}>
          {t("codepuppy.session.elicitationDecline")}
        </button>
        <button type="button" class="a-swk-btn" disabled={sending()} onClick={() => send({ action: "cancel" })}>
          {t("codepuppy.session.elicitationDismiss")}
        </button>
      </div>
      <Show when={failed()}>
        <p class="a-swk-question-error" role="alert">
          {t("codepuppy.session.elicitationFailed")}
        </p>
      </Show>
    </section>
  )
}
