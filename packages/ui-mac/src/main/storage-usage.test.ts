import { expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { storageUsage } from "./storage-usage"

// #2000 本机存储:四类各自的字节合计(以前只有缓存条目个数,没有大小)。符号链接不跟(不重复计到别处的文件),缺的目录算 0。
test("storage usage adds up bytes per category; nested folders count, links are not followed, missing roots are 0", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cp-usage-"))
  const write = (rel: string, bytes: number) => {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true })
    fs.writeFileSync(path.join(root, rel), Buffer.alloc(bytes))
  }
  write("data/opencode/opencode.db", 3000)
  write("data/opencode/storage/a/b.json", 200)
  write("packages/p1/file", 1000)
  write("runtimes/libreoffice/bin", 4000)
  write("cache/catalog.json", 50)
  fs.symlinkSync(path.join(root, "runtimes/libreoffice/bin"), path.join(root, "cache/link"))
  const usage = await storageUsage({
    sessions: [path.join(root, "data")],
    extensions: [path.join(root, "packages"), path.join(root, "runtimes")],
    cache: [path.join(root, "cache")],
    backups: [path.join(root, "backups-missing")],
  })
  expect(usage).toEqual({
    total: 3200 + 5000 + 50,
    categories: [
      { id: "sessions", bytes: 3200 },
      { id: "extensions", bytes: 5000 },
      // 链到 4000 字节组件的符号链接不重复计。
      { id: "cache", bytes: 50 },
      { id: "backups", bytes: 0 },
    ],
  })
})
