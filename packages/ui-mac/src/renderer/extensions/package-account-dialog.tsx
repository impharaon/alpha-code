import { packageSecretKind } from "./ext-package-presentation"
import { createEffect, createResource, createSignal, on, onCleanup, For, Match, Show, Switch } from "solid-js"
import type { ElectronAPI, InstalledPackageV1 } from "../../preload/types"
import { Button } from "../codepuppy-ui/Button"
import { Dialog } from "../codepuppy-ui/Dialog"
import { t } from "../i18n"
import { extensionError } from "./ext-presentation"
import { Button as UiButton, CollapsibleGroup, Dialog as UiDialog, IconButton, InlineNotice, Input } from "../design-system"
import { connectorAuthFailureOf, type ConnectorAuthFailure, type PackageActionResult } from "../../shared/extension-status-projection"
import { extIpc, extensionsIpc } from "./ext-ipc"
import { CONNECTOR_AUTH_FAILURE_COPY, EXTENSION_STAGE_COPY } from "./package-copy"
import type { ExtensionsApi } from "./use-extensions"

const GITHUB_TOKEN_URL = "https://github.com/settings/personal-access-tokens/new"

/**
 * BR-05: where the service issues the token, by the package's real identity — the signed catalog's GitHub
 * packages, or GitHub's server in the official MCP Registry (namespace io.github.github, ownership verified at
 * publication). A package name never establishes provenance.
 */
function tokenUrl(packageId: string, source: InstalledPackageV1["source"]) {
  if (packageId === "package:github" || packageId === "package:github-official") return GITHUB_TOKEN_URL
  if (source?.kind === "mcp-registry" && source.serverName === "io.github.github/github-mcp-server") return GITHUB_TOKEN_URL
}

/**
 * Where a token is issued, for any package that says so: the first https address in the description of a sensitive
 * setting. The text is the package's own, so it is shown as a plain link to that host and never opened automatically.
 */
function declaredTokenUrl(items: readonly { kind: string; sensitive?: boolean; description?: string }[]) {
  for (const item of items) {
    if (item.kind !== "option" || !item.sensitive) continue
    for (const candidate of item.description?.match(/https:\/\/[^\s)>\]"'`]+/g) ?? []) {
      try {
        const url = new URL(candidate.replace(/[.,;:]+$/, ""))
        if (url.protocol === "https:" && !url.username && !url.password) return url
      } catch { /* not an address */ }
    }
  }
}

/** Management and timeline use the same package-bound input and the existing main credential writer. */
export function PackageAccountDialog(props: {
  packageId: string
  source: InstalledPackageV1["source"]
  label: string
  needId: string
  save: ElectronAPI["ext"]["savePackageSecrets"]
  onClose(): void
  onSaved(): void | Promise<void>
}) {
  const [authorization, { refetch }] = createResource(() => [props.packageId, props.needId], () => extIpc.packageAuthorization(props.packageId))
  onCleanup(extIpc.onHubViewChanged(() => { void refetch() }))
  const items = () => {
    if (authorization.error) return []
    const value = authorization()
    return value?.ok ? value.items.filter(item => item.kind === "secret" || item.kind === "option" || item.kind === "mcp-version") : []
  }
  const selected = () => items().find(item => item.prerequisiteId === props.needId)
  // One dialog edits everything the package asks for (connector credentials, service settings, connector versions), saved together.
  const fields = () => selected() ? items() : []
  const [values, setValues] = createSignal<Record<string, string | number | boolean>>({})
  createEffect(on(() => [props.packageId, props.needId], () => setValues({})))
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal("")
  const close = () => { setValues({}); props.onClose() }
  const submit = async () => {
    if (busy()) return
    if (!selected()) { setError(t("codepuppy.ext.packageAccountUnavailable")); return }
    setBusy(true)
    setError("")
    try {
      const options = Object.fromEntries(fields().flatMap(item => {
        const value = values()[item.prerequisiteId]
        if (item.kind !== "option" || value === undefined) return []
        if (item.type === "number" && (String(value).trim() === "" || !Number.isFinite(Number(value)))) throw Error("Invalid number")
        return [[item.key, item.type === "number" ? Number(value) : value]]
      }))
      const secrets = Object.fromEntries(fields().flatMap(item => {
        const value = values()[item.prerequisiteId]
        return item.kind === "secret" && typeof value === "string" && value.length ? [[item.prerequisiteId, value]] : []
      }))
      const mcpVersions = Object.fromEntries(fields().flatMap(item => item.kind === "mcp-version" ? [[item.key, String(values()[item.prerequisiteId] ?? item.value)]] : []))
      const settings = fields().some(item => item.kind === "option")
      const versions = fields().some(item => item.kind === "mcp-version")
      const result = await props.save({ packageId: props.packageId, ...(fields().some(item => item.kind === "secret") ? { secrets } : {}), ...(settings ? { options } : {}), ...(versions ? { mcpVersions } : {}) })
      if (!result.ok) {
        setError(extensionError(result.reason, "codepuppy.ext.packageCredentialSaveFailed"))
        return
      }
      setValues({})
      await props.onSaved()
      close()
    } catch {
      setError(t("codepuppy.ext.packageCredentialSaveFailed"))
    } finally {
      setBusy(false)
    }
  }
  return (
    <Dialog open onClose={close} size="sm" title={t(selected()?.kind === "option" || selected()?.kind === "mcp-version" ? "codepuppy.ext.packageSettingsTitle" : "codepuppy.ext.packageTokenTitle", { name: props.label })}
      footer={<Button variant="primary" loading={busy()} onClick={() => void submit()}>{t("codepuppy.ext.packageSaveToken")}</Button>}>
      <p>{t(selected()?.kind === "option" || selected()?.kind === "mcp-version" ? "codepuppy.ext.packageSettingsPurpose" : packageSecretKind(props.packageId, props.needId ?? "") === "sqlite" ? "codepuppy.ext.packageSqlitePurpose" : "codepuppy.ext.packageTokenPurpose", { name: props.label })}</p>
      <Show when={tokenUrl(props.packageId, props.source)}>
        {url => <button class="codepuppy-ext-link" onClick={() => void window.api.openLink(url())}>{t("codepuppy.ext.packageGithubTokenLink")}</button>}
      </Show>
      <Show when={!tokenUrl(props.packageId, props.source) && declaredTokenUrl(fields())}>
        {url => <button class="codepuppy-ext-link" onClick={() => void window.api.openLink(url().href)}>{t("codepuppy.ext.packageTokenLinkHost", { host: url().hostname })}</button>}
      </Show>
      <For each={fields()}>
        {item => (
          <label class="codepuppy-ext-flabel">
            {item.kind === "mcp-version" ? t("codepuppy.ext.packageVersion", { name: item.label }) : item.kind === "option" ? item.label : packageSecretKind(props.packageId, item.prerequisiteId) === "github" ? t("codepuppy.ext.officialGithubPat") : packageSecretKind(props.packageId, item.prerequisiteId) === "sqlite" ? t("codepuppy.ext.officialSqliteDsn") : fields().length > 1 ? item.label : t("codepuppy.ext.packageToken", { name: props.label })}
            <Show when={item.kind === "mcp-version"}><small>{item.kind === "mcp-version" ? t("codepuppy.ext.packageVersionHint", { token: item.token }) : ""}</small></Show>
            <Show when={item.kind === "option"}><small>{item.kind === "option" ? item.description : ""}</small></Show>
            <Show when={item.kind === "option" && item.type === "boolean"} fallback={
              <input class="codepuppy-ext-input" type={item.kind === "mcp-version" ? "text" : item.kind === "option" && !item.sensitive ? item.type === "number" ? "number" : "text" : "password"} autocomplete="off"
                placeholder={item.kind === "secret" ? t(packageSecretKind(props.packageId, item.prerequisiteId) === "github" ? "codepuppy.ext.officialGithubPat" : packageSecretKind(props.packageId, item.prerequisiteId) === "sqlite" ? "codepuppy.ext.officialSqliteDsn" : "codepuppy.ext.packageTokenPlaceholder") : undefined}
                value={String(values()[item.prerequisiteId] ?? (item.kind === "option" || item.kind === "mcp-version" ? item.value ?? "" : ""))}
                onInput={event => setValues(current => ({ ...current, [item.prerequisiteId]: event.currentTarget.value }))} />
            }>
              <input type="checkbox" checked={(values()[item.prerequisiteId] ?? (item.kind === "option" ? item.value : false)) === true}
                onChange={event => setValues(current => ({ ...current, [item.prerequisiteId]: event.currentTarget.checked }))} />
            </Show>
          </label>
        )}
      </For>
      <Show when={!authorization.loading && !selected()}><p role="alert">{t("codepuppy.ext.packageAccountUnavailable")}</p></Show>
      <Show when={error()}><p role="alert">{error()}</p></Show>
    </Dialog>
  )
}

/** 密钥对话框里「去获取密钥」的去处:平台已知的签发页,或包自己在敏感设置说明里写的 https 地址;都没有就不画。 */
export function packageKeyUrl(packageId: string, source: InstalledPackageV1["source"], items: readonly { kind: string; sensitive?: boolean; description?: string }[]) {
  return tokenUrl(packageId, source) ?? declaredTokenUrl(items)?.href
}

/** 服务方拒绝了刚填的密钥:main 直接说 `credential_rejected`,或保存后连接以 401 / 403 断开。返回给用户看的状态码(没有 = 没被拒)。 */
export function credentialRejection(result: PackageActionResult): { detail?: string } | undefined {
  if (!result.ok) return result.code === "credential_rejected" ? { detail: result.message?.match(/\b(401|403)\b/)?.[1] } : undefined
  for (const component of result.status.components) {
    if (component.connection.kind !== "disconnected") continue
    const status = component.connection.error?.match(/\b(401|403)\b/)?.[1]
    if (status) return { detail: status }
  }
  return undefined
}

/**
 * #1994 §4.3.3(样张 #hub-stage-api-key):安装后缺密钥 / 「填写密钥」打开的那一个对话框。
 * 被服务方拒绝时留在框里、保留已填的内容;取消 = 包留在「待配置」(不卸载,随时可补),转圈立即停。
 */
export function PackageApiKeyDialog(props: {
  open: boolean
  packageId: string
  scopeKey: string
  componentId?: string
  label: string
  keys: readonly { id: string; label: string }[]
  getKeyUrl?: string
  /** 缺密钥时打开(取消要告诉 main 停在「待配置」);更换已填的密钥时 false。 */
  prerequisite: boolean
  onClose: () => void
  onSaved?: () => void
}) {
  const [values, setValues] = createSignal<Record<string, string>>({})
  const [shown, setShown] = createSignal<Record<string, boolean>>({})
  const [busy, setBusy] = createSignal(false)
  const [rejected, setRejected] = createSignal<{ detail?: string }>()
  const [failed, setFailed] = createSignal(false)
  createEffect(on(() => [props.open, props.packageId], () => {
    setValues({})
    setShown({})
    setRejected(undefined)
    setFailed(false)
  }))
  const complete = () => props.keys.length > 0 && props.keys.every((key) => (values()[key.id] ?? "").trim().length > 0)
  const key = () => ({ packageId: props.packageId, scopeKey: props.scopeKey, ...(props.componentId ? { componentId: props.componentId } : {}) })
  const cancel = async () => {
    if (busy()) return
    if (props.prerequisite) await extensionsIpc()?.cancelPrerequisite(key()).catch(() => undefined)
    props.onClose()
  }
  const save = async () => {
    const api = extensionsIpc()
    if (!api || !complete() || busy()) return
    setBusy(true)
    setRejected(undefined)
    setFailed(false)
    try {
      const result = await api.saveCredentials({ ...key(), values: Object.fromEntries(props.keys.map((item) => [item.id, values()[item.id]!.trim()])) })
      const refusal = credentialRejection(result)
      if (refusal) return void setRejected(refusal)
      if (!result.ok) return void setFailed(true)
      props.onSaved?.()
      props.onClose()
    } catch {
      setFailed(true)
    } finally {
      setBusy(false)
    }
  }
  return (
    <UiDialog
      open={props.open}
      onOpenChange={(open) => { if (!open) void cancel() }}
      title={EXTENSION_STAGE_COPY.keyTitle(props.label)}
      footerStart={
        <Show when={props.getKeyUrl}>
          {(url) => (
            <UiButton variant="ghost" size="sm" trailingIcon="external" data-get-api-key="" onClick={() => void window.api.openLink(url())}>
              {EXTENSION_STAGE_COPY.getKey(props.label)}
            </UiButton>
          )}
        </Show>
      }
      footer={
        <>
          <UiButton variant="secondary" disabled={busy()} data-stage-cancel="" onClick={() => void cancel()}>
            {EXTENSION_STAGE_COPY.cancel}
          </UiButton>
          <UiButton variant="primary" loading={busy()} disabled={!complete()} data-stage-save="" onClick={() => void save()}>
            {EXTENSION_STAGE_COPY.saveAndEnable}
          </UiButton>
        </>
      }
    >
      <div data-stage-api-key={props.packageId}>
        <For each={props.keys}>
          {(item) => (
            <Input
              label={props.keys.length > 1 ? item.label : EXTENSION_STAGE_COPY.keyLabel}
              required
              type={shown()[item.id] ? "text" : "password"}
              value={values()[item.id] ?? ""}
              onChange={(value) => {
                setValues((current) => ({ ...current, [item.id]: value }))
                setRejected(undefined)
              }}
              onSubmit={() => void save()}
              error={rejected() ? EXTENSION_STAGE_COPY.keyRejected(rejected()!.detail) : undefined}
              suffix={
                <IconButton
                  icon="eye"
                  size="sm"
                  active={shown()[item.id] === true}
                  label={shown()[item.id] ? EXTENSION_STAGE_COPY.hideKey : EXTENSION_STAGE_COPY.showKey}
                  onClick={() => setShown((current) => ({ ...current, [item.id]: !current[item.id] }))}
                />
              }
            />
          )}
        </For>
        <Show when={failed()}>
          <InlineNotice tone="error">{EXTENSION_STAGE_COPY.saveFailed}</InlineNotice>
        </Show>
      </div>
    </UiDialog>
  )
}

type OAuthPhase = { kind: "intro" } | { kind: "waiting" } | { kind: "failed"; failure: ConnectorAuthFailure }

const AUTH_FAILURE_CODES: ReadonlySet<string> = new Set<ConnectorAuthFailure["code"]>(["invalid_client", "unrecognized_client_id", "access_denied", "expired", "cancelled", "transport"])
/** 一次授权的结果 ⇒ 授权失败(授权流程已把协议终态翻成登记码;其余失败按可重试的 transport,原文照给)。 */
export function oauthFailureOf(status: { status: string; error?: string; code?: string }): ConnectorAuthFailure | undefined {
  if (status.status !== "failed") return undefined
  if (status.code && AUTH_FAILURE_CODES.has(status.code)) return { code: status.code as ConnectorAuthFailure["code"], message: status.error ?? "" }
  return connectorAuthFailureOf({ status: "failed", message: status.error ?? "" })
}

/**
 * #1994 §4.3.3(样张 #hub-stage-oauth):去授权 → 等待浏览器;授权没完成(服务方不认客户端、拒绝、过期……)立即停转,
 * 说出原因并给「复制诊断码」与「重置授权配置并重试」。取消 = 包留在「待授权」。
 */
export function PackageOAuthDialog(props: {
  open: boolean
  packageId: string
  scopeKey: string
  componentId?: string
  label: string
  serviceName: string
  host?: string
  /** 打开即是失败态(投影已是授权配置错误)。 */
  failure?: ConnectorAuthFailure
  authorize: ExtensionsApi["authorizeMcp"]
  onClose: () => void
  onAuthorized?: () => void
}) {
  const [phase, setPhase] = createSignal<OAuthPhase>({ kind: "intro" })
  const [signIn, setSignIn] = createSignal<{ url: string; paste: boolean; complete: (url: string) => Promise<void> }>()
  const [pasted, setPasted] = createSignal("")
  const [pasteError, setPasteError] = createSignal("")
  const [resetting, setResetting] = createSignal(false)
  const [copied, setCopied] = createSignal(false)
  let attempt: AbortController | undefined
  createEffect(on(() => [props.open, props.packageId], () => {
    attempt?.abort()
    attempt = undefined
    setSignIn(undefined)
    setPasted("")
    setPasteError("")
    setCopied(false)
    setPhase(props.failure ? { kind: "failed", failure: props.failure } : { kind: "intro" })
  }))
  onCleanup(() => attempt?.abort())
  const key = () => ({ packageId: props.packageId, scopeKey: props.scopeKey, ...(props.componentId ? { componentId: props.componentId } : {}) })
  const start = async () => {
    attempt?.abort()
    const controller = new AbortController()
    attempt = controller
    setSignIn(undefined)
    setPhase({ kind: "waiting" })
    let attempted = false
    try {
      const status = await props.authorize(props.serviceName, {
        signal: controller.signal,
        onAttempt: (identity) => {
          attempted = true
          void extensionsIpc()?.trackOAuthAttempt({ ...key(), ...identity }).catch(() => false)
        },
        onSignIn: (entry) => { if (attempt === controller) setSignIn(entry) },
      })
      if (attempt !== controller) return
      attempt = undefined
      const failure = oauthFailureOf(status)
      if (failure?.code === "cancelled") return
      // R1 #13:还没建出尝试就被拒(main 读不到尝试状态)—— 把码报给 main,投影同样显示「授权配置错误」。
      if (failure && !attempted && (failure.code === "invalid_client" || failure.code === "unrecognized_client_id"))
        void extensionsIpc()?.reportOAuthFailure({ ...key(), code: failure.code }).catch(() => false)
      if (failure) return void setPhase({ kind: "failed", failure })
      props.onAuthorized?.()
      props.onClose()
    } catch {
      if (attempt !== controller) return
      attempt = undefined
      if (!controller.signal.aborted) setPhase({ kind: "failed", failure: { code: "transport", message: "" } })
    }
  }
  const cancel = async () => {
    attempt?.abort()
    attempt = undefined
    await extensionsIpc()?.cancelPrerequisite(key()).catch(() => undefined)
    props.onClose()
  }
  const submitPaste = async () => {
    const entry = signIn()
    const url = pasted().trim()
    if (!entry || !url) return
    setPasteError("")
    try {
      await entry.complete(url)
    } catch (error) {
      setPasteError(error instanceof Error && error.message ? error.message : EXTENSION_STAGE_COPY.saveFailed)
    }
  }
  const resetAndRetry = async () => {
    if (resetting()) return
    setResetting(true)
    try {
      const reset = await extensionsIpc()?.resetOAuthClient(key()).catch(() => undefined)
      if (reset && !reset.ok) return
      await start()
    } finally {
      setResetting(false)
    }
  }
  const copyDiagnostic = async (failure: ConnectorAuthFailure) => {
    try {
      await navigator.clipboard.writeText(`${failure.code}${failure.message ? `: ${failure.message}` : ""}`)
      setCopied(true)
    } catch {
      setCopied(false)
    }
  }
  return (
    <UiDialog
      open={props.open}
      onOpenChange={(open) => { if (!open) void cancel() }}
      title={EXTENSION_STAGE_COPY.oauthTitle(props.label)}
      footerStart={
        // R1 #14:浏览器一直没回来(客户端配置坏了常见)—— 等待中也能直接重置授权配置再来一次。
        <Show when={phase().kind === "waiting"}>
          <UiButton variant="ghost" size="sm" loading={resetting()} data-stage-reset-auth="" onClick={() => void resetAndRetry()}>
            {EXTENSION_STAGE_COPY.resetAuth}
          </UiButton>
        </Show>
      }
      footer={
        <Switch>
          <Match when={phase().kind === "intro"}>
            <UiButton variant="secondary" data-stage-cancel="" onClick={() => void cancel()}>{EXTENSION_STAGE_COPY.cancel}</UiButton>
            <UiButton variant="primary" data-stage-authorize="" onClick={() => void start()}>{EXTENSION_STAGE_COPY.authorize}</UiButton>
          </Match>
          <Match when={phase().kind === "waiting"}>
            <UiButton variant="secondary" data-stage-cancel="" onClick={() => void cancel()}>{EXTENSION_STAGE_COPY.cancel}</UiButton>
            <UiButton variant="secondary" disabled={!signIn()} data-stage-reopen="" onClick={() => { const entry = signIn(); if (entry) void window.api.openLink(entry.url) }}>
              {EXTENSION_STAGE_COPY.reopenBrowser}
            </UiButton>
          </Match>
          <Match when={phase().kind === "failed"}>
            <UiButton variant="secondary" data-stage-cancel="" onClick={() => void cancel()}>{EXTENSION_STAGE_COPY.cancel}</UiButton>
            <UiButton variant="primary" loading={resetting()} data-stage-reset-auth="" onClick={() => void resetAndRetry()}>{EXTENSION_STAGE_COPY.resetAuth}</UiButton>
          </Match>
        </Switch>
      }
    >
      <div data-stage-oauth={props.packageId} data-stage-phase={phase().kind}>
        <Switch>
          <Match when={phase().kind === "intro"}>
            <p>{EXTENSION_STAGE_COPY.oauthIntro(props.host)}</p>
          </Match>
          <Match when={phase().kind === "waiting"}>
            <p role="status" data-stage-waiting="">{EXTENSION_STAGE_COPY.oauthWaiting}</p>
            <CollapsibleGroup title={EXTENSION_STAGE_COPY.pasteToggle}>
              <Input
                label={EXTENSION_STAGE_COPY.pastePlaceholder}
                value={pasted()}
                onChange={setPasted}
                onSubmit={() => void submitPaste()}
                error={pasteError() || undefined}
                suffix={<UiButton size="sm" variant="secondary" disabled={!signIn() || !pasted().trim()} onClick={() => void submitPaste()}>{EXTENSION_STAGE_COPY.submit}</UiButton>}
              />
            </CollapsibleGroup>
          </Match>
          <Match when={phase().kind === "failed" ? (phase() as { failure: ConnectorAuthFailure }).failure : undefined}>
            {(failure) => (
              <InlineNotice
                tone="error"
                title={EXTENSION_STAGE_COPY.authFailedTitle(props.label)}
                actions={
                  <UiButton size="sm" variant="ghost" icon="copy" data-stage-copy-diagnostic="" onClick={() => void copyDiagnostic(failure())}>
                    {copied() ? EXTENSION_STAGE_COPY.copied : EXTENSION_STAGE_COPY.copyDiagnostic}
                  </UiButton>
                }
              >
                <span data-stage-failure={failure().code}>{CONNECTOR_AUTH_FAILURE_COPY[failure().code] ?? failure().message}</span>
              </InlineNotice>
            )}
          </Match>
        </Switch>
      </div>
    </UiDialog>
  )
}
