// 设置「工具与网络」的联网部分(#1994,DESIGN-desktop-sole-authority-and-ux §4.5.2;样张 #perm-settings):
// 一张表列出始终允许的站点(用户全局)与本次运行的一次放行(租约),都能移除;撤销与审批卡共用 main 的同一个服务。
import { createEffect, createMemo, createSignal, onCleanup, Show } from "solid-js"
import type { EgressRevocation, EgressSettings, NetworkEgressApi } from "../../../../ext/host/shared/network-egress-wire"
import { Badge, Button, DataTable, InlineNotice } from "../design-system"
import { t } from "../i18n"

type GrantRow = {
  key: string
  target: string
  domain: boolean
  state: "always" | "run"
  at: string
  time: string
  site?: string
}

export function SettingsNetworkEgress(props: { api?: NetworkEgressApi }) {
  const [settings, setSettings] = createSignal<EgressSettings>()
  const [failed, setFailed] = createSignal(false)
  const [busy, setBusy] = createSignal<string>()
  const [retry, setRetry] = createSignal<EgressRevocation>()
  createEffect(() => {
    const api = props.api
    if (!api) return
    let disposed = false
    let requested = 0
    const load = async () => {
      const current = ++requested
      try {
        const result = await api.settings()
        if (disposed || current !== requested) return
        if (!result.ok) { setFailed(true); return }
        setSettings(result.value)
      } catch { if (!disposed && current === requested) setFailed(true) }
    }
    const unsubscribe = api.subscribe((event) => { if (event.kind === "settings") void load() })
    void load()
    onCleanup(() => { disposed = true; unsubscribe() })
  })
  const available = () => { const current = settings(); return current?.available ? current : undefined }
  const revoke = async (revocation: EgressRevocation) => {
    if (busy() || !props.api) return
    setBusy(JSON.stringify(revocation))
    setFailed(false)
    try {
      const result = await props.api.revoke(revocation)
      if (!result.ok) { setFailed(true); setRetry(revocation) }
      else setRetry(undefined)
    } catch { setFailed(true); setRetry(revocation) }
    finally { setBusy(undefined) }
  }
  // DataTable rows carry display cells only; what each row revokes is looked up by its key.
  const revocations = new Map<string, EgressRevocation>()
  const rows = createMemo((): GrantRow[] => {
    const current = available()
    revocations.clear()
    if (!current) return []
    const sites = current.sites.map((entry): GrantRow => ({
      key: `site:${JSON.stringify(entry.site)}`,
      target: entry.site.value,
      domain: entry.site.kind === "domain",
      state: "always",
      at: entry.at,
      time: new Date(entry.at).toLocaleString(),
      site: entry.site.value,
    }))
    current.sites.forEach((entry) => revocations.set(`site:${JSON.stringify(entry.site)}`, { site: entry.site }))
    const leases = current.leases.map((lease): GrantRow => ({
      key: `lease:${lease.leaseId}`,
      target: `${lease.destination.host}:${lease.destination.port}`,
      domain: false,
      state: "run",
      at: new Date(lease.grantedAt).toISOString(),
      time: new Date(lease.grantedAt).toLocaleString(),
    }))
    current.leases.forEach((lease) => revocations.set(`lease:${lease.leaseId}`, { leaseId: lease.leaseId }))
    return [...sites, ...leases].sort((a, b) => b.at.localeCompare(a.at))
  })
  return <Show when={available()}>{(current) => <section class="codepuppy-settings-section" data-network-egress-settings>
    <Show when={failed()}>
      <InlineNotice tone="error" actions={<Show when={retry()}>{(revocation) => <Button size="sm" disabled={!!busy()} onClick={() => void revoke(revocation())}>{t("codepuppy.network.retry")}</Button>}</Show>}>
        <span>{t("codepuppy.network.revokeFailed")}</span>
      </InlineNotice>
    </Show>
    <Show when={current().persistence !== "ok"}><InlineNotice tone="warning"><span>{t("codepuppy.network.storageFailed")}</span></InlineNotice></Show>
    <DataTable
      label={t("codepuppy.network.sitesTitle")}
      title={<>{t("codepuppy.network.sitesTitle")} <span class="faint num">{rows().length}</span></>}
      dense
      rows={rows()}
      rowKey={(row) => row.key}
      columns={[
        { key: "target", label: t("codepuppy.network.siteColumn"), render: (row) => <span class={row.domain ? undefined : "mono"}>{row.target}<Show when={row.domain}> <span class="faint">{t("codepuppy.network.includesSubdomains")}</span></Show></span> },
        { key: "state", label: t("codepuppy.network.stateColumn"), render: (row) => <Badge tone={row.state === "always" ? "success" : "outline"}>{t(row.state === "always" ? "codepuppy.network.alwaysAllowed" : "codepuppy.network.thisRun")}</Badge> },
        { key: "at", label: t("codepuppy.network.timeColumn"), sortable: true, dim: true, render: (row) => <span class="num">{row.time}</span> },
        {
          key: "remove",
          label: "",
          align: "right",
          render: (row) => (
            <span {...(row.site ? { "data-network-egress-site": row.site } : { "data-network-egress-lease": row.target })}>
              <Button size="xs" variant="ghost" loading={busy() === JSON.stringify(revocations.get(row.key))} disabled={!!busy()} onClick={() => { const revocation = revocations.get(row.key); if (revocation) void revoke(revocation) }}>{t("codepuppy.settings.capabilityRemove")}</Button>
            </span>
          ),
        },
      ]}
    />
    <Show when={current().passes.length}>
      <DataTable
        label={t("codepuppy.network.passesTitle")}
        title={t("codepuppy.network.passesTitle")}
        dense
        rows={current().passes.map((entry) => ({ key: `${entry.destination.host}:${entry.destination.port}`, count: entry.count, firstAt: entry.firstAt, lastAt: entry.lastAt }))}
        rowKey={(row) => row.key}
        columns={[
          { key: "key", label: t("codepuppy.network.siteColumn"), render: (row) => <span class="mono" data-network-egress-pass={row.key}>{row.key}</span> },
          { key: "count", label: t("codepuppy.network.passCountColumn"), align: "right", sortable: true, render: (row) => <span class="num">{row.count}</span> },
          { key: "firstAt", label: t("codepuppy.network.firstPassColumn"), sortable: true, dim: true, render: (row) => <time class="num" dateTime={row.firstAt}>{new Date(row.firstAt).toLocaleString()}</time> },
          { key: "lastAt", label: t("codepuppy.network.lastPassColumn"), sortable: true, dim: true, render: (row) => <time class="num" dateTime={row.lastAt}>{new Date(row.lastAt).toLocaleString()}</time> },
        ]}
      />
    </Show>
  </section>}</Show>
}
