import { SESSION_TOOL_NAMES, type SessionToolName } from "@opencode/util/codepuppy-execution"
import { hasEgressKeys, parseSessionRef, type SessionRef } from "./network-egress-wire"

export type UnfenceRequest = {
  type: "codepuppy.execution.unfence"
  id: string
  session: SessionRef
  messageID: string
  callID: string
  tool: SessionToolName
}
export type UnfenceReply = {
  type: "codepuppy.execution.unfence.reply"
  id: string
  granted: boolean
  reason?: "automation" | "undeclared" | "unknown-session"
}
export type FenceRevisionCommand = {
  type: "fence-revision"
  revision: number
  profile: string
  granted: readonly string[]
}
export type FenceRevisionAck =
  | { type: "fence-revision-ack"; revision: number }
  | { type: "fence-revision-failed"; revision: number; detail: string }

export function parseUnfenceRequest(value: unknown): UnfenceRequest | undefined {
  if (
    !hasEgressKeys(value, ["type", "id", "session", "messageID", "callID", "tool"]) ||
    value.type !== "codepuppy.execution.unfence"
  )
    return
  const session = parseSessionRef(value.session)
  if (
    !session ||
    typeof value.id !== "string" ||
    typeof value.messageID !== "string" ||
    typeof value.callID !== "string" ||
    !SESSION_TOOL_NAMES.includes(value.tool as SessionToolName)
  )
    return
  return {
    type: value.type,
    id: value.id,
    session,
    messageID: value.messageID,
    callID: value.callID,
    tool: value.tool as SessionToolName,
  }
}
export function parseUnfenceReply(value: unknown): UnfenceReply | undefined {
  if (
    !value ||
    typeof value !== "object" ||
    !("type" in value) ||
    value.type !== "codepuppy.execution.unfence.reply" ||
    !("id" in value) ||
    typeof value.id !== "string" ||
    !("granted" in value) ||
    typeof value.granted !== "boolean"
  )
    return
  const reason = "reason" in value ? value.reason : undefined
  if (reason !== undefined && reason !== "automation" && reason !== "undeclared" && reason !== "unknown-session") return
  return { type: value.type, id: value.id, granted: value.granted, ...(reason ? { reason } : {}) }
}
export function parseFenceRevision(value: unknown): FenceRevisionCommand | undefined {
  if (
    !hasEgressKeys(value, ["type", "revision", "profile", "granted"]) ||
    value.type !== "fence-revision" ||
    !Number.isSafeInteger(value.revision) ||
    Number(value.revision) <= 0 ||
    typeof value.profile !== "string" ||
    !Array.isArray(value.granted) ||
    !value.granted.every((path) => typeof path === "string")
  )
    return
  return { type: value.type, revision: Number(value.revision), profile: value.profile, granted: value.granted }
}
