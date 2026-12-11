import type { UnattendedProfile } from "../../../schema/src/codepuppy-unattended"
import type { UnattendedLive } from "../../../ui-mac/src/main/codepuppy-sidecar-messages"

/** 由进程级 hubBridge 持有,Location 和插件重载共同消费这一份。 */
export function createUnattendedState() {
  const live = new Map<string, UnattendedLive["sessions"][number]>()
  const exited = new Set<string>()
  let seq = -1
  return {
    install(message: UnattendedLive) {
      if (message.seq <= seq) return false
      seq = message.seq
      live.clear()
      for (const entry of message.sessions) if (!exited.has(entry.promptID)) live.set(entry.sessionID, entry)
      return true
    },
    preparePrompt(event: { sessionID: string; messageID: string }) {
      const entry = live.get(event.sessionID)
      if (!entry || entry.promptID === event.messageID) return
      exited.add(entry.promptID)
      live.delete(event.sessionID)
    },
    async unattendedProfile(
      sessionID: string,
      requestAgent: string | undefined,
      session: (id: string) => Promise<{ agent?: string; parentID?: string }>,
    ): Promise<UnattendedProfile | undefined> {
      if (!live.size) return
      const seen = new Set<string>()
      let current: string | undefined = sessionID
      while (current && !seen.has(current)) {
        seen.add(current)
        const entry = live.get(current)
        if (entry) {
          const agent = current === sessionID ? requestAgent ?? (await session(current).catch(() => undefined))?.agent : entry.agent
          return entry.agent === "build" && agent === "build" ? "standard" : "none"
        }
        current = (await session(current).catch(() => undefined))?.parentID
      }
    },
  }
}

export type UnattendedState = ReturnType<typeof createUnattendedState>
