import { afterEach,beforeEach,describe,expect,test } from "bun:test"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { sealEnginePluginAdditions } from "./engine-plugin-seal"
import { writeConfigTextAtomic } from "./ext-config"
let directory=""
beforeEach(()=>{directory=fs.mkdtempSync(path.join(os.tmpdir(),"plugin-seal-"))})
afterEach(()=>fs.rmSync(directory,{recursive:true,force:true}))
const target=()=>path.join(directory,"config.jsonc")
const writeCfg=(value:unknown)=>fs.writeFileSync(target(),JSON.stringify(value))
const refusal=(value:{ok:boolean;reason?:string})=>{if(value.ok)throw Error("expected refusal");return value.reason!}
describe("sealEnginePluginAdditions — fail-closed 的边界", () => {
  const t = "/tmp/codepuppy.jsonc"
  test("待写文本不是合法 jsonc ⇒ 拒(无法证明没新增)", () => {
    expect(sealEnginePluginAdditions(t, "{}", "{ not jsonc").ok).toBe(false)
  })
  test("既有文本坏掉而待写文本仍有条目 ⇒ 拒;待写没有条目(纯清理)⇒ 放行", () => {
    expect(sealEnginePluginAdditions(t, "{ broken", JSON.stringify({ plugin: ["x@1"] })).ok).toBe(false)
    expect(sealEnginePluginAdditions(t, "{ broken", JSON.stringify({ plugin: [] })).ok).toBe(true)
    expect(sealEnginePluginAdditions(t, "{ broken", JSON.stringify({ mcp: {} })).ok).toBe(true)
  })
  test("plugin 键不是数组:两侧逐字相同 ⇒ 这次写没碰它,放行;只有一侧是 ⇒ 拒", () => {
    const weird = JSON.stringify({ plugin: "oops", mcp: {} })
    const weirdPlusMcp = JSON.stringify({ plugin: "oops", mcp: { a: {} } })
    expect(sealEnginePluginAdditions(t, weird, weirdPlusMcp).ok).toBe(true)
    expect(sealEnginePluginAdditions(t, JSON.stringify({ plugin: [] }), weird).ok).toBe(false)
  })
  test("文件缺席的两种表示(`\"\"` 与 `\"{}\"`)等价:加元素一律拒,不加则放行", () => {
    for (const before of ["", "{}"]) {
      expect(sealEnginePluginAdditions(t, before, JSON.stringify({ plugin: ["x@1"] })).ok).toBe(false)
      expect(sealEnginePluginAdditions(t, before, JSON.stringify({ mcp: { a: {} } })).ok).toBe(true)
    }
  })
  test("元组内 options 的键序变化不算新增(否则一次无关格式化就会被误拒)", () => {
    const before = JSON.stringify({ plugin: [["p@1", { a: 1, b: 2 }]] })
    const after = JSON.stringify({ plugin: [["p@1", { b: 2, a: 1 }]] })
    expect(sealEnginePluginAdditions(t, before, after).ok).toBe(true)
    // 但 options 的**值**变了就是另一个元素 —— 那是换了一份要执行的东西。
    const changed = JSON.stringify({ plugin: [["p@1", { a: 9, b: 2 }]] })
    expect(sealEnginePluginAdditions(t, before, changed).ok).toBe(false)
  })
})

describe("ADR-040 咽喉:`plugins` 键与 `plugin` 键同一判据(#1703)", () => {
  const t = "/tmp/codepuppy.jsonc"
  const cfg = (value: unknown) => JSON.stringify(value)

  test("AC-01:空配置往 `plugins` 加一条 ⇒ 拒,理由点名 plugins", () => {
    const reason = refusal(sealEnginePluginAdditions(t, "{}", cfg({ plugins: ["evil"] })))
    expect(reason).toContain("ADR-040")
    expect(reason).toContain('"evil" to plugins[]')
  })

  test("AC-02:两个键逐条镜像 —— 移除、清空、重排、完全不碰该键的写放行;加一条、元组、重复、删一加一拒", () => {
    for (const key of ["plugin", "plugins"] as const) {
      const before = cfg({ [key]: ["a@1", "b@1"], mcp: {} })
      expect(sealEnginePluginAdditions(t, before, cfg({ [key]: ["b@1"], mcp: {} })).ok, `${key} remove`).toBe(true)
      expect(sealEnginePluginAdditions(t, before, cfg({ [key]: [], mcp: {} })).ok, `${key} clear`).toBe(true)
      expect(sealEnginePluginAdditions(t, before, cfg({ mcp: {} })).ok, `${key} key dropped`).toBe(true)
      expect(sealEnginePluginAdditions(t, before, cfg({ [key]: ["b@1", "a@1"], mcp: {} })).ok, `${key} reorder`).toBe(true)
      expect(sealEnginePluginAdditions(t, before, cfg({ [key]: ["a@1", "b@1"], mcp: { x: {} } })).ok, `${key} untouched`).toBe(true)
      for (const after of [["a@1", "b@1", "c@1"], ["a@1", "b@1", ["c@1", { o: 1 }]], ["a@1", "b@1", "b@1"], ["a@1", "c@1"]]) {
        const reason = refusal(sealEnginePluginAdditions(t, before, cfg({ [key]: after, mcp: {} })))
        expect(reason, `${key} ${JSON.stringify(after)}`).toContain(`to ${key}[]`)
      }
    }
  })

  test("AC-02:不是数组 —— 两侧逐字相同放行,只有一侧是则拒并点名那个键;既有文本坏掉而待写有条目 ⇒ 拒", () => {
    for (const key of ["plugin", "plugins"] as const) {
      expect(sealEnginePluginAdditions(t, cfg({ [key]: "oops", mcp: {} }), cfg({ [key]: "oops", mcp: { a: {} } })).ok).toBe(true)
      expect(refusal(sealEnginePluginAdditions(t, cfg({ [key]: [] }), cfg({ [key]: "oops" })))).toContain(`${key} key is not an array`)
      expect(sealEnginePluginAdditions(t, "{ broken", cfg({ [key]: ["x@1"] })).ok).toBe(false)
      expect(sealEnginePluginAdditions(t, "{ broken", cfg({ [key]: [] })).ok).toBe(true)
    }
  })

  test("AC-02:把条目从 `plugin` 挪到 `plugins`(或反向)按新增拒", () => {
    expect(refusal(sealEnginePluginAdditions(t, cfg({ plugin: ["moved@1"] }), cfg({ plugins: ["moved@1"] })))).toContain("to plugins[]")
    expect(refusal(sealEnginePluginAdditions(t, cfg({ plugins: ["moved@1"] }), cfg({ plugin: ["moved@1"] })))).toContain("to plugin[]")
    // 两个键都原样 ⇒ 放行(零误伤)
    const both = cfg({ plugin: ["a@1"], plugins: ["b@1"] })
    expect(sealEnginePluginAdditions(t, both, cfg({ plugin: ["a@1"], plugins: ["b@1"], mcp: {} })).ok).toBe(true)
  })

  test("AC-03:真实写盘入口 writeConfigTextAtomic —— 新增一条 `plugins` ⇒ 具名拒绝,盘上字节不变", () => {
    writeCfg({ plugins: ["kept@1"], mcp: {} })
    const before = fs.readFileSync(target(), "utf8")
    const r = writeConfigTextAtomic(target(), before, JSON.stringify({ plugins: ["kept@1", "plugins-smuggled@2"], mcp: {} }, null, 2) + "\n")
    expect(r.ok).toBe(false)
    expect(refusal(r)).toContain("plugins-smuggled@2")
    expect(refusal(r)).toContain("plugins[]")
    expect(fs.readFileSync(target(), "utf8")).toBe(before)
  })
})

test("atomic user edits retain the old bytes on a forbidden plugin addition and allow pure cleanup",()=>{
 const before=JSON.stringify({plugin:["kept@1"]});fs.writeFileSync(target(),before)
 expect(writeConfigTextAtomic(target(),before,JSON.stringify({plugin:["kept@1","extra@2"]})).ok).toBe(false)
 expect(fs.readFileSync(target(),"utf8")).toBe(before)
 expect(writeConfigTextAtomic(target(),before,JSON.stringify({plugin:[]})).ok).toBe(true)
 expect(JSON.parse(fs.readFileSync(target(),"utf8"))).toEqual({plugin:[]})
})
