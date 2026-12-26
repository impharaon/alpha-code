// 「settings-tools」与「settings-sites」(同一页的最下面)的数据:引擎里的每个工具、用户始终允许过的文件夹与命令、允许过的站点、没有询问就放行的连接。
// tools.json 是同一个引擎给原生端截图(codepuppy-desktop/tests/scenarios/native_page.rs)的那份清单,原样存下来的。
import inventory from "./tools.json"

const rule = (action: string, resource: string, at: string) => ({ action, resource, effect: "allow" as const, at })
const site = (kind: "domain" | "host", value: string, at: string) => ({ site: { kind, value }, at })

export const toolPolicy = {
  inventory: async () => ({
    ok: true,
    inventory,
    capabilities: [{
      scope: { kind: "user", workspaceKey: "user-global" },
      rules: [
        rule("external_directory", "/Users/me/资料/*", "2026-12-18T06:20:00.000Z"),
        rule("shell", "git status *", "2026-12-16T02:05:00.000Z"),
        rule("websearch", "*", "2026-12-15T09:40:00.000Z"),
      ],
    }],
  }),
}

export const egressSettings = {
  available: true,
  persistence: "ok",
  sites: [site("domain", "github.com", "2026-12-17T01:12:30.000Z"), site("host", "203.0.113.9", "2026-12-19T08:03:10.000Z")],
  leases: [],
  passes: [{ destination: { host: "pypi.org", port: 443 }, count: 2, firstAt: "2026-12-18T03:00:00.000Z", lastAt: "2026-12-20T05:30:00.000Z" }],
}
