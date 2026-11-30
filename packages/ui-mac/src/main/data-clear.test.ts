import { prepareUserDataMigration } from "./user-data-migration"
import { resolveEngineStoragePaths } from "./engine-paths"
import { writeMigrationJson, migrationMarker } from "./sovereignty-migration"
// data-clear 单测(S23/C16)—— 内存 fs,验:分级清单、体积统计、桥链判别(只摘自有链)、
// 守卫根复核(越界拒删)、旧 shared 选择、单项失败不中断、logs 最后删。

import { describe, expect, test } from "bun:test"
import * as nodeFs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"

import * as DataClear from "./data-clear"

// ── 内存 fs:node = { kind: "file"|"dir"|"link", size?, target?, children? } ────────────
type MemNode =
  | { kind: "file"; size: number }
  | { kind: "dir" }
  | { kind: "link"; target: string }

class MemFs {
  nodes = new Map<string, MemNode>()
  failOn = new Set<string>()
  text = new Map<string, string>()

  addFile(p: string, size = 10) {
    this.mkdirs(path.dirname(p))
    this.nodes.set(p, { kind: "file", size })
  }
  addLink(p: string, target: string) {
    this.mkdirs(path.dirname(p))
    this.nodes.set(p, { kind: "link", target })
  }
  mkdirs(p: string) {
    let cur = "/"
    for (const seg of p.split("/").filter(Boolean)) {
      cur = path.join(cur, seg)
      if (!this.nodes.has(cur)) this.nodes.set(cur, { kind: "dir" })
    }
  }
  /** link 解析(单跳,够用):realpath 语义 */
  private resolve(p: string): string | null {
    const node = this.nodes.get(p)
    if (!node) return null
    if (node.kind === "link") {
      const target = path.isAbsolute(node.target) ? node.target : path.resolve(path.dirname(p), node.target)
      return this.nodes.has(target) ? target : null
    }
    return p
  }

  deps(): DataClear.FsDeps {
    return {
      readText: p => this.text.get(p)!,
      writeJson: (p, value) => { const text = JSON.stringify(value); this.text.set(p, text); this.addFile(p, text.length) },
      exists: (p) => this.nodes.has(p),
      lstat: (p) => {
        const n = this.nodes.get(p)
        if (!n) return null
        return { isSymlink: n.kind === "link", isDir: n.kind === "dir", size: n.kind === "file" ? n.size : 0 }
      },
      readdir: (p) => {
        const out: string[] = []
        for (const key of this.nodes.keys()) {
          if (path.dirname(key) === p) out.push(path.basename(key))
        }
        return out.sort()
      },
      readlink: (p) => {
        const n = this.nodes.get(p)
        return n?.kind === "link" ? n.target : null
      },
      realpath: (p) => this.resolve(p),
      remove: (p) => {
        if (this.failOn.has(p)) throw new Error(`EACCES: ${p}`)
        for (const key of [...this.nodes.keys()]) {
          if (key === p || key.startsWith(p + "/")) this.nodes.delete(key)
        }
      },
    }
  }
}

const ROOTS: DataClear.ClearRoots = {
  userData: "/ud",
  database: "/home/.local/share/codepuppy/dev/opencode/opencode.db",
  codepuppyGlobal: "/state/env/dev",
  opencodeHome: "/home/.opencode",
  engineData: "/home/.local/share/codepuppy/dev/opencode",
}

function seed(): MemFs {
  const fs = new MemFs()
  fs.addFile("/ud/credentials/auth.json", 100)
  fs.addFile("/ud/credentials/byok-keys.json", 50)
  fs.addFile("/ud/credentials/secrets/CODEPUPPY_API_KEY", 20)
  fs.addFile("/ud/credentials/mcp/feishu/APP_SECRET", 20)
  fs.addFile("/ud/credentials/codepuppy.env", 30)
  fs.addFile("/ud/opencode.settings", 5)
  fs.addFile("/ud/logs/main.log", 1000)
  fs.addFile("/ud/codepuppy-db-backups/opencode-backup-1.db", 5000)
  fs.addFile("/state/env/dev/installs.json", 40)
  fs.addFile("/state/env/dev/skills/foo/SKILL.md", 10)
  fs.addFile("/home/.local/share/codepuppy/dev/opencode/opencode.db", 9000)
  fs.addFile("/home/.local/share/codepuppy/dev/opencode/auth.json", 60)
  return fs
}

describe("planClear · credentials", () => {
  test("只列凭证白名单;缺席项 present=false;体积按 lstat 递归", () => {
    const fs = seed()
    const plan = DataClear.planClear(fs.deps(), "credentials", ROOTS)
    const ids = plan.items.map((i) => i.id)
    expect(ids).toEqual([
      "codepuppy-auth",
      "codepuppy-pkce",
      "byok-keys",
      "secret-files",
      "mcp-secrets",
      "codepuppy-env",
      "package-secrets",
      "connector-secrets",
      "engine-auth",
      "engine-mcp-auth",
    ])
    const byId = Object.fromEntries(plan.items.map((i) => [i.id, i]))
    expect(byId["codepuppy-pkce"]!.present).toBe(false)
    expect(byId["codepuppy-auth"]!.bytes).toBe(100)
    expect(byId["secret-files"]!.bytes).toBe(20)
    // 会话 DB / 设置 / 日志 不在凭证级
    expect(plan.items.some((i) => i.path.includes("opencode.db"))).toBe(false)
  })

  test("engine-auth belongs to Code Puppy and clears without 旧 shared 选择", () => {
    const fs = seed()
    const plan = DataClear.planClear(fs.deps(), "credentials", ROOTS)
    const results = DataClear.executeClear(fs.deps(), plan, ROOTS)
    const engineAuth = results.find((r) => r.id === "engine-auth")
    expect(engineAuth?.outcome).toBe("ok")
    expect(fs.deps().exists("/home/.local/share/codepuppy/dev/opencode/auth.json")).toBe(false)
    // 非 shared 凭证已删
    expect(fs.deps().exists("/ud/credentials/auth.json")).toBe(false)
    expect(fs.deps().exists("/ud/credentials/secrets")).toBe(false)
  })
})

// #752 回归:MCP OAuth 登录令牌(引擎写在 Global.Path.data/mcp-auth.json)必须进凭证级清单。
// 删掉 CREDENTIAL_ITEMS 里的 engine-mcp-auth 一行,本组用例即变红。
describe("planClear · credentials · MCP 登录令牌(#752)", () => {
  test("凭证级清除删掉 mcp-auth.json(第三方 MCP 授权令牌不得留盘)", () => {
    const fs = seed()
    fs.addFile("/home/.local/share/codepuppy/dev/opencode/mcp-auth.json", 120)
    const deps = fs.deps()
    const plan = DataClear.planClear(deps, "credentials", ROOTS)
    const item = plan.items.find((i) => i.id === "engine-mcp-auth")
    expect(item).toBeDefined()
    expect(item!.path).toBe("/home/.local/share/codepuppy/dev/opencode/mcp-auth.json")
    expect(item!.present).toBe(true)
    expect(item!.bytes).toBe(120)

    const results = DataClear.executeClear(deps, plan, ROOTS)
    expect(results.find((r) => r.id === "engine-mcp-auth")?.outcome).toBe("ok")
    expect(deps.exists("/home/.local/share/codepuppy/dev/opencode/mcp-auth.json")).toBe(false)
  })

  test("路径由 engineData 根派生,不是写死的 ~/.local/share(改道 XDG_DATA_HOME 跟着改道)", () => {
    const roots: DataClear.ClearRoots = {
      ...ROOTS,
      engineData: resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { XDG_DATA_HOME: "/xdg" }, home: "/home/u", userDataPath: "/ud" }).data,
    }
    const fs = new MemFs()
    fs.mkdirs("/ud")
    fs.mkdirs(ROOTS.codepuppyGlobal)
    fs.addFile("/xdg/codepuppy/dev/opencode/mcp-auth.json", 42)
    // 默认推导位置上的同名文件:改道后它不属于本环境,必须留着(写死路径的实现会连它一起删)
    fs.addFile("/home/u/.local/share/opencode/mcp-auth.json", 42)
    const deps = fs.deps()

    const plan = DataClear.planClear(deps, "credentials", roots)
    expect(plan.items.find((i) => i.id === "engine-mcp-auth")!.path).toBe("/xdg/codepuppy/dev/opencode/mcp-auth.json")
    // 整张凭证清单都不许出现默认推导段 —— 杀掉任何字面量实现
    expect(plan.items.filter((i) => i.path.includes("/.local/share/"))).toEqual([])

    const results = DataClear.executeClear(deps, plan, roots)
    expect(results.find((r) => r.id === "engine-mcp-auth")?.outcome).toBe("ok")
    expect(deps.exists("/xdg/codepuppy/dev/opencode/mcp-auth.json")).toBe(false)
    expect(deps.exists("/home/u/.local/share/opencode/mcp-auth.json")).toBe(true)
  })

  test("engine-mcp-auth belongs to Code Puppy and clears without 旧 shared 选择", () => {
    const fs = seed()
    fs.addFile("/home/.local/share/codepuppy/dev/opencode/mcp-auth.json", 120)
    const deps = fs.deps()
    const plan = DataClear.planClear(deps, "credentials", ROOTS)
    const results = DataClear.executeClear(deps, plan, ROOTS)
    expect(results.find((r) => r.id === "engine-mcp-auth")?.outcome).toBe("ok")
    expect(deps.exists("/home/.local/share/codepuppy/dev/opencode/mcp-auth.json")).toBe(false)
  })
})

describe("planClear · data(全部)", () => {
  test("userData 逐子项 + 当前环境 root + 独立引擎数据;logs 排最后;总体积正确", () => {
    const fs = seed()
    const plan = DataClear.planClear(fs.deps(), "data", ROOTS)
    const ids = plan.items.map((i) => i.id)
    expect(ids[ids.length - 1]).toBe("userdata:logs")
    expect(ids).toContain("codepuppy-global")
    expect(ids).toContain("engine-data")
    const engine = plan.items.find((i) => i.id === "engine-data")!
    expect(engine.root).toBe("engineData")
    expect(engine.bytes).toBe(9060)
    expect(plan.totalBytes).toBe(100 + 50 + 20 + 20 + 30 + 5 + 1000 + 5000 + 50 + 9060)
  })

  test("full clear deletes independent engine data and preserves migration markers", () => {
    const fs = seed()
    const deps = fs.deps()
    const plan = DataClear.planClear(deps, "data", ROOTS)
    const results = DataClear.executeClear(deps, plan, ROOTS)
    expect(results.find((r) => r.id === "engine-data")?.outcome).toBe("ok")
    expect(deps.exists("/home/.local/share/codepuppy/dev/opencode/opencode.db")).toBe(false)
    expect(["user-data","engine-data","engine-config"].every(slice => JSON.parse(deps.readText(migrationMarker(ROOTS.userData, slice as "user-data"))).outcome === "cleared")).toBe(true)
    expect(deps.exists("/ud/logs")).toBe(false)
    expect(deps.exists("/state/env/dev")).toBe(false)

    const fs2 = seed()
    const deps2 = fs2.deps()
    const plan2 = DataClear.planClear(deps2, "data", ROOTS)
    const results2 = DataClear.executeClear(deps2, plan2, ROOTS)
    expect(results2.every((r) => r.outcome === "ok" || r.outcome === "missing")).toBe(true)
    expect(deps2.exists("/home/.local/share/codepuppy/dev/opencode")).toBe(false)
  })
})

test("clearing preserves every standalone OpenCode file and link", () => {
  const fs = seed()
  fs.mkdirs("/home/.opencode/agent")
  fs.addFile("/home/.opencode/agent/mine.md",10)
  fs.addLink("/home/.opencode/skill","/state/env/dev/skills")
  const deps=fs.deps()
  const plan=DataClear.planClear(deps,"data",ROOTS)
  DataClear.executeClear(deps,plan,ROOTS)
  expect(deps.exists("/home/.opencode/agent/mine.md")).toBe(true)
  expect(deps.lstat("/home/.opencode/skill")?.isSymlink).toBe(true)
})

describe("executeClear · 守卫与失败语义", () => {
  test("真实三兄弟根只清 dev，prod/beta/CAS sentinel 字节不变", () => {
    const temp = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-clear-siblings-")))
    const state = path.join(temp, "state")
    const dev = path.join(state, "env", "dev")
    const prod = path.join(state, "env", "prod")
    const beta = path.join(state, "env", "beta")
    const cas = path.join(state, "cas")
    const userData = path.join(temp, "user-data")
    ;[dev, prod, beta, cas, userData].forEach((directory) => nodeFs.mkdirSync(directory, { recursive: true }))
    nodeFs.writeFileSync(path.join(dev, "dev.txt"), "dev")
    nodeFs.writeFileSync(path.join(prod, "sentinel"), "prod-bytes")
    nodeFs.writeFileSync(path.join(beta, "sentinel"), "beta-bytes")
    nodeFs.writeFileSync(path.join(cas, "sentinel"), "cas-bytes")
    nodeFs.writeFileSync(path.join(userData, "settings"), "x")
    const deps: DataClear.FsDeps = {
      readText: p => nodeFs.readFileSync(p,"utf8"),
      writeJson: writeMigrationJson,
      exists: nodeFs.existsSync,
      lstat: (file) => {
        try {
          const stat = nodeFs.lstatSync(file)
          return { isSymlink: stat.isSymbolicLink(), isDir: stat.isDirectory(), size: stat.size }
        } catch {
          return null
        }
      },
      readdir: nodeFs.readdirSync,
      readlink: (file) => {
        try {
          return nodeFs.readlinkSync(file)
        } catch {
          return null
        }
      },
      realpath: (file) => {
        try {
          return nodeFs.realpathSync(file)
        } catch {
          return null
        }
      },
      remove: (file) => nodeFs.rmSync(file, { recursive: true, force: true }),
    }
    const roots = {
      userData,
      codepuppyGlobal: dev,
      opencodeHome: path.join(temp, "opencode-home"),
      engineData: path.join(temp, "engine-data"),
      database: path.join(temp,"engine-data","opencode.db"),
    }
    const plan = DataClear.planClear(deps, "data", roots)
    DataClear.executeClear(deps, plan, roots)
    expect(nodeFs.existsSync(dev)).toBe(false)
    expect(nodeFs.readFileSync(path.join(prod, "sentinel"), "utf8")).toBe("prod-bytes")
    expect(nodeFs.readFileSync(path.join(beta, "sentinel"), "utf8")).toBe("beta-bytes")
    expect(nodeFs.readFileSync(path.join(cas, "sentinel"), "utf8")).toBe("cas-bytes")
    nodeFs.rmSync(temp, { recursive: true, force: true })
  })

  test("当前根身份无法确认时整批拒绝且零删除", () => {
    const fs = seed()
    const deps = fs.deps()
    const plan = DataClear.planClear(deps, "data", ROOTS)
    const unknown: DataClear.FsDeps = { ...deps, realpath: (file) => (file === ROOTS.codepuppyGlobal ? null : deps.realpath(file)) }
    expect(() => DataClear.executeClear(unknown, plan, ROOTS)).toThrow()
    expect(deps.exists("/ud/credentials/auth.json")).toBe(true)
    expect(deps.exists(ROOTS.codepuppyGlobal)).toBe(true)
  })

  test("realpath 逃逸守卫根 → 拒删", () => {
    const fs = seed()
    // /ud/evil 是指向守卫根外的目录链 —— lstat 是链 → 只删链本身(安全);
    // 构造非链逃逸:直接把 item.path 的 realpath 指向根外(用 override deps 模拟挂载点/firmlink)
    const deps = fs.deps()
    fs.addFile("/outside/precious.txt", 10)
    fs.mkdirs("/ud/mount")
    const evil: DataClear.FsDeps = {
      ...deps,
      realpath: (p) => (p === "/ud/mount" ? "/outside" : deps.realpath(p)),
    }
    const plan = DataClear.planClear(evil, "data", ROOTS)
    const results = DataClear.executeClear(evil, plan, ROOTS)
    const mount = results.find((r) => r.id === "userdata:mount")
    expect(mount?.outcome).toBe("failed")
    expect(mount?.error).toContain("escapes guard roots")
    expect(deps.exists("/outside/precious.txt")).toBe(true)
  })

  test("单项 EACCES 失败不中断批次,逐项结果如实", () => {
    const fs = seed()
    fs.failOn.add("/ud/credentials/codepuppy.env")
    const deps = fs.deps()
    const plan = DataClear.planClear(deps, "credentials", ROOTS)
    const results = DataClear.executeClear(deps, plan, ROOTS)
    expect(results.find((r) => r.id === "codepuppy-env")?.outcome).toBe("failed")
    expect(results.find((r) => r.id === "codepuppy-auth")?.outcome).toBe("ok")
    expect(results.find((r) => r.id === "engine-auth")?.outcome).toBe("ok")
  })

  test("缺席项记 missing,不算失败", () => {
    const fs = new MemFs()
    fs.mkdirs("/ud")
    fs.mkdirs(ROOTS.codepuppyGlobal)
    const deps = fs.deps()
    const plan = DataClear.planClear(deps, "credentials", ROOTS)
    const results = DataClear.executeClear(deps, plan, ROOTS)
    expect(results.every((r) => r.outcome === "missing")).toBe(true)
  })
})

describe("辅助", () => {
  test("engineDataDir:XDG 优先,回退 ~/.local/share(与 db-safety 同规则)", () => {
    expect(resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { XDG_DATA_HOME: "/xdg" }, home: "/home/u", userDataPath: "/ud" }).data).toBe("/xdg/codepuppy/dev/opencode")
    expect(resolveEngineStoragePaths({ packaged: false, channel: "dev", env: {}, home: "/home/u", userDataPath: "/ud" }).data).toBe("/home/u/.local/share/codepuppy/dev/opencode")
  })

  test("sizeOf 不跟随 symlink(链计 0,不重复计目标)", () => {
    const fs = new MemFs()
    fs.addFile("/a/big.bin", 1000)
    fs.addLink("/b/link-to-a", "/a")
    expect(DataClear.sizeOf(fs.deps(), "/b")).toBe(0)
  })

  test("formatBytes 人类可读", () => {
    expect(DataClear.formatBytes(500)).toBe("500 B")
    expect(DataClear.formatBytes(2048)).toBe("2 KB")
    expect(DataClear.formatBytes(5 * 1024 * 1024)).toBe("5 MB")
    expect(DataClear.formatBytes(1.5 * 1024 * 1024 * 1024)).toBe("1.5 GB")
  })
})

// Integration: real clear → next boot, with preserved legacy roots and failed deletion.
test("cleared markers precede every deletion and prevent legacy resurrection after interruption", () => {
  const root=nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(),"clear-sovereignty-")))
  try {
    const roots={userData:path.join(root,"user"),codepuppyGlobal:path.join(root,"state/env/dev"),opencodeHome:path.join(root,"home/.opencode"),engineData:path.join(root,"new-data"),database:path.join(root,"new-data/opencode.db")}
    const legacy=path.join(root,"legacy"), standalone=path.join(root,"standalone")
    for(const dir of [roots.userData,roots.codepuppyGlobal,roots.engineData,legacy,standalone])nodeFs.mkdirSync(dir,{recursive:true})
    nodeFs.mkdirSync(path.dirname(migrationMarker(roots.userData,"user-data")),{recursive:true})
    nodeFs.writeFileSync(migrationMarker(roots.userData,"user-data"),JSON.stringify({source:42}))
    nodeFs.writeFileSync(path.join(legacy,"codepuppy-auth.json"),"preserved legacy sentinel")
    nodeFs.writeFileSync(path.join(standalone,"auth.json"),"preserved standalone sentinel")
    const fs:DataClear.FsDeps={exists:nodeFs.existsSync,lstat:file=>{try{const meta=nodeFs.lstatSync(file);return{isDir:meta.isDirectory(),isSymlink:meta.isSymbolicLink(),size:meta.size}}catch{return null}},readdir:nodeFs.readdirSync,readlink:()=>null,realpath:file=>{try{return nodeFs.realpathSync(file)}catch{return null}},readText:file=>nodeFs.readFileSync(file,"utf8"),writeJson:writeMigrationJson,remove:file=>{
      for(const slice of ["user-data","engine-data","engine-config"] as const) expect(JSON.parse(nodeFs.readFileSync(migrationMarker(roots.userData,slice),"utf8")).outcome).toBe("cleared")
      if(file===roots.engineData)throw new Error("simulated interrupted deletion")
      nodeFs.rmSync(file,{recursive:true,force:true})
    }}
    const results=DataClear.executeClear(fs,DataClear.planClear(fs,"data",roots),roots)
    expect(results.find(row=>row.id==="engine-data")?.outcome).toBe("failed")
    expect(prepareUserDataMigration({userData:roots.userData,legacyUserData:legacy,environment:"dev"}).record?.outcome).toBe("cleared")
    expect(nodeFs.readFileSync(path.join(legacy,"codepuppy-auth.json"),"utf8")).toBe("preserved legacy sentinel")
    expect(nodeFs.readFileSync(path.join(standalone,"auth.json"),"utf8")).toBe("preserved standalone sentinel")
  }finally{nodeFs.rmSync(root,{recursive:true,force:true})}
})
