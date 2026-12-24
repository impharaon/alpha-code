import { randomUUID } from "node:crypto"
import { createHash } from "node:crypto"
import { readFileSync, realpathSync, statSync } from "node:fs"
import { Host } from "@opencode/plugin/host"
import { fileURLToPath } from "node:url"
import type { RuntimePluginHost } from "@opencode/plugin/codepuppy-runtime-plugins"
import type { HostCodeBeginReply, HostCodeBeginRequest, HostCodeSettle } from "../shared/host-code"

export function createHostCodeRequester(post: (message: HostCodeBeginRequest | HostCodeSettle) => void) {
  const pending = new Map<string, { type: string; complete(value: unknown): void }>()
  const request = (message: HostCodeBeginRequest | HostCodeSettle) =>
    new Promise<unknown>((resolve, reject) => {
      const timer = setTimeout(() => {
        pending.delete(message.requestId)
        reject(Error("runtime-unavailable"))
      }, 10_000)
      pending.set(message.requestId, {
        type: message.type + ".reply",
        complete(value) {
          clearTimeout(timer)
          pending.delete(message.requestId)
          resolve(value)
        },
      })
      try {
        post(message)
      } catch {
        clearTimeout(timer)
        pending.delete(message.requestId)
        reject(Error("runtime-unavailable"))
      }
    })
  const begin: RuntimePluginHost["begin"] = async (admitted, directory) => {
    try {
      const binding = admitted.binding
      const file =
        binding.materialization === "link"
          ? statSync(binding.sourceKey).isDirectory()
            ? Host.resolve({ directory: binding.sourceKey }).server
            : binding.sourceKey
          : undefined
      if (binding.materialization === "link" && !file) return { ok: false, code: "abi-incompatible" }
      const digest =
        binding.materialization === "copy"
          ? { kind: "pinned" as const, runtimeDigest: binding.runtimeDigest }
          : {
              kind: "observed" as const,
              entryDigest: `sha256:${createHash("sha256")
                .update(readFileSync(realpathSync(file!.startsWith("file:") ? fileURLToPath(file!) : file!)))
                .digest("hex")}` as const,
            }
      const reply = (await request({
        type: "host-code.begin",
        requestId: randomUUID(),
        packageId: admitted.packageId,
        scopeKey: admitted.scopeKey,
        entryId: admitted.entryId,
        directory,
        digest,
      })) as HostCodeBeginReply
      if (reply?.result?.ok === true && typeof reply.result.attemptId === "string" && reply.result.attemptId)
        return reply.result
      return { ok: false, code: reply?.result?.ok === false ? reply.result.code : "runtime-unavailable" }
    } catch {
      return { ok: false, code: "runtime-unavailable" }
    }
  }
  const settle: RuntimePluginHost["settle"] = async (attemptId, outcome) => {
    const reply = (await request({ type: "host-code.settle", requestId: randomUUID(), attemptId, ...outcome })) as {
      ok?: unknown
    }
    if (reply?.ok !== true) throw Error("runtime-unavailable")
  }
  return {
    begin,
    settle,
    receive(value: unknown): boolean {
      if (!value || typeof value !== "object") return false
      const message = value as Record<string, unknown>
      if (typeof message.requestId !== "string") return false
      const entry = pending.get(message.requestId)
      if (!entry || entry.type !== message.type) return false
      entry.complete(message)
      return true
    },
  }
}
