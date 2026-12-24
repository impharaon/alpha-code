// DESIGN-v033-plugins-preview-office §4.5 / R8(`#1955`、`#1724`、`#1949`):插件包的能力视图,安装前后同一份。
//   · 已安装:能力来自包账本(`installedCapabilities`,ADR-052 唯一权威);目录(`packageDetail`)只管说明。
//     目录里已没有这个包时,云表单与组件名照常,只多一句「目录里已没有这个包的说明」。
//   · 安装前:目录视图(组件、前提、云表单)。
// 前提一项一个徽标,全部列出、不截断;市场卡片复用同一个徽标组件。
import { For, Show, type JSX } from "solid-js"
import type { CloudBehaviorV1, CloudPipelineBehavior } from "@codepuppy/kernel"
import type { CatalogPackageViewV1, InstalledPackageCapabilitiesV1 } from "../../shared/catalog-package-view"
import type { ToolPolicyInventoryV1 } from "../../../../ext/host/shared/tool-policy-wire"
import { Badge } from "../design-system"
import { t } from "../i18n"
import { CloudFormBox } from "./cloud-form-box"
import { packageComponentPresentation, packagePresentation } from "./ext-package-presentation"
import { typeLabel } from "./ext-presentation"

export type PackageCapabilitiesInput = {
  packageId: string
  /** extIpc.packageDetail(packageId):目录视图;目录里没有(已下架、经来源安装)时为 null。 */
  view: CatalogPackageViewV1 | null
  /** #2000:这个包是不是从目录装的 —— 只有目录来源的包,目录里没有它时才说「目录里已没有这个包的说明」。 */
  catalogSourced?: boolean
  /** 已安装时传:包账本的能力视图。 */
  installed?: InstalledPackageCapabilitiesV1
  /** 已安装时传:工具策略清单(tool-policy inventory),用于 MCP 发现的工具名。 */
  inventory?: ToolPolicyInventoryV1
  directory?: string
  /** 云表单的放行与「为什么不能点」(与目录云条目同一条门控)。 */
  cloudReady: boolean
  cloudRecovering: boolean
}

export type PrerequisiteBadgeItem = { id: string; label: string; required: boolean }

/** 前提徽标:每项一个,写明「必需」或「可选」;放不下就换行,不截断。 */
export function PrerequisiteBadges(props: { items: readonly PrerequisiteBadgeItem[] }) {
  return (
    <Show when={props.items.length > 0}>
      <span class="codepuppy-ext-prereqs">
        <For each={props.items}>
          {(item) => (
            <span data-prerequisite-badge={item.id} data-required={item.required ? "true" : "false"}>
              <Badge tone={item.required ? "warning" : "outline"}>
                {item.label} · {t(item.required ? "codepuppy.ext.packageRequired" : "codepuppy.ext.packageOptional")}
              </Badge>
            </span>
          )}
        </For>
      </span>
    </Show>
  )
}

const KIND_ORDER = ["agent", "skill", "command", "mcp", "cloud"] as const

export function CloudEntryForm(props: { id: string; behavior: CloudBehaviorV1 | CloudPipelineBehavior; ready: boolean; recovering: boolean }) {
  return (
    <Show
      when={"fields" in props.behavior ? (props.behavior as CloudBehaviorV1) : undefined}
      fallback={<CloudFormBox entryId={props.id} spec={{ kind: "cloud", ...(props.behavior as CloudPipelineBehavior) }} ready={props.ready} recovering={props.recovering} />}
    >
      {(form) => <CloudFormBox cloud={form()} ready={props.ready} recovering={props.recovering} />}
    </Show>
  )
}

/** 目录视图的一行事实(与详情页其它段同一形制)。 */
const FactRow = (props: { label: string; children: JSX.Element }) => (
  <div class="codepuppy-ext-dfact">
    <span class="codepuppy-ext-dfact-l">{props.label}</span>
    <span class="codepuppy-ext-dfact-v">{props.children}</span>
  </div>
)

export function PackageCapabilitiesSection(props: PackageCapabilitiesInput) {
  const cloudEntries = () =>
    props.installed
      ? props.installed.cloudEntries
      : (props.view?.cloudEntries ?? (props.view?.cloud ? [{ id: props.view.catalogId, behavior: props.view.cloud }] : []))
  const groups = () =>
    KIND_ORDER.map((kind) => ({ kind, names: (props.installed?.components ?? []).filter((component) => component.kind === kind).map((component) => component.name) })).filter(
      (group) => group.names.length > 0,
    )
  const mcpNames = () => (props.installed?.components ?? []).filter((component) => component.kind === "mcp").map((component) => component.name)
  const prerequisites = (): PrerequisiteBadgeItem[] =>
    props.installed
      ? props.installed.secretNeeds.map((need) => ({ id: need.needId, label: need.label, required: need.optional !== true }))
      : (props.view?.prerequisites.items ?? []).map((item) => ({ id: item.prerequisiteId, label: item.label, required: item.required }))
  const cloudForms = () => (
    <For each={cloudEntries()}>
      {(item) => <CloudEntryForm id={item.id} behavior={item.behavior} ready={props.cloudReady} recovering={props.cloudRecovering} />}
    </For>
  )
  return (
    <>
      <Show when={props.view === null && props.catalogSourced}>
        <p class="codepuppy-ext-dnote" data-package-catalog-gone="">{t("codepuppy.ext.packageCatalogGone")}</p>
      </Show>
      {/* 能力来自账本(已安装)时用管理页的形制;来自目录时(安装前,或账本读不出)用目录详情的形制。 */}
      <Show
        when={props.installed}
        fallback={
          <>
            <Show when={cloudEntries().length > 0}>
              <section class="codepuppy-ext-dsec" data-package-cloud={props.packageId}>
                <h3 class="codepuppy-ext-dsec-t">{t("codepuppy.ext.cloudPipelines")}</h3>
                {cloudForms()}
              </section>
            </Show>
            <Show when={props.view}>
              {(view) => (
                <section class="codepuppy-ext-dsec" data-package-capabilities={props.packageId}>
                  <h3 class="codepuppy-ext-dsec-t">{t("codepuppy.ext.packageComponentsTitle")}</h3>
                  {/* `#697` 第 5 跳:逐组件一行(root + 各 leaf),被跳过的组件带具名原因。 */}
                  <For each={view().components}>
                    {(component) => {
                      const shown = packageComponentPresentation(component)
                      return (
                        <div class="codepuppy-ext-package-component" data-package-component={component.componentId} data-included={component.included ? "true" : "false"}>
                          <FactRow label={t(shown.roleKey as never)}>
                            <code class="codepuppy-ext-package-component-id">{component.componentId}</code>
                            <span class="codepuppy-ext-package-component-req" data-required={component.required ? "true" : "false"}>
                              {t(shown.requirementKey as never)}
                            </span>
                            <span class="codepuppy-ext-package-component-state" data-included={component.included ? "true" : "false"}>
                              {t(shown.stateKey as never)}
                            </span>
                          </FactRow>
                          <Show when={shown.skipReasonKey}>
                            {(reasonKey) => (
                              <p class="codepuppy-ext-package-component-why" data-skip-reason={component.skipReasonCode}>
                                {t(reasonKey() as never)}
                              </p>
                            )}
                          </Show>
                        </div>
                      )
                    }}
                  </For>
                  <FactRow label={t("codepuppy.ext.packagePrerequisiteStatus")}>
                    <span class="codepuppy-ext-package-state" data-prerequisite={view().prerequisites.status}>
                      {t(packagePresentation(view()).prerequisiteKey)}
                    </span>
                    <PrerequisiteBadges items={prerequisites()} />
                  </FactRow>
                </section>
              )}
            </Show>
          </>
        }
      >
        <Show when={cloudEntries().length > 0}>
          <section class="codepuppy-ext-kv-sec" data-package-cloud={props.packageId}>
            <h3>{t("codepuppy.ext.cloudPipelines")}</h3>
            {cloudForms()}
          </section>
        </Show>
        <section class="codepuppy-ext-kv-sec" data-package-capabilities={props.packageId}>
          <h3>{t("codepuppy.ext.packageIncludes")}</h3>
          <For each={groups()}>
            {(group) => (
              <div class="codepuppy-ext-kv-row" data-package-component-group={group.kind}>
                <span class="k">{typeLabel(group.kind)}</span>
                <span class="v codepuppy-ext-package-names">
                  <For each={group.names}>{(name) => <code data-package-component-name="">{name}</code>}</For>
                </span>
              </div>
            )}
          </For>
          <Show when={prerequisites().length > 0}>
            <div class="codepuppy-ext-kv-row">
              <span class="k">{t("codepuppy.ext.packagePrerequisiteStatus")}</span>
              <span class="v">
                <PrerequisiteBadges items={prerequisites()} />
              </span>
            </div>
          </Show>
        </section>
        <Show when={mcpNames().length > 0}>
          <section class="codepuppy-ext-kv-sec">
            <h3>{t("codepuppy.ext.detailTools")}</h3>
            <For each={mcpNames()}>
              {(name) => {
                const service = () => props.inventory?.services.find((item) => item.source === "mcp" && item.origin === name)
                return (
                  <div class="codepuppy-ext-kv-row" data-package-mcp-tools={name}>
                    <span class="k">{name}</span>
                    <span class="v codepuppy-ext-package-names">
                      <Show when={service()} fallback={t("codepuppy.ext.packageToolsNotConnected")}>
                        {(found) => <For each={found().tools}>{(tool) => <code>{tool.identity.name}</code>}</For>}
                      </Show>
                    </span>
                  </div>
                )
              }}
            </For>
          </section>
        </Show>
      </Show>
    </>
  )
}
