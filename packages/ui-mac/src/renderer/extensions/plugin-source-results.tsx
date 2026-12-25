import { createEffect, createMemo, createResource, createSignal, For, Show, onCleanup, type JSX } from "solid-js"
import type { CandidateV1, SourceSearchResultV1, SourceStatusV1 } from "../../main/plugin-sources"
import { PLUGIN_SOURCE_ORDER, allPluginSourcesSucceeded, type InstallOutcomeV1 } from "../../../../ext/host/shared/plugin-install"
import { t } from "../i18n"
import { iconForRow, PackageLogo } from "./ext-presentation"
import { pluginSourceLabelKey, pluginInstallFailureDetail, pluginInstallFailureKey, pluginSourceFailureKey, pluginSourceStageKey } from "./ext-package-presentation"
import { Button, InlineNotice } from "../design-system"

export type SourceInstallResult = { ok: true; packageId: string; displayName: string } | (Extract<InstallOutcomeV1, { ok: false }> & { message?: string }) | undefined

/** Search owns pending selection only; main owns order, identity, installation and status. */
export function PluginSourceResults(props: {
  query: string
  localPackageIds?: string[]
  /** 定制中心本页已经列出的目录条目:目录来源里的同一条不再列第二遍。 */
  shownIds?: string[]
  localMatchCount?: number
  search(query: string, progress?: (result: SourceSearchResultV1) => void): Promise<SourceSearchResultV1>
  install(candidate: CandidateV1): Promise<SourceInstallResult>
  /** The Hub renders its existing installed row/menu, without another management implementation. */
  installedMenu(packageId: string): JSX.Element
}) {
  const [query, setQuery] = createSignal(props.query)
  createEffect(() => {
    const next = props.query
    if (next === query()) return
    const timer = setTimeout(() => setQuery(next), 250)
    onCleanup(() => clearTimeout(timer))
  })
  const [progress, setProgress] = createSignal<SourceSearchResultV1>()
  const [retrying, setRetrying] = createSignal(false)
  // AC-13: when this window first saw each source failure (main's status carries no clock of its own).
  const failureSeen = new Map<string, string>()
  let revision = 0
  /** The last settled answer of the current run; a whole-search failure leaves nothing to keep. */
  let shown: SourceSearchResultV1 | undefined
  onCleanup(() => { revision++ })
  const [result, { refetch }] = createResource<SourceSearchResultV1, string>(query, async value => {
    const run = ++revision
    // B5 / AC-11: the same query again keeps the results other sources already showed until each one settles anew;
    // another query shows only its own.
    const kept = shown?.query === value ? keptSources(shown) : undefined
    shown = undefined
    setRetrying(!!kept)
    setProgress(kept)
    const answer = mergeSourceGenerations(kept, await props.search(value, partial => {
      if (run === revision && partial.query === props.query) setProgress(mergeSourceGenerations(kept, partial))
    }))
    if (run === revision) shown = answer
    return answer
  })
  // §4.6(`#1950`):整体失败与单个来源失败都可以重试 —— 重跑同一个查询。
  const retry = () => void refetch()
  const current = (): SourceSearchResultV1 | undefined => !result.error && result()?.query === props.query && !result.loading ? result() : progress()?.query === props.query ? progress() : undefined
  const failedSources = () => (current()?.sources ?? []).flatMap((source) => source.status === "failed" ? [source] : [])
  const seenAt = (searchId: string, source: string) => {
    const key = searchId + "\u0000" + source
    if (!failureSeen.has(key)) failureSeen.set(key, new Date().toISOString())
    return failureSeen.get(key)!
  }
  const candidates = createMemo(() => {
    const all = current()?.candidates ?? []
    return all.filter(candidate => !candidate.installed || !props.localPackageIds?.includes(candidate.installed.packageId)).filter(candidate => !props.shownIds?.includes(candidate.id)).filter(
      (candidate) =>
        !candidate.sameAs || !all.some((other) => other.id === candidate.sameAs && other.id !== candidate.id),
    )
  })
  return (
    <section data-source-results="" aria-live="polite">
      <Show when={result.loading || query() !== props.query}>
        <p class="codepuppy-ext-dnote" data-source-retrying={retrying() && result.loading ? "" : undefined}>
          {retrying() && result.loading ? t("codepuppy.ext.sourceRetrying") : t("codepuppy.timeline.hub.searching", { name: props.query })}
        </p>
      </Show>
      <Show when={result.error}>
        <p class="codepuppy-ext-import-err">
          {t("codepuppy.ext.sourceSearchFailed")}
          <Button size="xs" variant="ghost" data-source-retry="" onClick={retry}>{t("codepuppy.ext.retry")}</Button>
        </p>
      </Show>
      <For each={failedSources()}>
        {(source) => (
          <SourceFailureNotice
            source={source}
            reference={current()!.searchId}
            at={seenAt(current()!.searchId, source.source)}
            retrying={result.loading}
            retry={retry}
          />
        )}
      </For>
      <Show when={current()}>
        <div class="codepuppy-ext-secrow">
          <span class="codepuppy-ext-overline">
            {t("codepuppy.ext.sourceSearchResults", { count: candidates().length + (props.localMatchCount ?? 0) })}
          </span>
        </div>
        <Show when={!result.loading && !candidates().length && !props.localMatchCount && allPluginSourcesSucceeded(current()?.sources)}>
          <p class="codepuppy-ext-dnote">{t("codepuppy.ext.sourceNoMatches")}</p>
        </Show>
        <PluginSourceChoices candidates={candidates()} install={props.install} installedMenu={props.installedMenu} />
      </Show>
    </section>
  )
}


/** The sources of a shown view that a retry keeps: only settled ones that returned, with their own results. */
function keptSources(shown: SourceSearchResultV1): SourceSearchResultV1 | undefined {
  const sources = shown.sources.filter((source) => source.status === "ok")
  if (!sources.length) return undefined
  const settled = new Set(sources.map((source) => source.source))
  return { ...shown, sources, candidates: shown.candidates.filter((candidate) => settled.has(candidate.source)) }
}

/**
 * B5 / AC-11:同一查询的新一代按来源合并 —— 新一代已结算的来源覆盖它自己,还没结算的来源沿用上一代的可用结果;
 * 顺序沿用 main 的来源顺序。换了查询(或没有上一代)就只是新一代本身。
 */
export function mergeSourceGenerations(kept: SourceSearchResultV1 | undefined, next: SourceSearchResultV1): SourceSearchResultV1 {
  if (!kept || kept.query !== next.query) return next
  const settled = new Set(next.sources.map((source) => source.source))
  const carried = kept.sources.filter((source) => !settled.has(source.source))
  if (!carried.length) return next
  const carriedIds = new Set(carried.map((source) => source.source))
  const order = (source: CandidateV1["source"]) => PLUGIN_SOURCE_ORDER.indexOf(source)
  return {
    ...next,
    sources: [...next.sources, ...carried].toSorted((left, right) => order(left.source) - order(right.source)),
    candidates: [...next.candidates, ...kept.candidates.filter((candidate) => carriedIds.has(candidate.source))].toSorted((left, right) => order(left.source) - order(right.source)),
  }
}

/** AC-13:一个来源的失败 —— 已知阶段、原因与记录时刻,可复制的脱敏摘要,按原词重试。 */
function SourceFailureNotice(props: { source: Extract<SourceStatusV1, { status: "failed" }>; reference: string; at: string; retrying: boolean; retry: () => void }) {
  const [open, setOpen] = createSignal(false)
  const [copied, setCopied] = createSignal(false)
  const label = () => t(pluginSourceLabelKey(props.source.source))
  const summary = () => t("codepuppy.ext.sourceDiagnostic", { source: label(), stage: t(pluginSourceStageKey(props.source.reason)), detail: props.source.detail, at: props.at, reference: props.reference })
  const copy = () => void navigator.clipboard?.writeText(summary()).then(() => setCopied(true), () => setCopied(false))
  return (
    <div data-source-failure={props.source.source}>
      <InlineNotice
        tone="warning"
        title={label()}
        actions={
          <>
            <Button size="xs" variant="ghost" data-source-diagnose="" aria-expanded={open()} onClick={() => setOpen(!open())}>
              {open() ? t("codepuppy.ext.sourceDiagnoseHide") : t("codepuppy.ext.sourceDiagnose")}
            </Button>
            <Button size="xs" variant="secondary" icon="refresh" data-source-retry="" disabled={props.retrying} onClick={() => props.retry()}>
              {t("codepuppy.ext.sourceRetrySameQuery")}
            </Button>
          </>
        }
      >
        <span>{t(pluginSourceFailureKey(props.source.reason))}</span>
        <Show when={open()}>
          <span class="codepuppy-ext-dnote" data-source-diagnostic="">
            {summary()}
            <Button size="xs" variant="ghost" icon={copied() ? "check" : "copy"} data-source-copy="" onClick={copy}>
              {copied() ? t("codepuppy.ext.sourceDiagnosticCopied") : t("codepuppy.ext.sourceCopyDiagnostic")}
            </Button>
          </span>
        </Show>
      </InlineNotice>
    </div>
  )
}

/** The same item row/action serves source queries and a captured marketplace's individual choices. */
export function PluginSourceChoices<C extends Pick<CandidateV1, "id" | "displayName" | "description" | "installed"> & { source: CandidateV1["source"] | "local-folder" }>(props: {
  candidates: C[]
  install(candidate: C): Promise<SourceInstallResult>
  installedMenu(packageId: string): JSX.Element
}) {
  const [busy, setBusy] = createSignal<string[]>([])
  const [errors, setErrors] = createSignal<Record<string, string>>({})
  const [installed, setInstalled] = createSignal<Record<string, string>>({})
  const install = async (candidate: C) => {
    if (busy().includes(candidate.id)) return
    setBusy((list) => [...list, candidate.id])
    setErrors((errors) => ({ ...errors, [candidate.id]: "" }))
    try {
      const outcome = await props.install(candidate)
      if (!outcome) return
      if (!outcome.ok) {
        setErrors((errors) => ({ ...errors, [candidate.id]: outcome.message ?? [t(pluginInstallFailureKey(outcome.code)), pluginInstallFailureDetail(outcome)].filter(Boolean).join(" ") }))
        return
      }
      setInstalled((current) => ({ ...current, [candidate.id]: outcome.packageId }))
    } catch {
      setErrors((errors) => ({ ...errors, [candidate.id]: t("codepuppy.ext.sourceInstallFailed") }))
    } finally {
      setBusy((list) => list.filter((id) => id !== candidate.id))
    }
  }
  return (
        <div class="codepuppy-ext-grid">
          <For each={props.candidates}>
            {(candidate) => {
              const packageId = () => candidate.installed?.packageId ?? installed()[candidate.id]
              return (
                <div data-source-candidate={candidate.id}>
                  <Show
                    when={packageId()}
                    fallback={
                      <div class="codepuppy-ext-kit">
                        <span class="codepuppy-ext-kit-ic" style={{ background: iconForRow(undefined, "plugin", candidate.displayName).color }}><PackageLogo fallback={candidate.displayName} /></span>
                        <div class="codepuppy-ext-kit-body">
                          <div class="codepuppy-ext-kit-ttl">
                            <b>{candidate.displayName}</b>
                            <span class="codepuppy-ext-chip">{t(pluginSourceLabelKey(candidate.source))}</span>
                          </div>
                          <div class="codepuppy-ext-kit-desc">{candidate.description}</div>
                          <Show when={errors()[candidate.id]}>
                            {(error) => <p class="codepuppy-ext-card-err">{error()}</p>}
                          </Show>
                          <Show when={busy().includes(candidate.id)}>
                            <span>{t("codepuppy.timeline.hub.installing", { name: candidate.displayName })}</span>
                          </Show>
                        </div>
                        <button
                          class="codepuppy-ext-add"
                          aria-label={t("codepuppy.ext.sourceInstallName", { name: candidate.displayName })}
                          disabled={busy().includes(candidate.id)}
                          onClick={() => void install(candidate)}
                        >
                          +
                        </button>
                      </div>
                    }
                  >
                    {(id) => props.installedMenu(id())}
                  </Show>
                </div>
              )
            }}
          </For>
        </div>
  )
}
