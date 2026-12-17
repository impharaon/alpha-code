import { createEffect, createMemo, createResource, createSignal, For, on, onCleanup, Show, type JSX } from "solid-js"
import type { InstalledPackageV1 } from "../../preload/types"
import type { EngineApi } from "../../shared/engine-types"
import type { ExtensionComponentStatus, ConnectorAuthFailure, ConnectorAttemptV1 } from "../../shared/extension-status-projection"
import {
  Badge,
  Button,
  DropdownMenu,
  EntityDetailHeader,
  Icon,
  InlineNotice,
  SettingGroup,
  SettingRow,
  StatusIndicator,
  Switch,
  Tabs,
  type TabItem,
} from "../design-system"
import { CodePuppySettingsTools, createToolsView } from "../codepuppy-ui/settings-tools"
import { t } from "../i18n"
import { PackageCapabilitiesSection, CloudEntryForm } from "./package-capabilities"
import { ConnectorCallLog } from "./connector-call-log"
import { extIpc, extensionsIpc } from "./ext-ipc"
import { connectorAttemptCopy, HubIc, PackageLogo } from "./ext-presentation"
import { installedPackagePresentation } from "./ext-package-presentation"
import { PackageApiKeyDialog, PackageOAuthDialog, packageKeyUrl } from "./package-account-dialog"
import { projectionFor } from "./extension-status-client"
import type { ExtensionsApi } from "./use-extensions"

export function InstalledPackageDetail(props: {
  pack: InstalledPackageV1
  label: string
  description?: string
  ext: ExtensionsApi
  directory?: string
  menu: JSX.Element
  error?: string
  crumb?: string
  cloudReady?: boolean
  cloudRecovering?: boolean
  stagePrompt?: "prompt_api_key" | "prompt_oauth"
  onStagePromptConsumed?: () => void
  onBack: () => void
  /** 0.3.7 r2:「技能 / 助手」页签里点一行 → 打开那个技能 / 助手的详情(返回回到这个扩展包)。 */
  onOpenEntity?: (kind: "skill" | "agent", name: string) => void
  engine?: () => EngineApi | undefined
}) {
  const scopeKey = () => props.pack.effect?.projectPathHash ?? ""
  const key = (componentId?: string) => ({
    packageId: props.pack.packageId,
    scopeKey: scopeKey(),
    ...(componentId ? { componentId } : {}),
  })
  const owner = () => JSON.stringify([props.pack.packageId, scopeKey()])
  const status = () => projectionFor(props.ext.store.projections, props.pack.packageId, scopeKey())
  const [capabilities] = createResource(
    () => ({
      id: props.pack.packageId,
      digest: props.pack.installedGraphDigest,
      scope: props.pack.effect ? { project: props.pack.effect.projectPath } : ("global" as const),
    }),
    (input) => extIpc.installedCapabilities(input.id, input.scope),
  )
  const installed = () => {
    const value = capabilities()
    const scope = props.pack.effect ? { project: props.pack.effect.projectPath } : "global"
    return value?.packageId === props.pack.packageId && JSON.stringify(value.scope) === JSON.stringify(scope)
      ? value
      : undefined
  }
  const catalogSourced = () => props.pack.source?.kind === "catalog" || props.pack.origin === "catalog"
  const [catalogView] = createResource(
    () => (installed()?.cloudEntries.length || catalogSourced() ? props.pack.packageId : undefined),
    (id) => extIpc.packageDetail(id),
  )
  const [authorization, { refetch }] = createResource(
    () => `${props.pack.packageId}:${scopeKey()}:${JSON.stringify(props.ext.store.mcp)}`,
    async () => {
      const identity = owner()
      const value = await extIpc.packageAuthorization(props.pack.packageId, scopeKey())
      return { identity, value }
    },
  )
  const items = () => {
    const result = authorization()
    return result?.identity === owner() && result.value.ok ? result.value.items : []
  }
  onCleanup(extIpc.onHubViewChanged(() => void refetch()))
  const [error, setError] = createSignal("")
  const [busy, setBusy] = createSignal<ReadonlySet<string>>(new Set())
  const [tested, setTested] = createSignal<ReadonlySet<string>>(new Set())
  /** C2 / AC-12:每个连接器最近一次「测试连接」的本次结果(main 从同一次收敛取的);换包或换范围即不再适用。 */
  const [attempts, setAttempts] = createSignal<ReadonlyMap<string, ConnectorAttemptV1>>(new Map())
  createEffect(on(owner, () => setAttempts(new Map()), { defer: true }))
  type Dialog =
    | { kind: "key"; connector?: ExtensionComponentStatus; chain?: boolean }
    | { kind: "oauth"; connector: ExtensionComponentStatus; chain?: boolean; failure?: ConnectorAuthFailure }
  const [dialog, setDialog] = createSignal<Dialog & { packageId: string; scopeKey: string }>()
  const connectorItems = (connector: ExtensionComponentStatus) =>
    items().filter(
      (item) =>
        item.componentId === connector.componentId ||
        item.serviceName === connector.name ||
        (connectors().length === 1 && (item.kind === "option" || item.kind === "mcp-version")),
    )
  const connectors = createMemo(() =>
    props.pack.components
      .filter((component) => component.kind === "mcp")
      .map((component) => {
        const live = status()?.components.find(
          (item) => item.componentId === component.componentId || item.name === component.name,
        )
        const copy = installed()?.components.find((item) => item.name === component.name)
        const related = items().filter(
          (item) => item.componentId === component.componentId || item.serviceName === component.name,
        )
        return {
          componentId: component.componentId,
          kind: "mcp" as const,
          name: component.name,
          enabled: component.desiredState === "enabled" && props.pack.desiredState !== "disabled",
          auth: { kind: "not_required" as const },
          connection: { kind: "not_applicable" as const },
          loaded: "unknown" as const,
          ...live,
          displayName:
            live?.displayName ??
            copy?.displayName ??
            (props.pack.components.filter((item) => item.kind === "mcp").length === 1 ? props.label : component.name),
          shortDescription: live?.shortDescription ?? copy?.shortDescription,
          authKind:
            live?.authKind ??
            ((related.some((item) => item.kind === "secret" || (item.kind === "option" && item.sensitive))
              ? "secret"
              : related.some((item) => item.kind === "mcp-oauth")
                ? "oauth"
                : "none") as ExtensionComponentStatus["authKind"]),
        }
      }),
  )
  const packageItems = () => items().filter(item => !connectors().some(connector => connectorItems(connector).includes(item)))
  const packageNeedsConfiguration = () => packageItems().some(item =>
    (item.kind === "secret" && !item.optional && !item.saved) || (item.kind === "option" && item.required && !item.configured),
  )
  const openPackageKey = (chain = false) => setDialog({ ...key(), kind: "key", chain })
  createEffect(() => {
    const remaining = [...tested()].filter(
      (id) =>
        busy().has(id) ||
        status()?.operation.kind !== "idle" ||
        connectors().find((connector) => connector.componentId === id)?.connection.kind === "connecting",
    )
    if (remaining.length !== tested().size) setTested(new Set(remaining))
  })
  const ready = (connector: ExtensionComponentStatus) =>
    connector.enabled &&
    connector.connection.kind === "connected" &&
    (connector.auth.kind === "not_required" || connector.auth.kind === "authenticated")
  const enabled = () => connectors().filter((item) => item.enabled)
  const readyCount = () => enabled().filter(ready).length
  const headerText = () =>
    props.pack.desiredState === "disabled"
      ? "已停用"
      : connectors().length && enabled().length === 0
        ? "全部停用"
        : connectors().length && !status()
          ? "检查中"
          : connectors().length
          ? readyCount() === enabled().length
            ? "已就绪"
            : `部分就绪 ${readyCount()} / ${enabled().length} 个连接器可用`
          : "已就绪"
  const authWord = (connector: ExtensionComponentStatus) =>
    ({ none: "免授权", secret: "API 令牌", oauth: "网页登录", "local-app": "本机应用" })[connector.authKind ?? "none"]
  /** AC-12:这个包的连接状态还没读到 —— 不说「未连接」,说正在检查。 */
  const checking = (connector: ExtensionComponentStatus) => connector.enabled && !status()
  const stateWord = (connector: ExtensionComponentStatus) =>
    !connector.enabled
      ? "已停用"
      : checking(connector)
        ? "检查中"
        : connector.auth.kind === "needs_api_key"
        ? "待填密钥"
        : ["needs_auth", "auth_expired", "client_config_error"].includes(connector.auth.kind)
          ? "待登录"
          : ready(connector)
            ? "已连接"
            : connector.waitingAppName
              ? `等待打开 ${connector.waitingAppName}`
              : connector.connection.kind === "connecting"
                ? "正在连接"
                : "未连接"
  const openKey = (connector: ExtensionComponentStatus, chain = false) =>
    setDialog({ ...key(), kind: "key", connector, chain })
  const openLogin = (connector: ExtensionComponentStatus, chain = false) =>
    setDialog({
      ...key(),
      kind: "oauth",
      connector,
      chain,
      ...(connector.auth.kind === "client_config_error"
        ? { failure: { code: connector.auth.code as ConnectorAuthFailure["code"], message: connector.auth.message } }
        : {}),
    })
  const reconnect = async (connector: ExtensionComponentStatus) => {
    const identity = owner()
    const target = key(connector.componentId)
    if (busy().has(connector.componentId)) return
    setBusy((current) => new Set([...current, connector.componentId]))
    setError("")
    setTested((current) => new Set([...current, connector.componentId]))
    const settle = (attempt: ConnectorAttemptV1) => setAttempts((current) => new Map([...current, [connector.componentId, attempt]]))
    const unconfirmed: ConnectorAttemptV1 = { componentId: connector.componentId, outcome: "unconfirmed" }
    try {
      const result = await extensionsIpc()?.reconnect(target)
      if (identity !== owner()) return
      if (!result?.ok) setError(t("codepuppy.ext.reconnectFailed"))
      settle((result?.ok ? result.attempts?.find((attempt) => attempt.componentId === connector.componentId) : undefined) ?? unconfirmed)
    } catch {
      if (identity === owner()) {
        setError(t("codepuppy.ext.reconnectFailed"))
        settle(unconfirmed)
      }
    } finally {
      if (identity === owner()) setBusy((current) => new Set([...current].filter((id) => id !== connector.componentId)))
    }
  }
  const accountAction = async (connector: ExtensionComponentStatus, action: "switch" | "sign-out") => {
    const identity = owner()
    const target = key(connector.componentId)
    setBusy((current) => new Set([...current, connector.componentId]))
    setError("")
    try {
      const result = await extensionsIpc()?.resetOAuthClient(target)
      if (identity !== owner()) return
      if (!result?.ok) {
        setError("未能更新登录状态，请重试")
        return
      }
      await Promise.all([refetch(), props.ext.refresh()])
      if (identity === owner() && action === "switch") openLogin(connector)
    } catch {
      if (identity === owner()) setError("未能更新登录状态，请重试")
    } finally {
      if (identity === owner()) setBusy((current) => new Set([...current].filter((id) => id !== connector.componentId)))
    }
  }
  /** C2 / AC-12:测试进行中、本次通过、本次失败(有原因如实给)、未取得本次结果 —— 只说这一次测试。 */
  const attemptLine = (connector: ExtensionComponentStatus): { outcome: string; text: string; detail?: string } | undefined => {
    if (busy().has(connector.componentId) && tested().has(connector.componentId)) return { outcome: "testing", text: t("codepuppy.ext.attemptTesting") }
    const attempt = attempts().get(connector.componentId)
    return attempt ? { outcome: attempt.outcome, ...connectorAttemptCopy(attempt) } : undefined
  }
  const action = (connector: ExtensionComponentStatus): JSX.Element => (
    <Show when={connector.enabled || connectorItems(connector).length > 0} fallback={<span class="faint">已停用</span>}>
      <Show
        when={
          connector.auth.kind === "needs_api_key" ||
          connectorItems(connector).some(
            (item) => item.kind === "secret" || item.kind === "option" || item.kind === "mcp-version",
          )
        }
        fallback={
          <Show
            when={
              ["needs_auth", "auth_expired", "client_config_error"].includes(connector.auth.kind) ||
              connectorItems(connector).some(
                (item) => item.kind === "mcp-oauth" && !item.authenticated && !ready(connector),
              )
            }
            fallback={
              <Show
                when={connector.authKind === "oauth" && connector.auth.kind === "authenticated"}
                fallback={
                  <Button
                    variant="ghost"
                    size="sm"
                    loading={
                      busy().has(connector.componentId) ||
                      (tested().has(connector.componentId) &&
                        (status()?.operation.kind !== "idle" || connector.connection.kind === "connecting"))
                    }
                    data-detail-test-connection=""
                    onClick={() => void reconnect(connector)}
                  >
                    {connector.connection.kind === "disconnected" ? "重连" : "测试连接"}
                  </Button>
                }
              >
                <DropdownMenu
                  label={`${connector.displayName}账户操作`}
                  trigger={<Icon name="more" size={16} />}
                  entries={[
                    { label: "测试连接", onSelect: () => void reconnect(connector) },
                    { label: "切换账户", onSelect: () => void accountAction(connector, "switch") },
                    {
                      label: "退出登录",
                      onSelect: () => void accountAction(connector, "sign-out"),
                    },
                  ]}
                />
              </Show>
            }
          >
            <Button
              variant="secondary"
              size="sm"
              trailingIcon="external"
              data-package-login=""
              onClick={() => openLogin(connector)}
            >
              去登录
            </Button>
          </Show>
        }
      >
        <Show when={ready(connector)}>
          <Button
            variant="ghost"
            size="sm"
            loading={busy().has(connector.componentId)}
            data-detail-test-connection=""
            onClick={() => void reconnect(connector)}
          >
            测试连接
          </Button>
        </Show>
        <Button
          variant={ready(connector) ? "ghost" : "secondary"}
          size="sm"
          data-package-secret=""
          onClick={() => openKey(connector)}
        >
          {connectorItems(connector).some(
            (item) => item.kind === "secret" || (item.kind === "option" && item.sensitive),
          )
            ? "填写密钥"
            : "配置"}
        </Button>
      </Show>
    </Show>
  )
  const toggle = async (connector: ExtensionComponentStatus, checked: boolean) => {
    const identity = owner()
    setBusy((current) => new Set([...current, connector.componentId]))
    setError("")
    try {
      const result = await extIpc.setInstallState({
        type: "mcp",
        name: connector.name!,
        ...(props.pack.effect ? { scope: "project", projectDir: props.pack.effect.projectPath } : { scope: "global" }),
        state: checked ? "enabled" : "disabled",
      })
      if (identity !== owner()) return
      if (!result.ok) setError("未能保存连接器开关，请重试")
      else await props.ext.refresh()
    } catch {
      if (identity === owner()) setError("未能保存连接器开关，请重试")
    } finally {
      if (identity === owner()) setBusy((current) => new Set([...current].filter((id) => id !== connector.componentId)))
    }
  }
  createEffect(() => {
    if (!props.stagePrompt || authorization.loading || dialog()) return
    const target = connectors().find((connector) =>
      props.stagePrompt === "prompt_api_key"
        ? connector.auth.kind === "needs_api_key" ||
          connectorItems(connector).some(
            (item) =>
              (item.kind === "secret" && !item.saved) || (item.kind === "option" && item.sensitive && !item.configured),
          )
        : ["needs_auth", "auth_expired"].includes(connector.auth.kind),
    )
    if (!target && !(props.stagePrompt === "prompt_api_key" && packageItems().length)) return
    chainDone.clear()
    if (props.stagePrompt === "prompt_api_key") {
      if (target) openKey(target, true)
      else openPackageKey(true)
    } else if (target) openLogin(target, true)
    props.onStagePromptConsumed?.()
  })
  const chainDone = new Set<string>()
  const afterSaved = async (value: NonNullable<ReturnType<typeof dialog>>) => {
    if (JSON.stringify([value.packageId, value.scopeKey]) !== owner()) return
    await refetch()
    if (!value.chain) return
    chainDone.add(value.connector?.componentId ?? "$package")
    const fresh = await extensionsIpc()
      ?.status({ id: props.pack.packageId })
      .catch(() => undefined)
    const next = fresh
      ?.find((item) => item.scopeKey === scopeKey())
      ?.components.find(
        (item) =>
          !chainDone.has(item.componentId) &&
          (item.auth.kind === "needs_api_key" || item.auth.kind === "needs_auth" || item.auth.kind === "auth_expired"),
      )
    if (!next) return
    const connector = { ...connectors().find((item) => item.componentId === next.componentId), ...next }
    if (next.auth.kind === "needs_api_key") openKey(connector, true)
    else openLogin(connector, true)
  }
  const toolsView = createToolsView()
  createEffect(() => toolsView.setScope(props.pack.effect ? "location" : "user"))
  const [listedCounts, setListedCounts] = createSignal<ReadonlyMap<string, number>>(new Map())
  const [titles, setTitles] = createSignal<ReadonlyMap<string, string>>(new Map())
  const toolTotal = () =>
    connectors()
      .filter(ready)
      .reduce(
        (sum, connector) =>
          sum +
          (connector.tools?.length ??
            listedCounts().get(connector.name ?? "") ??
            (connector.connection.kind === "connected" ? connector.connection.toolCount : 0)),
        0,
      )
  const [tab, setTab] = createSignal("connectors")
  const capabilityItems = (kind: "skill" | "agent") =>
    installed()?.components.filter((item) => item.kind === kind || (kind === "skill" && item.kind === "command")) ??
    props.pack.components.filter((item) => item.kind === kind || (kind === "skill" && item.kind === "command"))
  const capabilityPage = (kind: "skill" | "agent") => (
    <div data-package-component-group={kind} data-detail-tab={kind === "skill" ? "skills" : "agents"}>
      <SettingGroup>
        <For each={capabilityItems(kind)}>
          {(item) => (
            <div
              class="package-capability-row"
              data-package-capability={item.name}
              data-clickable={props.onOpenEntity && item.kind !== "command" ? "" : undefined}
              onClick={() => props.onOpenEntity && item.kind !== "command" && props.onOpenEntity(item.kind as "skill" | "agent", item.name)}
            >
              <SettingRow
                title={("displayName" in item && item.displayName) || item.name}
                description={
                  <>
                    <code class="package-id" data-package-component-name="">
                      {item.name}
                    </code>
                    <Show when={"shortDescription" in item && item.shortDescription}>
                      <span>{"shortDescription" in item && item.shortDescription}</span>
                    </Show>
                  </>
                }
                lead={<Icon name={kind === "skill" ? "book" : "user"} size={18} />}
                control={
                  props.onOpenEntity && item.kind !== "command" ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      aria-label={`查看 ${("displayName" in item && item.displayName) || item.name}`}
                      data-package-capability-open=""
                      onClick={(event: MouseEvent) => {
                        event.stopPropagation()
                        props.onOpenEntity!(item.kind as "skill" | "agent", item.name)
                      }}
                    >
                      <Icon name="chevron-right" size={14} />
                    </Button>
                  ) : undefined
                }
              />
            </div>
          )}
        </For>
      </SettingGroup>
    </div>
  )
  const tabs = createMemo(
    (): TabItem<string>[] => [
      ...(connectors().length
        ? [
            {
              value: "connectors",
              label: "连接器",
              count: connectors().length,
              content: () => (
                <div data-detail-tab="connectors">
                  <SettingGroup>
                    <For each={connectors()}>
                      {(connector) => (
                        <div class="package-connector-row" data-connector={connector.componentId}>
                          <span class="lead">
                            <Icon name="plug" size={18} />
                          </span>
                          <div class="tx">
                            <div class="nm">
                              {connector.displayName}
                              <Badge tone="outline">{authWord(connector)}</Badge>
                            </div>
                            <div class="ds">{connector.shortDescription}</div>
                          </div>
                          <div class="st">
                            <StatusIndicator
                              status={!connector.enabled ? "idle" : checking(connector) ? "running" : ready(connector) ? "success" : "warning"}
                              label={stateWord(connector)}
                            />
                            <Show when={ready(connector)}>
                              <span class="num">
                                {connector.tools?.length ??
                                  (connector.connection.kind === "connected" ? connector.connection.toolCount : 0)}{" "}
                                个工具
                              </span>
                            </Show>
                            <Show when={connector.auth.kind === "authenticated" && connector.auth.accountLabel}>
                              {(label) => <span class="faint">{String(label())}</span>}
                            </Show>
                            <Show when={attemptLine(connector)}>
                              {(line) => (
                                <span class="package-attempt" data-connector-attempt={line().outcome} role="status">
                                  {line().text}
                                  <Show when={line().detail}>{(detail) => <span class="faint">{detail()}</span>}</Show>
                                </span>
                              )}
                            </Show>
                          </div>
                          <span class="act">{action(connector)}</span>
                          <Switch
                            checked={connector.enabled}
                            disabled={busy().has(connector.componentId)}
                            ariaLabel={`启用${connector.displayName}`}
                            onChange={(checked) => void toggle(connector, checked)}
                          />
                        </div>
                      )}
                    </For>
                  </SettingGroup>
                </div>
              ),
            },
          ]
        : []),
      ...(connectors().length
        ? [
            {
              value: "tools",
              label: "工具",
              count: toolTotal(),
              content: () => (
                <div data-detail-tab="tools">
                  <CodePuppySettingsTools
                    open
                    active={tab() === "tools"}
                    directory={props.directory}
                    api={window.api.toolPolicy}
                    view={toolsView}
                    onlyServices={(service) =>
                      connectors().some((connector) => connector.name === service.origin && service.source === "mcp")
                    }
                    connectors={connectors()}
                    connectorAction={(connector) => (
                      <span class="package-group-action">
                        <span>{stateWord(connector)}</span>
                        <Show when={connector.enabled}>{action(connector)}</Show>
                      </span>
                    )}
                    onInventory={(inventory) => {
                      setListedCounts(
                        new Map(inventory.services.map((service) => [service.origin, service.tools.length])),
                      )
                      setTitles(
                        new Map(
                          inventory.services.flatMap((service) =>
                            service.tools.map(
                              (tool) =>
                                [service.origin + ":" + tool.identity.name, tool.title ?? tool.identity.name] as const,
                            ),
                          ),
                        ),
                      )
                    }}
                  />
                  <For each={installed()?.cloudEntries}>
                    {(entry) => (
                      <CloudEntryForm
                        id={entry.id}
                        behavior={entry.behavior}
                        ready={props.cloudReady ?? false}
                        recovering={props.cloudRecovering ?? false}
                      />
                    )}
                  </For>
                </div>
              ),
            },
          ]
        : []),
      ...(capabilityItems("skill").length
        ? [
            {
              value: "skills",
              label: "技能",
              count: capabilityItems("skill").length,
              content: () => capabilityPage("skill"),
            },
          ]
        : []),
      ...(capabilityItems("agent").length
        ? [
            {
              value: "agents",
              label: "助手",
              count: capabilityItems("agent").length,
              content: () => capabilityPage("agent"),
            },
          ]
        : []),
      {
        value: "calls",
        label: "调用记录",
        content: () => (
          <ConnectorCallLog
            active={tab() === "calls"}
            engine={() => props.engine?.()}
            directory={props.directory}
            origins={connectors().flatMap((connector) => (connector.name ? [connector.name] : []))}
            toolName={(origin, name) =>
              connectors()
                .find((connector) => connector.name === origin)
                ?.tools?.find((tool) => tool.name === name)?.title ??
              titles().get(origin + ":" + name) ??
              name
            }
          />
        ),
      },
    ],
    undefined,
    {
      equals: (a, b) =>
        a.length === b.length &&
        a.every((item, index) => item.value === b[index]?.value && item.count === b[index]?.count),
    },
  )
  createEffect(() => {
    if (!tabs().some((item) => item.value === tab())) setTab(tabs()[0]?.value ?? "calls")
  })
  const cloudOnly = () =>
    !connectors().length &&
    !capabilityItems("skill").length &&
    !capabilityItems("agent").length &&
    props.pack.components.some((component) => component.kind === "cloud")
  createEffect(
    on(
      owner,
      () => {
        setDialog(undefined)
        setBusy(new Set<string>())
        setTested(new Set<string>())
        setError("")
        setTab(tabs()[0]?.value ?? "calls")
      },
      { defer: true },
    ),
  )
  const keyDialog = () => {
    const value = dialog()
    return value?.kind === "key" ? value : undefined
  }
  const oauthDialog = () => {
    const value = dialog()
    return value?.kind === "oauth" ? value : undefined
  }
  return (
    <div class="codepuppy-ext-detail package-detail" data-package-detail={props.pack.packageId}>
      <nav class="codepuppy-ext-crumbs">
        <Button variant="ghost" size="sm" class="codepuppy-ext-crumb-link" onClick={props.onBack}>
          <HubIc name="left" size={14} />
          {props.crumb ?? t("codepuppy.ext.back")}
        </Button>
      </nav>
      <EntityDetailHeader
        titleRef={(element) => {
          element.tabIndex = -1
          element.dataset.manageHeading = ""
        }}
        title={props.label}
        lead={
          <span class="codepuppy-ext-dhead-ic">
            <PackageLogo fallback={props.label} />
          </span>
        }
        badge={
          <span data-detail-status={status()?.display.state}>
            <StatusIndicator
              status={
                props.pack.desiredState === "disabled" || (connectors().length > 0 && enabled().length === 0)
                  ? "idle"
                  : connectors().length > 0 && !status()
                    ? "running"
                    : enabled().length === readyCount()
                    ? "success"
                    : "warning"
              }
              label={headerText()}
              variant="pill"
            />
          </span>
        }
        meta={
          <>
            <span class="sum">{props.description ?? installed()?.presentation.description}</span>
            <div class="meta">
              <span>
                {t(installedPackagePresentation(props.pack).sourceKey)}{" "}
                {installedPackagePresentation(props.pack).sourceDetail}
              </span>
              <Show when={installedPackagePresentation(props.pack).upstream}>
                {(source) => (
                  <span data-package-upstream>
                    {t(source().key)} {source().detail}
                  </span>
                )}
              </Show>
              <Show when={props.pack.version}>
                <span>v{props.pack.version}</span>
              </Show>
              <Show when={installed()?.presentation.license}>{(license) => <span>{license()}</span>}</Show>
              <span>生效范围：{props.pack.effect ? "仅当前项目" : "我的所有项目"}</span>
            </div>
          </>
        }
        actions={<>
          <Show when={packageItems().length > 0}>
            <Button variant="ghost" size="sm" data-package-options="" onClick={() => openPackageKey()}>包选项与密钥</Button>
          </Show>
          {props.menu}
        </>}
      />
      <Show when={packageNeedsConfiguration()}>
        <span data-package-options-required="">
          <InlineNotice tone="warning"><Button variant="secondary" size="sm" onClick={() => openPackageKey()}>配置选项</Button></InlineNotice>
        </span>
      </Show>
      <Show
        when={!cloudOnly()}
        fallback={
          <div data-detail-tab="cloud">
            <Show when={!catalogView.loading}>
              <PackageCapabilitiesSection
                packageId={props.pack.packageId}
                view={catalogView() ?? null}
                catalogSourced={catalogSourced()}
                installed={installed() ?? undefined}
                cloudReady={props.cloudReady ?? false}
                cloudRecovering={props.cloudRecovering ?? false}
              />
            </Show>
          </div>
        }
      >
        <Tabs class="package-tabs" label={props.label} value={tab()} onChange={setTab} items={tabs()} />
      </Show>
      <Show when={!cloudOnly() && catalogSourced() && !catalogView.loading && catalogView() === null}>
        <span data-package-catalog-gone="">
          <InlineNotice tone="warning">{t("codepuppy.ext.packageCatalogGone")}</InlineNotice>
        </span>
      </Show>
      <For each={installedPackagePresentation(props.pack).notRunning}>
        {(item) => (
          <InlineNotice tone="warning">
            {item.sourceName} {t("codepuppy.ext.packageEnableFailed", { reason: t(item.reasonKey) })}
          </InlineNotice>
        )}
      </For>
      <Show when={error() || props.error}>
        {(message) => (
          <span data-stage-error="">
            <InlineNotice tone="error">{message()}</InlineNotice>
          </span>
        )}
      </Show>
      <Show when={keyDialog()} keyed>
        {(value) => {
          const related = () => value.connector ? connectorItems(value.connector) : packageItems()
          return (
            <PackageApiKeyDialog
              open
              width="sm"
              packageId={value.packageId}
              scopeKey={value.scopeKey}
              componentId={value.connector?.componentId}
              label={value.connector?.displayName ?? props.label}
              keys={related().flatMap((item) =>
                item.kind === "secret" ? [{ id: item.prerequisiteId, label: item.label, optional: item.optional }] : [],
              )}
              settings={related().filter((item) => item.kind === "option" || item.kind === "mcp-version")}
              getKeyUrl={
                related().flatMap((item) =>
                  (item.kind === "secret" || item.kind === "option") && item.helpUrl ? [item.helpUrl] : [],
                )[0] ?? packageKeyUrl(props.pack.packageId, props.pack.source, related())
              }
              prerequisite={value.connector ? value.connector.auth.kind === "needs_api_key" : packageNeedsConfiguration()}
              onClose={() => {
                if (dialog() === value) setDialog(undefined)
              }}
              onSaved={() => void afterSaved(value)}
            />
          )
        }}
      </Show>
      <Show when={oauthDialog()} keyed>
        {(value) => (
          <PackageOAuthDialog
            open
            packageId={value.packageId}
            scopeKey={value.scopeKey}
            componentId={value.connector.componentId}
            serviceName={value.connector.name!}
            label={value.connector.displayName ?? props.label}
            failure={value.failure}
            authorize={props.ext.authorizeMcp}
            onClose={() => {
              if (dialog() === value) setDialog(undefined)
            }}
            onAuthorized={() => void afterSaved(value)}
          />
        )}
      </Show>
    </div>
  )
}
