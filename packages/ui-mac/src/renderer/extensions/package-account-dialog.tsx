import { packageSecretKind } from "./ext-package-presentation"
import { createEffect, createResource, createSignal, on, onCleanup, For, Show } from "solid-js"
import type { ElectronAPI, InstalledPackageV1 } from "../../preload/types"
import { Button } from "../codepuppy-ui/Button"
import { Dialog } from "../codepuppy-ui/Dialog"
import { t } from "../i18n"
import { extIpc } from "./ext-ipc"
import { extensionError } from "./ext-presentation"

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
