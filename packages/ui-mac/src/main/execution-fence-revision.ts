import type { FenceRevisionAck, FenceRevisionCommand } from "../../../ext/host/shared/execution-wire"
import { WRITE_PROBE_TIMEOUT_MS } from "../../../ext/host/main/workspace-write-probe"

export function createFenceRevisionRequester(post: (command: FenceRevisionCommand) => void) {
  const pending = new Map<number, (reply: FenceRevisionAck) => void>()
  let closed = false
  return {
    request(command: FenceRevisionCommand): Promise<FenceRevisionAck> {
      const failed = (detail: string): FenceRevisionAck => ({
        type: "fence-revision-failed",
        revision: command.revision,
        detail,
      })
      if (closed) return Promise.resolve(failed("engine not running"))
      return new Promise((resolve) => {
        const settle = (reply: FenceRevisionAck) => {
          clearTimeout(timer)
          pending.delete(command.revision)
          resolve(reply)
        }
        const timer = setTimeout(() => settle(failed("fence revision reply timed out")), WRITE_PROBE_TIMEOUT_MS)
        pending.set(command.revision, settle)
        try {
          post(command)
        } catch {
          settle(failed("could not reach the engine"))
        }
      })
    },
    receive(value: unknown) {
      if (
        !value ||
        typeof value !== "object" ||
        !("type" in value) ||
        !("revision" in value) ||
        typeof value.revision !== "number"
      )
        return false
      if (value.type === "fence-revision-ack") {
        pending.get(value.revision)?.({ type: value.type, revision: value.revision })
        return true
      }
      if (value.type !== "fence-revision-failed" || !("detail" in value) || typeof value.detail !== "string")
        return false
      pending.get(value.revision)?.({ type: value.type, revision: value.revision, detail: value.detail })
      return true
    },
    close() {
      closed = true
      pending.forEach((settle, revision) =>
        settle({ type: "fence-revision-failed", revision, detail: "engine not running" }),
      )
    },
  }
}
