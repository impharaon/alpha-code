// AddProvider — the "添加供应商 / 接入其它服务" two-step flow, rendered as an overlay over the model
// picker popover (ADR-016: alpha owns this UI). Step 1: pick a known provider (filled from the catalog —
// user only pastes a Key) or "接入其它服务" (any OpenAI / Anthropic-compatible remote service: address +
// key + model ids). Step 2: configure + 测试连接 (1-token chat) + 保存. Save → preset keys go to alpha's
// encrypted keychain (providers.setKey); other services go through providers.add: key → keychain, the
// definition → main's truth file (`<appData>/codepuppy-state/custom-providers/<env>.json`, a place the
// engine tree cannot write — `#1391` / `#1392`), then that IPC awaits the shared sidecar respawn so the
// new provider enters enabled_providers and the egress allowlist before the picker refreshes the real
// model.list. Config-driven.
//
// `#1397` closed the "fill in your own address" half while its records still lived in codepuppy.jsonc (a file
// the fenced engine can rewrite, so the egress fence refused to trust the address). `#1392` reopened it on
// the truth file. Address admission at save time is the SAME predicate the egress fence uses (main
// classifyBaseUrl): an address the fence would refuse (http://, localhost / 127.0.0.1, …) is refused here
// with a plain-language reason (`codepuppy.provider.address.*`) instead of "added but cannot send".
// Judged in the composer-model component cases under test-component/ (the reopened submit path really
// reaches providers.add and the truth file; catalog key entry unchanged). Keep this file free of the
// canonical picker's module name: the REQ-090 takeover ratchet scans renderer sources for it as text.

import { createEffect, createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js"
import type { CodePuppyModelCatalog, ByokProvider, ProviderAddressRejection, ProviderKeyStatus, ProviderResult } from "../../../../ext/host/shared/codepuppy-model-types"
import { t } from "../i18n"
import { BrandIcon } from "./brand-icon"
import { Dialog } from "./Dialog"
import { Button } from "./Button"
import { Input } from "./Input"
import "./model-picker-custom-service.css"
import { setCustomServiceOpen } from "./custom-service-state"

/** main 拒绝地址时带的类别 → 用户语言的原因(与出网围栏同一个判据函数给出的类别,`#1392`)。无类别 ⇒ undefined,用原文。 */
const ADDRESS_REJECTION_KEY: Record<ProviderAddressRejection, Parameters<typeof t>[0]> = {
  "invalid-url": "codepuppy.provider.address.invalidUrl",
  "not-https": "codepuppy.provider.address.notHttps",
  loopback: "codepuppy.provider.address.loopback",
  "host-shape": "codepuppy.provider.address.hostShape",
  port: "codepuppy.provider.address.port",
}
function addressRejectionText(result: ProviderResult): string | undefined {
  if (result.ok || !result.code) return undefined
  const key = ADDRESS_REJECTION_KEY[result.code]
  return key ? t(key) : undefined
}

function slug(s: string): string {
  return (
    s
      .toLowerCase()
      .replace(/[^a-z0-9._-]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 63) || "custom"
  )
}

export function AddProvider(props: {
  catalog: CodePuppyModelCatalog | null
  onClose: () => void
  /** 「接入其它服务」对话框关掉(取消 / 保存)之后:发起它的弹层随之关闭。 */
  onCustomClosed?: () => void
  onSaved?: () => void
  /** When set, open straight into this provider's config form (e.g. clicking a 需 Key BYOK row). */
  initialId?: string
  /** Per-provider key state (drives 已配置 / 替换 / 移除 for a provider that already has a key). */
  keyStatus?: ProviderKeyStatus
}) {
  const [sel, setSel] = createSignal<ByokProvider | "custom" | null>(null) // null = step 1 (preset list)
  const [name, setName] = createSignal("")
  const [compat, setCompat] = createSignal<"openai" | "anthropic">("openai")
  const [baseURL, setBaseURL] = createSignal("")
  const [apiKey, setApiKey] = createSignal("")
  const [showKey, setShowKey] = createSignal(false)
  const [models, setModels] = createSignal<string[]>([])
  const [modelInput, setModelInput] = createSignal("")
  const [test, setTest] = createSignal<{ s: "idle" | "testing" | "ok" | "err"; msg: string }>({ s: "idle", msg: "" })
  const [saving, setSaving] = createSignal(false)
  const [error, setError] = createSignal("")

  const presets = createMemo<ByokProvider[]>(() => {
    const cat = props.catalog
    if (!cat) return []
    const byId = new Map(cat.byokProviders.map((p) => [p.id, p]))
    return cat.presetIds.map((id) => byId.get(id)).filter((p): p is ByokProvider => Boolean(p))
  })

  const isCustom = () => sel() === "custom"
  // 「接入其它服务」是对话框(冻结稿 `#hub-custom-service`);只有目录内供应商的填 Key 表单留在选择器里。
  const inForm = () => sel() !== null && sel() !== "custom"
  createEffect(() => setCustomServiceOpen(isCustom()))
  onCleanup(() => setCustomServiceOpen(false))
  // Key state for the provider currently open in the form (preset only; a fresh custom has none yet).
  const currentStatus = createMemo(() => {
    const s = sel()
    if (!s || s === "custom") return undefined
    return props.keyStatus?.[(s as ByokProvider).id]
  })
  const title = () => (inForm() ? (sel() as ByokProvider).name : t("codepuppy.provider.addTitle"))

  function openPreset(p: ByokProvider) {
    setSel(p)
    setName(p.name)
    setCompat(p.compat)
    setBaseURL(p.baseURL)
    setModels([...p.models])
    setApiKey("")
    setShowKey(false)
    setTest({ s: "idle", msg: "" })
    setError("")
  }
  function openCustom() {
    setSel("custom")
    setName("")
    setCompat("openai")
    setBaseURL("")
    setModels([])
    setApiKey("")
    setShowKey(false)
    setTest({ s: "idle", msg: "" })
    setError("")
  }
  // Opened to configure a specific provider (a 需 Key row) → jump straight to its form.
  onMount(() => {
    const id = props.initialId
    if (!id) return
    const p = props.catalog?.byokProviders.find((x) => x.id === id)
    if (p) openPreset(p)
  })
  let backBtn: HTMLButtonElement | undefined
  // 二级页滑入后焦点落在「返回」上:键盘用户能立刻 Esc / 回车退回,Esc 也一定落在本页的处理器里。
  onMount(() => queueMicrotask(() => backBtn?.isConnected && backBtn.focus()))
  function closeCustom() {
    setSel(null)
    setError("")
    props.onCustomClosed?.()
  }
  function back() {
    if (inForm()) {
      setSel(null)
      setError("")
    } else props.onClose()
  }
  function addModel() {
    const v = modelInput().trim()
    if (v && !models().includes(v)) setModels([...models(), v])
    setModelInput("")
  }

  async function runTest() {
    if (!baseURL() || !apiKey() || models().length === 0) {
      setTest({ s: "err", msg: t("codepuppy.provider.testIncomplete") })
      return
    }
    setTest({ s: "testing", msg: "" })
    const r = await window.api.providers.test({
      compat: compat(),
      baseURL: baseURL(),
      apiKey: apiKey(),
      model: models()[0],
    })
    if (r.ok) setTest({ s: "ok", msg: t("codepuppy.provider.testConnected", { ms: r.ms }) })
    else setTest({ s: "err", msg: r.reason })
  }

  async function save() {
    setError("")
    if (!name().trim()) {
      setError(t("codepuppy.provider.nameRequired"))
      return
    }
    if (models().length === 0) {
      setError(t("codepuppy.provider.modelRequired"))
      return
    }
    const id = isCustom() ? slug(name()) : (sel() as ByokProvider).id
    // Empty key on an already-configured provider = keep the existing key (don't overwrite). Only
    // require a key when none is configured yet.
    if (!apiKey().trim()) {
      if (currentStatus()?.configured) {
        props.onSaved?.()
        props.onClose()
        return
      }
      setError(t("codepuppy.provider.keyRequired"))
      return
    }
    setSaving(true)
    // Catalog presets: the key goes to alpha's encrypted keychain (the catalog already defines
    // baseURL/models; buildCodePuppyModelConfig injects the node from keychain→env). Other services:
    // key → keychain, definition → main's truth file (`#1392`); main answers with a `code` when the
    // address itself is refused, and that code is what we say in the user's language.
    const r = isCustom()
      ? await window.api.providers.add({
          id,
          name: name(),
          compat: compat(),
          baseURL: baseURL(),
          apiKey: apiKey(),
          models: models(),
        })
      : await window.api.providers.setKey(id, apiKey())
    setSaving(false)
    if (r.ok) {
      props.onSaved?.()
      if (isCustom()) props.onCustomClosed?.()
      props.onClose()
    } else setError(addressRejectionText(r) ?? r.reason)
  }

  // Remove the stored key. Config keys are removed via opencode.jsonc; env keys can't be touched from
  // here (they live in codepuppy.env) — tell the user where to clear them.
  async function removeKey() {
    const s = sel()
    if (!s || s === "custom") return
    const p = s as ByokProvider
    const src = currentStatus()?.source
    if (src === "env") {
      setError(t("codepuppy.provider.removeEnvKey", { key: p.keyEnv }))
      return
    }
    setSaving(true)
    // keychain is the normal store; "config" is a legacy inline key in opencode.jsonc.
    const r = src === "config" ? await window.api.providers.remove(p.id) : await window.api.providers.removeKey(p.id)
    setSaving(false)
    if (r.ok) {
      props.onSaved?.()
      props.onClose()
    } else setError(r.reason)
  }

  return (
    <>
    <div
      class="a-mpa"
      onClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        // #1476:二级页里 Esc 先退一级(表单 → 供应商列表 → 模型列表),不整个关掉菜单。
        if (e.key !== "Escape") return
        e.preventDefault()
        e.stopPropagation()
        back()
      }}
    >
      <div class="a-mpa-head">
        <button ref={backBtn} class="a-mpa-back" onClick={back} aria-label={t("codepuppy.common.back")}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path d="m15 18-6-6 6-6" />
          </svg>
        </button>
        <span class="a-mpa-title">{title()}</span>
      </div>

      <div class="a-mpa-body">
        {/* Step 1 — choose provider */}
        <Show when={!inForm()}>
          <p class="a-mpa-hint">{t("codepuppy.provider.intro")}</p>
          <For each={presets()}>
            {(p) => (
              <button class="a-mpa-preset" onClick={() => openPreset(p)}>
                <BrandIcon brand={p.brand} size="lg" />
                <span class="a-mpa-pn">
                  <span class="nm">{p.name}</span>
                  <span class="sb">{t("codepuppy.provider.presetHint", { compat: p.compat === "anthropic" ? t("codepuppy.provider.anthropicCompatible") : t("codepuppy.provider.openaiCompatible") })}</span>
                </span>
                <Show when={props.keyStatus?.[p.id]?.configured}>
                  <span class="a-mpa-pstate">{t("codepuppy.provider.configured")}</span>
                </Show>
                <Chevron />
              </button>
            )}
          </For>
          <button class="a-mpa-preset custom" data-codepuppy-custom-endpoint-entry="" onClick={openCustom}>
            <BrandIcon size="lg" />
            <span class="a-mpa-pn">
              <span class="nm">{t("codepuppy.provider.otherEndpoint")}</span>
              <span class="sb">{t("codepuppy.provider.compatibleSummary")}</span>
            </span>
            <Chevron />
          </button>
        </Show>

        {/* Step 2 — configure */}
        <Show when={inForm()}>
          <div class="a-mpa-field">
            <label>
              {t("codepuppy.provider.name")} <span class="req">*</span>
            </label>
            <input
              class="a-mpa-input"
              value={name()}
              readOnly
              placeholder={t("codepuppy.provider.namePlaceholder")}
            />
          </div>
          <div class="a-mpa-field">
            <label>{t("codepuppy.provider.compatibility")}</label>
            <div class="a-mpa-compat">
              <div class="opt" aria-pressed={compat() === "openai"}>
                {t("codepuppy.provider.openaiCompatible")}
              </div>
              <div class="opt" aria-pressed={compat() === "anthropic"}>
                {t("codepuppy.provider.anthropicCompatible")}
              </div>
            </div>
          </div>
          <div class="a-mpa-field">
            <label>
              {t("codepuppy.provider.baseUrl")} <span class="req">*</span>
            </label>
            <input
              class="a-mpa-input mono"
              value={baseURL()}
              onInput={(e) => setBaseURL(e.currentTarget.value)}
              placeholder="https://api.example.com/v1"
            />
            <Show when={compat() === "anthropic"}>
              <p class="a-mpa-hint">{t("codepuppy.provider.anthropicUrlHint")}</p>
            </Show>
          </div>
          <div class="a-mpa-field">
            <label>
              {t("codepuppy.provider.apiKey")}
              <Show when={!currentStatus()?.configured}>
                {" "}
                <span class="req">*</span>
              </Show>
              <span class="a-mpa-keytoggle" onClick={() => setShowKey((v) => !v)}>
                {showKey() ? t("codepuppy.provider.hideKey") : t("codepuppy.provider.showKey")}
              </span>
            </label>
            <Show when={currentStatus()?.configured}>
              <div class="a-mpa-keystate">
                <span class="ks-badge">{t("codepuppy.provider.configuredKey", { hint: currentStatus()?.hint ?? "" })}</span>
                <span class="ks-src">
                  {currentStatus()?.source === "keychain"
                    ? t("codepuppy.provider.sourceKeychain")
                    : currentStatus()?.source === "env"
                      ? t("codepuppy.provider.sourceEnv")
                      : t("codepuppy.provider.sourceConfig")}
                </span>
                <Show when={currentStatus()?.source !== "env"}>
                  <button class="ks-remove" onClick={removeKey} disabled={saving()}>
                    {t("codepuppy.common.remove")}
                  </button>
                </Show>
              </div>
            </Show>
            <input
              class="a-mpa-input mono"
              type={showKey() ? "text" : "password"}
              value={apiKey()}
              onInput={(e) => setApiKey(e.currentTarget.value)}
              placeholder={currentStatus()?.configured ? t("codepuppy.provider.keyReplacePlaceholder") : "sk-..."}
            />
            <Show when={currentStatus()?.configured && currentStatus()?.source === "env"}>
              <p class="a-mpa-note">
                {t("codepuppy.provider.envKeyNote", { key: (sel() as ByokProvider).keyEnv })}
              </p>
            </Show>
          </div>
          <div class="a-mpa-field">
            <label>{t("codepuppy.provider.enabledModels", { count: models().length })}</label>
            <div class="a-mpa-modelchips">
              <For each={models()}>{(m) => <span class="a-mpa-mc">{m}</span>}</For>
            </div>
            <p class="a-mpa-note">{t("codepuppy.provider.presetModelsNote")}</p>
          </div>
          <div class="a-mpa-testrow">
            <button class="a-mpa-testbtn" disabled={test().s === "testing"} onClick={runTest}>
              {test().s === "testing" ? t("codepuppy.provider.testing") : t("codepuppy.provider.test")}
            </button>
            <Show when={test().s === "ok"}>
              <span class="a-mpa-teststatus ok">✓ {test().msg}</span>
            </Show>
            <Show when={test().s === "err"}>
              <span class="a-mpa-teststatus err">✗ {test().msg}</span>
            </Show>
          </div>
          <Show when={error()}>
            <p class="a-mpa-error">{error()}</p>
          </Show>
        </Show>
      </div>

      <Show when={inForm()}>
        <div class="a-mpa-foot">
          <button class="a-mpa-cancel" onClick={back}>
            {t("codepuppy.common.back")}
          </button>
          <button class="a-mpa-save" disabled={saving()} onClick={save}>
            {saving() ? t("codepuppy.provider.saving") : t("codepuppy.provider.saveEnable")}
          </button>
        </div>
      </Show>
    </div>
    <Dialog
      open={isCustom()}
      onClose={closeCustom}
      title={t("codepuppy.provider.customEndpoint")}
      footer={
        <>
          <Button variant="ghost" disabled={test().s === "testing"} onClick={runTest}>
            {test().s === "testing" ? t("codepuppy.provider.testing") : t("codepuppy.provider.test")}
          </Button>
          <span class="a-csd-grow" />
          <Button variant="secondary" onClick={closeCustom}>
            {t("codepuppy.ext.cancel")}
          </Button>
          <Button variant="primary" loading={saving()} onClick={save}>
            {saving() ? t("codepuppy.provider.saving") : t("codepuppy.provider.saveEnable")}
          </Button>
        </>
      }
    >
      <div class="a-csd-form">
        <div class="a-csd-fld">
          <label>{t("codepuppy.provider.name")}</label>
          <Input block value={name()} onInput={(e) => setName(e.currentTarget.value)} placeholder={t("codepuppy.provider.namePlaceholder")} />
        </div>
        <div class="a-csd-fld">
          <label>{t("codepuppy.provider.compatibility")}</label>
          <div class="a-csd-seg" role="group">
            <button type="button" aria-pressed={compat() === "openai"} onClick={() => setCompat("openai")}>
              {t("codepuppy.provider.openaiCompatible")}
            </button>
            <button type="button" aria-pressed={compat() === "anthropic"} onClick={() => setCompat("anthropic")}>
              {t("codepuppy.provider.anthropicCompatible")}
            </button>
          </div>
        </div>
        <div class="a-csd-fld">
          <label>{t("codepuppy.provider.baseUrl")}</label>
          <Input block value={baseURL()} onInput={(e) => setBaseURL(e.currentTarget.value)} placeholder="https://api.example.com/v1" />
          <div class="a-csd-help">{t("codepuppy.provider.addressHelp")}</div>
          <Show when={compat() === "anthropic"}>
            <div class="a-csd-help">{t("codepuppy.provider.anthropicUrlHint")}</div>
          </Show>
        </div>
        <div class="a-csd-fld">
          <label>
            {t("codepuppy.provider.apiKey")}
            <button type="button" class="a-csd-aside" onClick={() => setShowKey((v) => !v)}>
              {showKey() ? t("codepuppy.provider.hideKey") : t("codepuppy.provider.showKey")}
            </button>
          </label>
          <Input
            block
            type={showKey() ? "text" : "password"}
            value={apiKey()}
            onInput={(e) => setApiKey(e.currentTarget.value)}
            placeholder="sk-..."
          />
          <div class="a-csd-help">{t("codepuppy.provider.keyHelp")}</div>
        </div>
        <div class="a-csd-fld">
          <label>{t("codepuppy.provider.modelId")}</label>
          <div class="a-field a-csd-models" data-block="">
            <For each={models()}>
              {(m) => (
                <span class="a-csd-chip">
                  {m}
                  <button type="button" aria-label={t("codepuppy.common.remove")} onClick={() => setModels(models().filter((x) => x !== m))}>
                    <svg viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M6 6l12 12M18 6 6 18" />
                    </svg>
                  </button>
                </span>
              )}
            </For>
            <input
              class="a-field-input"
              value={modelInput()}
              onInput={(e) => setModelInput(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault()
                  addModel()
                }
              }}
              placeholder={t("codepuppy.provider.modelPlaceholder")}
            />
          </div>
        </div>
        <Show when={test().s === "ok"}>
          <p class="a-csd-status ok">✓ {test().msg}</p>
        </Show>
        <Show when={test().s === "err"}>
          <p class="a-csd-status err">✗ {test().msg}</p>
        </Show>
        <Show when={error()}>
          <p class="a-csd-status err">{error()}</p>
        </Show>
      </div>
    </Dialog>
    </>
  )
}

const Chevron = () => (
  <svg class="a-mpa-chev" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
    <path d="m9 18 6-6-6-6" />
  </svg>
)
