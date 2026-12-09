// 扩展存储手动回收(REQ-090/#253):快照、重新检查、立即回收;本机存储按类的占用(#2000)。renderer 只拿聚合数字,不见路径。
import type { StorageUsage } from "../../shared/domain-services"
import type { ExtensionStorageResult, ExtensionStorageSnapshot } from "../../shared/settings-adapters"

export type { StorageUsage, StorageUsageCategory } from "../../shared/domain-services"
export type { ExtensionStorageResult, ExtensionStorageSnapshot } from "../../shared/settings-adapters"

export const storageService = {
  snapshot: (): Promise<ExtensionStorageSnapshot> => window.api.extensionStorage.snapshot(),
  inspect: (): Promise<ExtensionStorageResult> => window.api.extensionStorage.inspect(),
  collect: (): Promise<ExtensionStorageResult> => window.api.extensionStorage.collect(),
  usage: (): Promise<StorageUsage> => window.api.storageUsage(),
}
