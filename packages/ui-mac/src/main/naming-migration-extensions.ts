// Read-only historical artifacts required by the already shipped naming migration.
// Its rewrite/undo steps are unchanged. No runtime installer reads or writes this format.
// Receipt and grant validation below retain the retired readers' existing predicates.
import fs from "node:fs"
import path from "node:path"
import type { InstallReceipt } from "../preload/types"
import { isExtensionName } from "../shared/extension-name"
import { isSafeCapability } from "../shared/ext-capability-authorization"

const LEDGER_FILE = "installs.json"
const RECEIPT_TYPES = new Set(["mcp", "skill", "agent", "command", "plugin", "bundle", "cloud"])
const RECEIPT_SCOPES = new Set(["global", "project"])
// REQ-063:imported-claude / imported-agents = 外部生态(.claude / .agents)转换导入,来源可溯
const RECEIPT_ORIGINS = new Set(["catalog", "created", "imported", "imported-claude", "imported-agents"])


type LedgerRead = { receipts: InstallReceipt[]; warning?: string }
function ledgerPath(root: string) { return path.join(root, LEDGER_FILE) }
function validateReceipt(receipt: InstallReceipt): string | null {
  if (!receipt || typeof receipt !== "object") return "receipt must be an object"
  if (typeof receipt.id !== "string" || !receipt.id || receipt.id.length > 200) return "invalid id"
  // eslint-disable-next-line no-control-regex
  if (/[\x00-\x1f\x7f]/.test(receipt.id)) return "invalid id"
  if (typeof receipt.name !== "string" || !isExtensionName(receipt.name)) return "invalid name"
  if (!RECEIPT_TYPES.has(receipt.type)) return "invalid type"
  if (!RECEIPT_SCOPES.has(receipt.scope)) return "invalid scope"
  if (!RECEIPT_ORIGINS.has(receipt.origin)) return "invalid origin"
  if (typeof receipt.installedAt !== "string" || Number.isNaN(Date.parse(receipt.installedAt)))
    return "invalid installedAt"
  if (receipt.version !== undefined && typeof receipt.version !== "string") return "invalid version"
  // REQ-105(#319):digest 只有「合法格式」与「不在场」两种状态。半个字符串会被呈现层当成
  // 一个真 digest 展示,那正是 AC5 要禁的「把未验证的东西表示为已审计」。
  if (receipt.payloadDigest !== undefined && !/^sha256:[0-9a-f]{64}$/.test(String(receipt.payloadDigest)))
    return "invalid payloadDigest"
  if (receipt.configKey !== undefined && typeof receipt.configKey !== "string") return "invalid configKey"
  if (receipt.files !== undefined) {
    if (!Array.isArray(receipt.files)) return "invalid files"
    for (const file of receipt.files) {
      if (typeof file !== "string" || !path.isAbsolute(file)) return `files must be absolute paths: ${String(file)}`
    }
  }
  return null
}

function coerceReceipts(parsed: unknown): { receipts: InstallReceipt[]; dropped: number } {
  if (!parsed || typeof parsed !== "object") return { receipts: [], dropped: 0 }
  const raw = (parsed as { receipts?: unknown }).receipts
  if (!Array.isArray(raw)) return { receipts: [], dropped: 0 }
  const receipts: InstallReceipt[] = []
  let dropped = 0
  for (const entry of raw) {
    if (validateReceipt(entry as InstallReceipt) === null) receipts.push(entry as InstallReceipt)
    else dropped += 1
  }
  return { receipts, dropped }
}

/** Read the ledger under `root`. Missing file/dir → empty; corrupt file → empty + warning (no clobber). */
export function readLedger(root: string): LedgerRead {
  const file = ledgerPath(root)
  let text: string
  try {
    text = fs.readFileSync(file, "utf8")
  } catch {
    return { receipts: [] }
  }
  try {
    const { receipts, dropped } = coerceReceipts(JSON.parse(text))
    return dropped > 0 ? { receipts, warning: `${dropped} invalid receipt(s) ignored in ${file}` } : { receipts }
  } catch (error) {
    return { receipts: [], warning: `installs.json unreadable (${error instanceof Error ? error.message : "parse error"}): ${file}` }
  }
}


export function grantKeyFor(kind: string, name: string) { return `${kind}--${name}` }
export function readCapabilityGrant(root: string, key: string) {
  if (!/^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$/.test(key)) return null
  try {
    const parsed: unknown = JSON.parse(fs.readFileSync(path.join(root, "ext-store", key, "grants.json"), "utf8"))
    if (!record(parsed) || parsed.v !== 1 || parsed.key !== key || typeof parsed.txId !== "string" || typeof parsed.grantedAt !== "string" || !Array.isArray(parsed.capabilities) || !parsed.capabilities.every(isSafeCapability)) return null
    return { capabilities: parsed.capabilities }
  } catch { return null }
}
export function probeTransactionJournals(root: string) {
  if (!path.isAbsolute(root)) return { entries: [], unreadableDir: true }
  const directory = path.join(root, "ext-tx", "journal")
  let names: string[]
  try { names = fs.readdirSync(directory).filter(name => name.endsWith(".json")).sort() }
  catch (cause) { return { entries: [], unreadableDir: (cause as NodeJS.ErrnoException).code !== "ENOENT" } }
  return { entries: names.map(name => {
    try {
      const journal: unknown = JSON.parse(fs.readFileSync(path.join(directory, name), "utf8"))
      return { terminal: record(journal) && typeof journal.txId === "string" && ["committed", "rolled-back", "aborted", "uninstalled"].includes(String(journal.state)) }
    } catch { return { terminal: false } }
  }), unreadableDir: false }
}
function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }
