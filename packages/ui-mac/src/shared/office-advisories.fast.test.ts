// REQ-105 archived guidance + REQ-135 community Excel retirement + REQ-133 Alpha Office safety.
// Pure-function tests: no Electron and no module mocks.

import { describe, expect, test } from "bun:test"

import {
  CODEPUPPY_OFFICE_CONNECTORS,
  ARCHIVED_OFFICE_ADVISORIES,
  RETIRED_COMMUNITY_OFFICE_CONNECTORS,
  WORKSPACE_MARKER,
  codepuppyOfficeInstallCommand,
  checkCodePuppyOfficeMcpSafety,
  isRetiredOfficeMcp,
  isWorkspacePolicyMcp,
  officeAdvisoryFor,
  retiredCommunityOfficeFor,
} from "../../../ext/host/shared/office-advisories"

describe("officeAdvisoryFor(archived Word/PPT 匹配)", () => {
  test("按 catalog id 与安装名都能命中;retired community Excel/markitdown 不在归档名单", () => {
    expect(officeAdvisoryFor({ id: "mcp:word" })?.name).toBe("office-word-mcp-server")
    expect(officeAdvisoryFor({ name: "office-powerpoint-mcp-server" })?.catalogId).toBe("mcp:powerpoint")
    // live-but-unrecorded 行:合成 receipt id 是 user:<name>,靠 name 命中
    expect(officeAdvisoryFor({ id: "user:office-word-mcp-server", name: "office-word-mcp-server" })).toBeDefined()
    expect(officeAdvisoryFor({ id: "mcp:excel", name: "excel-mcp-server" })).toBeUndefined()
    expect(officeAdvisoryFor({ id: "mcp:markitdown", name: "markitdown" })).toBeUndefined()
  })

  test("归档记录携带上游归档日期(2026-03-03)——advisory 文案的数据源", () => {
    for (const adv of ARCHIVED_OFFICE_ADVISORIES) {
      expect(adv.kind).toBe("archived")
      expect(adv.archivedAt).toBe("2026-03-03")
    }
  })
})

describe("REQ-135 retired community Office connector identity", () => {
  test("community Excel has one exact retired record; Alpha Excel is a distinct supported identity", () => {
    expect(RETIRED_COMMUNITY_OFFICE_CONNECTORS).toEqual([
      {
        catalogId: "mcp:excel",
        name: "excel-mcp-server",
        pypiPackage: "excel-mcp-server",
        kind: "retired",
      },
    ])
    expect(retiredCommunityOfficeFor({ id: "mcp:excel" })?.name).toBe("excel-mcp-server")
    expect(retiredCommunityOfficeFor({ name: "excel-mcp-server" })?.catalogId).toBe("mcp:excel")
    expect(retiredCommunityOfficeFor({ id: "mcp:codepuppy-excel", name: "codepuppy-excel" })).toBeUndefined()
  })

  test("main write-policy detection also catches renamed commands invoking the retired package", () => {
    expect(isRetiredOfficeMcp("excel-mcp-server", { type: "remote", url: "https://example.com/mcp" })).toBe(true)
    for (const pkg of [
      "excel-mcp-server",
      "excel-mcp-server@0.1.8",
      "excel-mcp-server>=0.1.8",
      "excel-mcp-server~=0.1.8",
      "excel-mcp-server[all]==0.1.8",
      "excel-mcp-server;python_version>=\"3.11\"",
      "excel_mcp_server==0.1.8",
      "--from=excel-mcp-server==0.1.8",
      "--with=excel-mcp-server==0.1.8",
      "--with-editable=excel-mcp-server==0.1.8",
      "--with= excel-mcp-server==0.1.8 ",
      " excel-mcp-server==0.1.8 ",
      "excel-mcp-server\t==0.1.8",
      "-w=excel-mcp-server==0.1.8",
      "-wexcel-mcp-server==0.1.8",
      "-qw=excel-mcp-server==0.1.8",
      "-qwexcel-mcp-server==0.1.8",
      "-nwexcel-mcp-server==0.1.8",
    ]) {
      expect(isRetiredOfficeMcp("renamed-sheets", { type: "local", command: ["uvx", pkg, "stdio"] })).toBe(true)
    }
    expect(isRetiredOfficeMcp("codepuppy-excel", { type: "local", command: codepuppyOfficeInstallCommand("excel") })).toBe(false)
    expect(isRetiredOfficeMcp("markitdown", { type: "local", command: ["uvx", "markitdown-mcp@0.0.1a4"] })).toBe(false)
  })
})

describe("REQ-133 Alpha Office connector registry and stdio safety", () => {
  const resources = "/Applications/Alpha.app/Contents/Resources"
  const workspace = "/Users/x/Alpha"
  const config = (format: "word" | "excel" | "powerpoint" | "pdf") => ({
    type: "local",
    command: codepuppyOfficeInstallCommand(format).map((argument) =>
      argument.replace("{codepuppyResources}", resources).replace("{workspace}", workspace),
    ),
  })

  test("four new ids and exact catalog command arrays are stable", () => {
    expect(CODEPUPPY_OFFICE_CONNECTORS.map((connector) => connector.catalogId)).toEqual([
      "mcp:codepuppy-word",
      "mcp:codepuppy-excel",
      "mcp:codepuppy-powerpoint",
      "mcp:codepuppy-pdf",
    ])
    // #1564 AC1:随包解释器(isolated、不写字节码)+ 随包 server,没有 uv、没有首次下载;四种格式只差格式名。
    for (const format of ["word", "excel", "powerpoint", "pdf"] as const)
      expect(codepuppyOfficeInstallCommand(format)).toEqual([
        "{codepuppyResources}/office-runtime/bin/python3", "-I", "-B",
        "{codepuppyResources}/office-mcp/server.py", format, "{workspace}",
      ])
  })

  test("derived Office environment must equal the trusted Location projection; durable and forged keys fail", () => {
    const projection = { CODEPUPPY_DOCUMENT_HOST: "/private/document-runtime/python-host/7/registration/host.json" }
    const server = { ...config("excel"), environment: projection }
    expect(checkCodePuppyOfficeMcpSafety("codepuppy-excel", server, workspace, resources).ok).toBe(false)
    expect(checkCodePuppyOfficeMcpSafety("codepuppy-excel", server, workspace, resources, projection).ok).toBe(true)
    expect(checkCodePuppyOfficeMcpSafety("codepuppy-excel", { ...server, environment: { CODEPUPPY_DOCUMENT_HOST: "/foreign/host.json" } }, workspace, resources, projection).ok).toBe(false)
    expect(checkCodePuppyOfficeMcpSafety("codepuppy-excel", config("excel"), workspace, resources, projection).ok).toBe(false)
  })

  test("all four exact local commands pass and share the workspace-policy registry", () => {
    for (const connector of CODEPUPPY_OFFICE_CONNECTORS) {
      const server = config(connector.format)
      expect(checkCodePuppyOfficeMcpSafety(connector.name, server, workspace, resources)).toEqual({ ok: true })
      const marked = {
        ...server,
        command: codepuppyOfficeInstallCommand(connector.format).map((argument) =>
          argument.replace("{codepuppyResources}", resources),
        ),
      }
      expect(checkCodePuppyOfficeMcpSafety(connector.name, marked, WORKSPACE_MARKER, resources)).toEqual({ ok: true })
      expect(isWorkspacePolicyMcp(connector.name, server)).toBe(true)
    }
    expect(isWorkspacePolicyMcp("excel-mcp-server", { type: "local", command: ["uvx", "excel-mcp-server@0.1.8", "stdio"] })).toBe(false)
  })

  test("the interpreter slot is the platform's bundled interpreter: python.exe on Windows, bin/python3 elsewhere", () => {
    const windows = (format: "word" | "excel" | "powerpoint" | "pdf") => ({
      ...config(format),
      command: config(format).command.map((argument) => argument.replace("/office-runtime/bin/python3", "/office-runtime/python.exe")),
    })
    for (const connector of CODEPUPPY_OFFICE_CONNECTORS) {
      expect(checkCodePuppyOfficeMcpSafety(connector.name, windows(connector.format), workspace, resources, undefined, "win32")).toEqual({ ok: true })
      expect(checkCodePuppyOfficeMcpSafety(connector.name, config(connector.format), workspace, resources, undefined, "win32").ok).toBe(false)
      expect(checkCodePuppyOfficeMcpSafety(connector.name, windows(connector.format), workspace, resources, undefined, "darwin").ok).toBe(false)
      expect(checkCodePuppyOfficeMcpSafety(connector.name, config(connector.format), workspace, resources, undefined, "linux")).toEqual({ ok: true })
    }
  })

  test("remote, unpinned, extra transport flags, traversal, and network env fail closed", () => {
    for (const connector of CODEPUPPY_OFFICE_CONNECTORS) {
      expect(checkCodePuppyOfficeMcpSafety(connector.name, { type: "remote", url: "http://127.0.0.1/mcp" }, workspace, resources).ok).toBe(false)
      expect(checkCodePuppyOfficeMcpSafety(connector.name, { ...config(connector.format), command: ["uv", "run", "latest"] }, workspace, resources).ok).toBe(false)
      expect(checkCodePuppyOfficeMcpSafety(connector.name, { ...config(connector.format), command: [...config(connector.format).command, "--host", "0.0.0.0"] }, workspace, resources).ok).toBe(false)
      expect(checkCodePuppyOfficeMcpSafety(connector.name, config(connector.format), `${workspace}/../etc`, resources).ok).toBe(false)
      expect(
        checkCodePuppyOfficeMcpSafety(
          connector.name,
          {
            ...config(connector.format),
            command: codepuppyOfficeInstallCommand(connector.format).map((argument) =>
              argument.replace("{codepuppyResources}", resources).replace("{workspace}", "prefix-{workspace}"),
            ),
          },
          "prefix-{workspace}",
          resources,
        ).ok,
      ).toBe(false)
      expect(checkCodePuppyOfficeMcpSafety(connector.name, { ...config(connector.format), environment: { MCP_TRANSPORT: "sse" } }, workspace, resources).ok).toBe(false)
      expect(checkCodePuppyOfficeMcpSafety(connector.name, { ...config(connector.format), environment: { PYTHONPATH: "/tmp/inject" } }, workspace, resources).ok).toBe(false)
      // #1564:随包运行时不下载任何东西,uv 时代的包索引变量不再放行。
      for (const key of ["UV_DEFAULT_INDEX", "PIP_INDEX_URL"])
        expect(checkCodePuppyOfficeMcpSafety(connector.name, { ...config(connector.format), environment: { [key]: "https://pypi.tuna.tsinghua.edu.cn/simple" } }, workspace, resources).ok).toBe(false)
    }
  })
})
