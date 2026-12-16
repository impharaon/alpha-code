// 输入框未发送草稿的本机留存(INT-desktop I-18):窗口重载、应用重启之后,同一个会话(或新对话页)输入框里没发的文字还在。
// 按下发送即清除、未确认受理才写回 —— 已经发出去的文字不会在重载后复活。
// 只留文字:提及与附件(可能是整段图片数据)不进本机存储。不设条数上限:每一份没发的草稿都留到发出或被用户清空为止。
const STORAGE_KEY = "codepuppy.composer.drafts"

type Entry = { text: string; at: number }

function readAll(): Record<string, Entry> {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}")
    if (!parsed || typeof parsed !== "object") return {}
    return Object.fromEntries(
      Object.entries(parsed).filter(
        (entry): entry is [string, Entry] =>
          typeof entry[1]?.text === "string" && entry[1].text !== "" && typeof entry[1]?.at === "number",
      ),
    )
  } catch {
    return {}
  }
}

/** 这份草稿上次留下的文字;没有 = undefined。 */
export function persistedComposerDraft(key: string): string | undefined {
  return readAll()[key]?.text
}

/** 写下(空文字 = 清除)这份草稿。存储不可用时静默放弃:留存是体贴,不是发送的前提。 */
export function persistComposerDraft(key: string, text: string) {
  try {
    const all = readAll()
    if (text) all[key] = { text, at: Date.now() }
    else delete all[key]
    localStorage.setItem(STORAGE_KEY, JSON.stringify(all))
  } catch {
    // 存储满 / 不可用:不影响输入与发送。
  }
}
