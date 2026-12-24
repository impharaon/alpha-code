// #2000(样张 #hub-stage-status):详情页头写出远程连接器连的主机名;本地连接器与读不出的地址不写。
import { expect, test } from "bun:test"
import { packageRemoteHosts, type PackageDeclarationV1 } from "../../../ext/host/shared/plugin-install"

const mcp = (sourceName: string, leaf: PackageDeclarationV1["mcp"]): PackageDeclarationV1 => ({ componentId: `mcp:${sourceName}`, kind: "mcp", hostName: sourceName, sourceName, mcp: leaf, secretNeeds: [] })

test("only remote connectors contribute their host name, once each", () => {
  expect(
    packageRemoteHosts([
      mcp("supabase", { type: "remote", url: "https://mcp.supabase.com/mcp?project_ref=abc" }),
      mcp("supabase-2", { type: "remote", url: "https://mcp.supabase.com/sse" }),
      mcp("files", { type: "local", command: ["node", "server.js"] }),
      mcp("broken", { type: "remote", url: "not a url" }),
      { componentId: "skill:x", kind: "skill", hostName: "x", sourceName: "x", secretNeeds: [] },
    ]),
  ).toEqual(["mcp.supabase.com"])
  expect(packageRemoteHosts(undefined)).toEqual([])
})
