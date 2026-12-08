// 本机存储按类的占用(#2000 样张 #settings-memory-storage「本机存储」):会话记录、扩展与组件、缓存、备份四类各占多少字节。
// 只回聚合字节数,不回路径(与扩展存储回收同一条 renderer 边界)。符号链接不跟,数不到的目录算 0,不报错。
import * as fs from "node:fs/promises"
import * as path from "node:path"
import type { StorageUsage, StorageUsageCategory } from "../shared/domain-services"

/** 一个目录(或文件)在磁盘上的字节数:按 lstat 递归累加普通文件;符号链接不跟、不计。 */
export async function diskBytes(target: string): Promise<number> {
  let stat
  try {
    stat = await fs.lstat(target)
  } catch {
    return 0
  }
  if (!stat.isDirectory()) return stat.isFile() ? stat.size : 0
  let names: string[]
  try {
    names = await fs.readdir(target)
  } catch {
    return 0
  }
  let total = 0
  for (const name of names) total += await diskBytes(path.join(target, name))
  return total
}

export const STORAGE_USAGE_ORDER: readonly StorageUsageCategory[] = ["sessions", "extensions", "cache", "backups"]

/** 各类对应的磁盘位置(由 main 按布局给出);同一处只该出现在一类里。 */
export async function storageUsage(roots: Record<StorageUsageCategory, readonly string[]>): Promise<StorageUsage> {
  const categories = await Promise.all(
    STORAGE_USAGE_ORDER.map(async (id) => ({ id, bytes: (await Promise.all(roots[id].map(diskBytes))).reduce((sum, bytes) => sum + bytes, 0) })),
  )
  return { total: categories.reduce((sum, category) => sum + category.bytes, 0), categories }
}
