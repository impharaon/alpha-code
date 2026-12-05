// Renderer half of the deep-link exactly-once rule (REQ-089 AC4).
//
// The window buffer IS the queue; the event is only a wake-up signal and deliberately carries no
// payload. That makes double consumption structurally impossible: a listener cannot read the
// deliveries off the event, so the only way to obtain them is to drain the buffer — and draining
// empties it. A layout that remounts, or a listener that fires before the layout mounts, therefore
// sees each delivery exactly once.
//
// Main keeps its own copy of a batch until this side acknowledges the batch id, and re-queues it
// if the renderer dies first (`main/deep-link-queue.ts`). That retry is what closes the in-flight
// hole; this publisher is the other half of it — a batch id already published into THIS document
// is never published twice. The set is per document on purpose: a reload takes the buffer with it,
// so after one the same batch SHOULD arrive again.

import { onCleanup } from "solid-js"
import { DEEP_LINK_EVENT, type DeepLinkBatch, type DeepLinkDelivery } from "../shared/route-manifest"

declare global {
  interface Window {
    __codepuppyDeepLinks?: DeepLinkDelivery[]
  }
}

export interface DeepLinkBufferTarget {
  __codepuppyDeepLinks?: DeepLinkDelivery[]
  dispatchEvent: (event: Event) => boolean
}

/**
 * One publisher per document. Returns whether the batch was newly published; either way the caller
 * must acknowledge it, because "already in this document's buffer" is as final as "put there now".
 */
export function createDeepLinkPublisher(target: DeepLinkBufferTarget) {
  const published = new Set<number>()
  return (batch: DeepLinkBatch): boolean => {
    if (published.has(batch.id)) return false
    published.add(batch.id)
    if (batch.links.length === 0) return false
    target.__codepuppyDeepLinks = [...(target.__codepuppyDeepLinks ?? []), ...batch.links]
    target.dispatchEvent(new CustomEvent(DEEP_LINK_EVENT))
    return true
  }
}

// ── Receiving end (#1911:随冻结 app 删除的 `pages/layout/deep-links.ts` 回到自有渲染端) ──────────────────
// It validates the shape of the decoded deliveries, drains the buffer and dispatches them. It owns no URL
// parsing, no scheme literal and no route/query schema: the navigation target is whatever the manifest
// decoded (`link.href`), never a path this side assembles. route-authority-ratchet.test.ts holds this file
// to the full rule set; route-deep-link-consumer.test.ts executes it.

/** The wake-up event's name, under the name the ratchet's wiring pin reads. */
export const deepLinkEvent = DEEP_LINK_EVENT

const isDelivery = (value: unknown): value is DeepLinkDelivery => {
  if (typeof value !== "object" || value === null) return false
  const link = value as Record<string, unknown>
  return (
    typeof link.deepLinkId === "string" &&
    typeof link.directory === "string" &&
    link.directory.length > 0 &&
    typeof link.href === "string" &&
    link.href.length > 0 &&
    (link.prompt === undefined || typeof link.prompt === "string")
  )
}

const deliveriesFor = (deepLinkId: string, links: readonly unknown[]) => links.filter(isDelivery).filter((link) => link.deepLinkId === deepLinkId)

export const collectOpenProjectDeepLinks = (links: readonly unknown[]) => deliveriesFor("open-project", links)

export const collectNewSessionDeepLinks = (links: readonly unknown[]) => deliveriesFor("new-session", links)

/** Take everything buffered. The buffer is the queue: a second caller (remount, late listener) sees no replay. */
export const drainPendingDeepLinks = (target: Pick<DeepLinkBufferTarget, "__codepuppyDeepLinks">) => {
  const pending = target.__codepuppyDeepLinks ?? []
  if (pending.length === 0) return []
  target.__codepuppyDeepLinks = []
  return pending
}

export interface DeepLinkHandlers {
  /** Open (and by default navigate to) a project directory. */
  openProject: (directory: string, navigate: boolean) => void
  /** Navigate to the manifest-decoded href verbatim. */
  navigate: (href: string) => void
  /** Seed the session composer for a link that carried a prompt. */
  handoff: (directory: string, prompt: string) => void
}

/** Dispatch decoded deliveries in order; the target is `link.href`, passed through untouched. */
export const applyDeepLinks = (links: readonly unknown[], handlers: DeepLinkHandlers) => {
  for (const link of collectOpenProjectDeepLinks(links)) handlers.openProject(link.directory, true)
  for (const link of collectNewSessionDeepLinks(links)) {
    handlers.openProject(link.directory, false)
    if (link.prompt) handlers.handoff(link.directory, link.prompt)
    handlers.navigate(link.href)
  }
}

export interface DeepLinkConsumerDeps extends DeepLinkHandlers {
  /** Only the shell-hosted (local) engine may act on the shell's deliveries. */
  enabled: () => boolean
  /** The window whose buffer the shell publishes into. */
  buffer: () => Pick<DeepLinkBufferTarget, "__codepuppyDeepLinks">
}

/** The whole consumer, drain and dispatch included, as one function of the window's own primitives. */
export const createDeepLinkConsumer = (deps: DeepLinkConsumerDeps) => () => {
  // No local engine yet: return WITHOUT draining, so the delivery is still there at the next wake-up.
  if (!deps.enabled()) return
  applyDeepLinks(drainPendingDeepLinks(deps.buffer()), deps)
}

/** Subscribe for the owner's lifetime (the deep-link wake-up listener). */
export function makeEventListener(target: EventTarget, type: string, listener: () => void) {
  target.addEventListener(type, listener)
  onCleanup(() => target.removeEventListener(type, listener))
}
