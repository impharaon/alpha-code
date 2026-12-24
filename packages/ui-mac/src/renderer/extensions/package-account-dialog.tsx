import { packageSecretKind } from "./ext-package-presentation"
import { createEffect, createSignal, on, onCleanup, For, Match, Show, Switch } from "solid-js"
import type { InstalledPackageV1 } from "../../preload/types"
import { t } from "../i18n"
import { Button as UiButton, Checkbox, CollapsibleGroup, Dialog as UiDialog, IconButton, InlineNotice, Input } from "../design-system"
import { connectorAuthFailureOf, type ConnectorAuthFailure, type PackageActionResult } from "../../../../ext/host/shared/extension-status-projection"
import type { PackageAuthorizationItemV1 } from "../../shared/package-admission"
import { extensionsIpc } from "./ext-ipc"
import { CONNECTOR_AUTH_FAILURE_COPY, EXTENSION_STAGE_COPY } from "./package-copy"
import type { ExtensionsApi } from "./use-extensions"
import type { McpStatus } from "../../shared/engine-types"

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

/** 包的设置项(main 授权清单里的服务设置与连接器版本),与密钥在同一个对话框里填。 */
export type PackageSettingItem = Extract<PackageAuthorizationItemV1, { kind: "option" | "mcp-version" }>

/** 保存没成的原因:main 的码 ⇒ 一句人话(原文可能带路径,不上屏)。被服务方拒绝的密钥由输入框下那一行另说。 */
function saveFailureText(code: string | undefined) {
  if (code === "invalid_input") return EXTENSION_STAGE_COPY.saveInvalid
  if (code === "not_found") return EXTENSION_STAGE_COPY.saveGone
  if (code === "conflict") return EXTENSION_STAGE_COPY.saveBusy
  return EXTENSION_STAGE_COPY.saveFailed
}

/**
 * #1994 §4.3.3(样张 #hub-stage-api-key):安装后缺密钥 / 「填写密钥」「更换」「配置」打开的那一个对话框(#2000 UX-03:
 * 管理页的服务设置与连接器版本也在这里,经 main 同一个写口 `extensions.saveCredentials`)。
 * 被服务方拒绝时留在框里、保留已填的内容;保存没成说原因并给「重试」;取消 = 包留在「待配置」(不卸载,随时可补)。
 */
export function PackageApiKeyDialog(props: {
  open: boolean
  packageId: string
  scopeKey: string
  componentId?: string
  label: string
  keys: readonly { id: string; label: string; optional?: boolean }[]
  /** 服务设置与连接器版本(管理页「配置」);没有就只填密钥。 */
  settings?: readonly PackageSettingItem[]
  getKeyUrl?: string
  width?: "sm"
  /** 缺密钥时打开(取消要告诉 main 停在「待配置」);更换已填的密钥、改设置时 false。 */
  prerequisite: boolean
  onClose: () => void
  onSaved?: () => void
}) {
  const [values, setValues] = createSignal<Record<string, string>>({})
  const [shown, setShown] = createSignal<Record<string, boolean>>({})
  const [busy, setBusy] = createSignal(false)
  const [rejected, setRejected] = createSignal<{ detail?: string }>()
  const [failure, setFailure] = createSignal<string>()
  createEffect(on(() => [props.open, props.packageId], () => {
    setValues({})
    setShown({})
    setRejected(undefined)
    setFailure(undefined)
  }))
  const settings = () => props.settings ?? []
  const complete = () => props.keys.length + settings().length > 0 && props.keys.every((key) => key.optional === true || (values()[key.id] ?? "").trim().length > 0)
  const key = () => ({ packageId: props.packageId, scopeKey: props.scopeKey, ...(props.componentId ? { componentId: props.componentId } : {}) })
  const set = (id: string, value: string) => {
    setValues((current) => ({ ...current, [id]: value }))
    setRejected(undefined)
  }
  // 没动过的设置显示当前值(版本建议到了就跟着变);动过的以用户填的为准。
  const settingValue = (item: PackageSettingItem) => values()[item.prerequisiteId] ?? (item.kind === "mcp-version" ? item.value : item.value === undefined ? "" : String(item.value))
  // 设置只送改过的那几项;连接器版本总带上当前选择(与旧设置框同一语义:留空 = 用原命令)。
  const payload = () => ({
    ...Object.fromEntries(props.keys.flatMap((item) => (values()[item.id] ?? "").trim() ? [[item.id, values()[item.id]!.trim()]] : [])),
    ...Object.fromEntries(settings().flatMap((item) => (item.kind === "mcp-version" || values()[item.prerequisiteId] !== undefined ? [[item.prerequisiteId, settingValue(item)]] : []))),
  })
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
    setFailure(undefined)
    try {
      const result = await api.saveCredentials({ ...key(), values: payload() })
      const refusal = credentialRejection(result)
      if (refusal) return void setRejected(refusal)
      if (!result.ok) return void setFailure(saveFailureText(result.code))
      props.onSaved?.()
      props.onClose()
    } catch {
      setFailure(saveFailureText(undefined))
    } finally {
      setBusy(false)
    }
  }
  const keyLabel = (item: { id: string; label: string }) =>
    packageSecretKind(props.packageId, item.id) === "sqlite" ? t("codepuppy.ext.packageSqliteAddress", { name: props.label }) : props.keys.length > 1 ? item.label : EXTENSION_STAGE_COPY.keyLabel
  const keyHint = (item: { id: string }) => {
    const kind = packageSecretKind(props.packageId, item.id)
    return kind === "sqlite" ? t("codepuppy.ext.officialSqliteDsn") : kind === "github" ? t("codepuppy.ext.officialGithubPat") : undefined
  }
  return (
    <UiDialog
      width={props.width}
      open={props.open}
      onOpenChange={(open) => { if (!open) void cancel() }}
      title={props.keys.length ? EXTENSION_STAGE_COPY.keyTitle(props.label) : t("codepuppy.ext.packageSettingsTitle", { name: props.label })}
      footerStart={
        <Show when={props.getKeyUrl}>
          {(url) => (
            <UiButton variant="ghost" size="sm" trailingIcon="external" data-get-api-key="" onClick={() => void window.api.openLink(url())}>
              {props.width === "sm" ? "去获取密钥" : EXTENSION_STAGE_COPY.getKey(props.label)}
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
            {props.prerequisite ? EXTENSION_STAGE_COPY.saveAndEnable : EXTENSION_STAGE_COPY.save}
          </UiButton>
        </>
      }
    >
      <div data-stage-api-key={props.packageId}>
        <For each={props.keys}>
          {(item) => (
            <Input
              label={props.width === "sm" && item.label !== item.id && !/^[A-Z][A-Z0-9_]*$/.test(item.label) ? item.label : keyLabel(item)}
              description={keyHint(item)}
              required={item.optional !== true}
              type={shown()[item.id] ? "text" : "password"}
              value={values()[item.id] ?? ""}
              onChange={(value) => set(item.id, value)}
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
        <For each={settings()}>
          {(item) => (
            <Switch>
              <Match when={item.kind === "option" && item.type === "boolean"}>
                <Checkbox label={item.label} checked={settingValue(item) === "true"} onChange={(checked) => set(item.prerequisiteId, String(checked))} />
                <Show when={item.kind === "option" && item.description}>{(text) => <p class="ui-hint">{text()}</p>}</Show>
              </Match>
              <Match when={item.kind === "mcp-version" ? item : undefined}>
                {(version) => (
                  <Input
                    label={t("codepuppy.ext.packageVersion", { name: version().label })}
                    description={t("codepuppy.ext.packageVersionHint", { token: version().token })}
                    value={settingValue(version())}
                    onChange={(value) => set(version().prerequisiteId, value)}
                    onSubmit={() => void save()}
                  />
                )}
              </Match>
              <Match when={item.kind === "option" ? item : undefined}>
                {(option) => (
                  <Input
                    label={option().label}
                    description={option().description || undefined}
                    type={option().type === "number" ? "number" : option().sensitive ? "password" : "text"}
                    value={settingValue(option())}
                    onChange={(value) => set(option().prerequisiteId, value)}
                    onSubmit={() => void save()}
                  />
                )}
              </Match>
            </Switch>
          )}
        </For>
        <Show when={failure()}>
          {(text) => (
            <InlineNotice
              tone="error"
              actions={<UiButton size="sm" variant="secondary" loading={busy()} data-stage-retry="" onClick={() => void save()}>{EXTENSION_STAGE_COPY.retry}</UiButton>}
            >
              {text()}
            </InlineNotice>
          )}
        </Show>
      </div>
    </UiDialog>
  )
}

/** 登录没成的原因:协议给的登记码,或浏览器那边完成了、连接器却仍要求登录(`needs_auth`,#2000)。 */
type OAuthFailure = { code: ConnectorAuthFailure["code"] | "needs_auth"; message: string }
type OAuthPhase = { kind: "intro" } | { kind: "waiting" } | { kind: "failed"; failure: OAuthFailure }

const AUTH_FAILURE_CODES: ReadonlySet<string> = new Set<ConnectorAuthFailure["code"]>(["invalid_client", "unrecognized_client_id", "access_denied", "expired", "cancelled", "transport"])
/** 服务方不认这个连接器的授权客户端:只有重置登录配置(重新注册客户端)才可能好。 */
const CLIENT_FAILURE_CODES: ReadonlySet<string> = new Set<ConnectorAuthFailure["code"]>(["invalid_client", "unrecognized_client_id"])
/** 一次授权的结果 ⇒ 授权失败(授权流程已把协议终态翻成登记码;其余失败按可重试的 transport,原文照给)。 */
export function oauthFailureOf(status: { status: string; error?: string; code?: string }): ConnectorAuthFailure | undefined {
  if (status.status !== "failed") return undefined
  if (status.code && AUTH_FAILURE_CODES.has(status.code)) return { code: status.code as ConnectorAuthFailure["code"], message: status.error ?? "" }
  return connectorAuthFailureOf({ status: "failed", message: status.error ?? "" })
}

/**
 * #1994 §4.3.3(样张 #hub-stage-oauth):登录 → 等待浏览器;登录没完成立即停转,说出原因并给「复制诊断码」与下一步 ——
 * 服务方不认客户端时「重置登录配置并重试」,其余(拒绝、过期、连不上)「重试」。取消 = 包留在「需要登录」。
 * #2000 20c:对话、问题入口、连接器启动发起的登录也用它(窗口里唯一的登录窗口,mcp-sign-in-dialog 的 McpSignInHost);
 * 那时没有包身份:打开就开始登录,不上报尝试,「重置登录配置」退回「重试」。
 */
export function PackageOAuthDialog(props: {
  open: boolean
  /** 没有 = 不是从包发起的登录(窗口登录)。 */
  packageId?: string
  scopeKey?: string
  componentId?: string
  label: string
  serviceName: string
  host?: string
  /** 打开即是失败态(投影已是授权配置错误)。 */
  failure?: ConnectorAuthFailure
  authorize: ExtensionsApi["authorizeMcp"]
  /** 打开即开始登录(跳过说明页)。 */
  startOnOpen?: boolean
  onClose: () => void
  onAuthorized?: () => void
  /** 每次登录有了结果(成功或失败;取消不算)。 */
  onOutcome?: (status: McpStatus) => void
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
    if (props.open && props.startOnOpen && !props.failure) void start()
  }))
  onCleanup(() => attempt?.abort())
  const key = () =>
    props.packageId === undefined ? undefined : { packageId: props.packageId, scopeKey: props.scopeKey ?? "", ...(props.componentId ? { componentId: props.componentId } : {}) }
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
          const pack = key()
          if (pack) void extensionsIpc()?.trackOAuthAttempt({ ...pack, ...identity }).catch(() => false)
        },
        onSignIn: (entry) => { if (attempt === controller) setSignIn(entry) },
      })
      if (attempt !== controller) return
      attempt = undefined
      const refused = oauthFailureOf(status)
      if (refused?.code === "cancelled") return
      props.onOutcome?.(status)
      // 只有连上(或连接器本来就关着)才算登录成了;浏览器那边完成了、连接器却仍要求登录也是没成,说出来、给「重试」(#2000)。
      const signedIn = status.status === "connected" || status.status === "disabled"
      const failure: OAuthFailure | undefined = refused ?? (signedIn ? undefined : { code: "needs_auth", message: "error" in status && typeof status.error === "string" ? status.error : "" })
      // R1 #13:还没建出尝试就被拒(main 读不到尝试状态)—— 把码报给 main,投影同样显示「授权配置错误」。
      const pack = key()
      if (pack && failure && !attempted && (failure.code === "invalid_client" || failure.code === "unrecognized_client_id"))
        void extensionsIpc()?.reportOAuthFailure({ ...pack, code: failure.code }).catch(() => false)
      if (failure) return void setPhase({ kind: "failed", failure })
      props.onAuthorized?.()
      props.onClose()
    } catch {
      if (attempt !== controller) return
      attempt = undefined
      if (controller.signal.aborted) return
      props.onOutcome?.({ status: "failed", error: "", code: "transport" } as McpStatus)
      setPhase({ kind: "failed", failure: { code: "transport", message: "" } })
    }
  }
  const cancel = async () => {
    attempt?.abort()
    attempt = undefined
    const pack = key()
    if (pack) await extensionsIpc()?.cancelPrerequisite(pack).catch(() => undefined)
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
    const pack = key()
    if (resetting() || !pack) return
    setResetting(true)
    try {
      const reset = await extensionsIpc()?.resetOAuthClient(pack).catch(() => undefined)
      if (reset && !reset.ok) return
      await start()
    } finally {
      setResetting(false)
    }
  }
  const copyDiagnostic = async (failure: OAuthFailure) => {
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
      // 样张 #hub-stage-oauth 只有三态:说明 / 等待 / 失败。等待中不给「重置」:服务方不认客户端时引擎在打开浏览器之前
      // 就重新注册一次,仍不认就直接以失败结束等待(#2000)。
      footer={
        <Switch>
          <Match when={phase().kind === "intro"}>
            <UiButton variant="ghost" data-stage-cancel="" onClick={() => void cancel()}>{EXTENSION_STAGE_COPY.cancel}</UiButton>
            <UiButton variant="primary" icon="external" data-stage-authorize="" onClick={() => void start()}>{EXTENSION_STAGE_COPY.authorize}</UiButton>
          </Match>
          <Match when={phase().kind === "waiting"}>
            <UiButton variant="ghost" data-stage-cancel="" onClick={() => void cancel()}>{EXTENSION_STAGE_COPY.cancel}</UiButton>
            <UiButton variant="secondary" disabled={!signIn()} data-stage-reopen="" onClick={() => { const entry = signIn(); if (entry) void window.api.openLink(entry.url) }}>
              {EXTENSION_STAGE_COPY.reopenBrowser}
            </UiButton>
          </Match>
          <Match when={phase().kind === "failed" ? (phase() as { failure: OAuthFailure }).failure : undefined}>
            {(failure) => (
              <>
                <UiButton variant="secondary" icon="copy" data-stage-copy-diagnostic="" onClick={() => void copyDiagnostic(failure())}>
                  {copied() ? EXTENSION_STAGE_COPY.copied : EXTENSION_STAGE_COPY.copyDiagnostic}
                </UiButton>
                {/* 样张 #hub-oauth-client-error:服务方不认客户端 ⇒ 重置登录配置再来;被拒绝、过期、连不上 ⇒ 原样再登录一次(#2000 UX-03)。 */}
                <Show
                  when={CLIENT_FAILURE_CODES.has(failure().code) && props.packageId !== undefined}
                  fallback={<UiButton variant="primary" data-stage-retry="" onClick={() => void start()}>{EXTENSION_STAGE_COPY.retry}</UiButton>}
                >
                  <UiButton variant="primary" loading={resetting()} data-stage-reset-auth="" onClick={() => void resetAndRetry()}>{EXTENSION_STAGE_COPY.resetAuth}</UiButton>
                </Show>
              </>
            )}
          </Match>
        </Switch>
      }
    >
      <div data-stage-oauth={props.packageId ?? ""} data-stage-phase={phase().kind}>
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
          <Match when={phase().kind === "failed" ? (phase() as { failure: OAuthFailure }).failure : undefined}>
            {(failure) => (
              <InlineNotice tone="error" title={EXTENSION_STAGE_COPY.authFailedTitle(props.label)}>
                <span data-stage-failure={failure().code}>{CONNECTOR_AUTH_FAILURE_COPY[failure().code] ?? failure().message}</span>
              </InlineNotice>
            )}
          </Match>
        </Switch>
      </div>
    </UiDialog>
  )
}
