// Unit tests for the `.codepuppy/` project workdir writer (ADR-019 / B3 artifact 回流). The module is
// electron-free and root-parameterized, so unlike ext-fs-installer we exercise REAL writes against a
// temp dir: scaffold seeding, run persistence, hostile artifact names, escape refusal, size caps.

import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import {
  codepuppyRoot,
  assertProjectCodePuppyRootIdentity,
  ensureCodePuppyScaffold,
  foldedArtifactNameKey,
  isSafeRunId,
  reserveArtifactSavedName,
  resolveProjectCodePuppyRoot,
  sanitizeArtifactName,
  safeResolveInCodePuppy,
  saveCloudRun,
  type SaveRunDeps,
} from "./codepuppy-workdir"
import type { CloudJobStatus } from "../preload/types"
// #1112 回归走真账本:真 registerDownloadedArtifact + 真 registeredArtifactNameOwner(生产装配)。
import { registerDownloadedArtifact, registeredArtifactNameOwner } from "./artifact-service"
import { ARTIFACT_SCHEMA_VERSION, type ArtifactDescriptor } from "../shared/cloud-artifact-descriptor"
import { PROJECT_HIDDEN_DIR } from "../../../ext/host/shared/project-hidden-dir"

let projectDir: string
beforeEach(() => {
  projectDir = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-workdir-"))
})
afterEach(() => {
  fs.rmSync(projectDir, { recursive: true, force: true })
})

const STATUS: CloudJobStatus = {
  api_version: "1",
  job_id: "job-1",
  status: "completed",
  autonomy: "pipeline",
  progress: { phase: "done" },
  artifact_ids: ["a1"],
  result: { ok: 1 },
  error: null,
}

// REQ-092:saveCloudRun 不再见到字节 —— download dep = 流式写入器(codepuppy-artifact-download),
// 这里以「把内容写到给定 target」的 mock 模拟其成功落盘副作用。
const okDownload =
  (content: string): SaveRunDeps["download"] =>
  async (_artifact, targetPath) => {
    fs.writeFileSync(targetPath, content)
    return {
      ok: true,
      path: targetPath,
      bytes: Buffer.byteLength(content),
      sha256: "0".repeat(64),
      verification: "unverified",
      via: "stream",
    }
  }

function deps(overrides: Partial<SaveRunDeps> = {}): SaveRunDeps {
  return {
    status: async () => STATUS,
    artifacts: async () => ({ job_id: "job-1", status: "completed", artifacts: [{ id: "a1", name: "report.md" }], artifact_ids: ["a1"] }),
    download: okDownload("# hi"),
    // #1112:默认 = 无账本(legacy meta 场次 register 也不会跑);真账本装配见下方 C5.5 回归。
    artifactNameOwner: () => undefined,
    ...overrides,
  }
}

describe("isSafeRunId", () => {
  test.each([["job-1"], ["A1_b.2-c"]])("accepts %p", (id) => expect(isSafeRunId(id)).toBe(true))
  test.each([[""], ["../x"], ["a/b"], [".hidden"], ["a".repeat(200)], ["."], [".."]])("rejects %p", (id) =>
    expect(isSafeRunId(id)).toBe(false))
})

describe("sanitizeArtifactName", () => {
  test("strips path structure", () => expect(sanitizeArtifactName("../../etc/passwd", "fb")).toBe("passwd"))
  test("windows separators too", () => expect(sanitizeArtifactName("..\\..\\evil.exe", "fb")).toBe("evil.exe"))
  test("dotfile → fallback", () => expect(sanitizeArtifactName(".env", "fb")).toBe("fb"))
  test("empty/undefined → fallback", () => {
    expect(sanitizeArtifactName("", "fb")).toBe("fb")
    expect(sanitizeArtifactName(undefined, "fb")).toBe("fb")
  })
  test("control chars removed, length capped", () => {
    expect(sanitizeArtifactName("a\x00b\x1fc.txt", "fb")).toBe("abc.txt")
    expect(sanitizeArtifactName("x".repeat(300), "fb")).toHaveLength(128)
  })
})

// #901: 折叠比较逻辑本身的单测——host-independent(不依赖测试机文件系统是否大小写敏感):我们只
// 断言 reserveArtifactSavedName 读到磁盘上真实存在的 "Report.pdf" 之后,对折叠键相同的
// "report.pdf" 请求做出的**决定**(是否改名),不依赖真实覆盖是否发生在这台机器上。把
// foldedArtifactNameKey 改回恒等函数(退化为精确比较)会让这些断言变红。
describe("foldedArtifactNameKey / reserveArtifactSavedName — #901", () => {
  test("folded key is NFC + lowercase", () => {
    expect(foldedArtifactNameKey("Report.PDF")).toBe("report.pdf")
    expect(foldedArtifactNameKey("report.pdf")).toBe(foldedArtifactNameKey("REPORT.PDF"))
  })

  test("desired name unchanged when no existing entry folds to the same key", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "artifact-reserve-"))
    try {
      expect(reserveArtifactSavedName(dir, "totally-different.pdf", "a1")).toBe("totally-different.pdf")
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })

  test("mangles when an existing on-disk file folds to the same key, even though the exact string differs", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "artifact-reserve-"))
    try {
      fs.writeFileSync(path.join(dir, "Report.pdf"), "existing bytes")
      const name = reserveArtifactSavedName(dir, "report.pdf", "a2")
      expect(name).not.toBe("report.pdf")
      expect(name).toBe("a2-report.pdf")
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })

  test("exact re-use of the same on-disk name is NOT treated as a collision (self, not a clash)", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "artifact-reserve-"))
    try {
      fs.writeFileSync(path.join(dir, "report.pdf"), "existing bytes")
      // requesting the exact same name back is a legitimate re-download/overwrite path (AC#6),
      // not the case-collision this reservation exists to prevent.
      expect(reserveArtifactSavedName(dir, "report.pdf", "a1")).toBe("report.pdf")
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })

  test("in-flight `.part` staging files never count as a collision", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "artifact-reserve-"))
    try {
      fs.writeFileSync(path.join(dir, "report.pdf.abc-def-ghi-12345678.part"), "")
      expect(reserveArtifactSavedName(dir, "report.pdf", "a1")).toBe("report.pdf")
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })

  test("in-batch (not-yet-on-disk) collisions are caught via the `taken` seed set", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "artifact-reserve-"))
    try {
      const taken = new Set<string>()
      const first = reserveArtifactSavedName(dir, "Report.pdf", "a1", taken)
      const second = reserveArtifactSavedName(dir, "report.pdf", "a2", taken)
      expect(first).toBe("Report.pdf")
      expect(second).not.toBe("report.pdf")
      expect(second).toBe("a2-report.pdf")
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })

  // ── #1112:账本占用谓词 —— 精确同名不同件必须让路,同件重下照旧覆盖 ────────────────────
  test("#1112 exact on-disk name claimed by ANOTHER artifact per ledger → diverted to id prefix", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "artifact-reserve-"))
    try {
      fs.writeFileSync(path.join(dir, "report.pdf"), "someone else's bytes")
      const claimed = (name: string) => foldedArtifactNameKey(name) === "report.pdf" // 账本:归 a1
      expect(reserveArtifactSavedName(dir, "report.pdf", "a2", undefined, claimed)).toBe("a2-report.pdf")
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })

  test("#1112 exact on-disk name owned by SELF per ledger → overwrite-in-place path preserved", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "artifact-reserve-"))
    try {
      fs.writeFileSync(path.join(dir, "report.pdf"), "my own earlier bytes")
      // 调用方组合的谓词形状:owner === self ⇒ false(不算他人占用)。
      expect(reserveArtifactSavedName(dir, "report.pdf", "a1", undefined, () => false)).toBe("report.pdf")
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })

  test("#1112 ledger claim blocks even when the file is gone from disk (register would refuse it)", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "artifact-reserve-"))
    try {
      const claimed = (name: string) => foldedArtifactNameKey(name) === "report.pdf"
      expect(reserveArtifactSavedName(dir, "report.pdf", "a2", undefined, claimed)).toBe("a2-report.pdf")
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })

  test("#1112 claimed id-prefixed candidate falls through to the numbered form (termination on finite ledger)", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "artifact-reserve-"))
    try {
      const owned = new Set(["report.pdf", "a2-report.pdf"])
      const claimed = (name: string) => owned.has(foldedArtifactNameKey(name))
      expect(reserveArtifactSavedName(dir, "report.pdf", "a2", undefined, claimed)).toBe("a2-2-report.pdf")
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })
})

describe("safeResolveInCodePuppy", () => {
  test("resolves inside .codepuppy", () => {
    expect(safeResolveInCodePuppy(projectDir, "runs", "r1")).toBe(path.join(fs.realpathSync(projectDir), PROJECT_HIDDEN_DIR, "runs", "r1"))
  })
  test("refuses .. escape", () => {
    expect(safeResolveInCodePuppy(projectDir, "..", "outside")).toBeNull()
    expect(safeResolveInCodePuppy(projectDir, "runs", "..", "..", "..", "etc")).toBeNull()
  })
  test("refuses relative / missing / file-root project dirs", () => {
    expect(safeResolveInCodePuppy("relative/dir", "runs")).toBeNull()
    expect(safeResolveInCodePuppy(path.join(projectDir, "nope"), "runs")).toBeNull()
    expect(safeResolveInCodePuppy(path.parse(projectDir).root, "runs")).toBeNull()
  })
  test("refuses symlinked .codepuppy pointing outside the project", () => {
    const outside = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-outside-"))
    try {
      fs.symlinkSync(outside, path.join(projectDir, PROJECT_HIDDEN_DIR))
      expect(safeResolveInCodePuppy(projectDir, "runs", "r1")).toBeNull()
    } finally {
      fs.rmSync(outside, { recursive: true, force: true })
    }
  })
})

describe("main project identity 三态", () => {
  test("real home、home alias、unknown 在任何 `.codepuppy` 读取/写入前拒绝", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-main-project-id-"))
    const home = path.join(root, "home")
    const project = path.join(root, "project")
    const alias = path.join(root, "home-alias")
    fs.mkdirSync(home)
    fs.mkdirSync(project)
    fs.symlinkSync(home, alias, "dir")
    try {
      expect(resolveProjectCodePuppyRoot(home, home).status).toBe("retired-home")
      expect(resolveProjectCodePuppyRoot(alias, home).status).toBe("retired-home")
      expect(resolveProjectCodePuppyRoot(path.join(root, "missing"), home).status).toBe("unknown")
      const admitted = resolveProjectCodePuppyRoot(project, home)
      expect(admitted.status).toBe("project")
      if (admitted.status === "project") expect(admitted.root).toBe(path.join(fs.realpathSync(project), PROJECT_HIDDEN_DIR))
    } finally {
      fs.rmSync(root, { recursive: true, force: true })
    }
  })

  test("`.codepuppy → retired root` 与退休根内项目拒绝，sentinel 原样且无 scaffold", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-main-retired-"))
    const home = path.join(root, "home")
    const retired = path.join(home, ".alpha")
    const project = path.join(root, "project")
    fs.mkdirSync(path.join(retired, "nested"), { recursive: true })
    fs.mkdirSync(project)
    fs.writeFileSync(path.join(retired, "sentinel"), "untouched")
    fs.symlinkSync(retired, path.join(project, PROJECT_HIDDEN_DIR), "dir")
    try {
      expect(resolveProjectCodePuppyRoot(project, home).status).toBe("unknown")
      expect(resolveProjectCodePuppyRoot(path.join(retired, "nested"), home).status).toBe("retired-home")
      expect(fs.readFileSync(path.join(retired, "sentinel"), "utf8")).toBe("untouched")
    } finally {
      fs.rmSync(root, { recursive: true, force: true })
    }
  })

  test("退休 `~/.alpha` realpath 遇 EACCES → unknown，不回退词法放行", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-main-retired-eacces-"))
    const home = path.join(root, "home")
    const project = path.join(root, "project")
    const locked = path.join(root, "locked")
    fs.mkdirSync(path.join(locked, "retired"), { recursive: true })
    fs.mkdirSync(home)
    fs.mkdirSync(project)
    fs.symlinkSync(path.join(locked, "retired"), path.join(home, ".alpha"), "dir")
    fs.chmodSync(locked, 0o000)
    try {
      expect(resolveProjectCodePuppyRoot(project, home)).toEqual({
        status: "unknown",
        reason: "retired global root identity cannot be confirmed",
      })
    } finally {
      fs.chmodSync(locked, 0o700)
      fs.rmSync(root, { recursive: true, force: true })
    }
  })

  test("root-aware recovery 复验拒绝被换成 symlink 的 project root", () => {
    const root = codepuppyRoot(projectDir)!
    fs.mkdirSync(root)
    expect(() => assertProjectCodePuppyRootIdentity(root)).not.toThrow()
    const elsewhere = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-main-drift-"))
    fs.rmSync(root, { recursive: true })
    fs.symlinkSync(elsewhere, root, "dir")
    try {
      expect(() => assertProjectCodePuppyRootIdentity(root)).toThrow()
    } finally {
      fs.rmSync(elsewhere, { recursive: true, force: true })
    }
  })
})

describe("ensureCodePuppyScaffold", () => {
  test("creates .codepuppy and seeds self-ignoring .gitignore once", () => {
    const root = ensureCodePuppyScaffold(projectDir)!
    expect(fs.readFileSync(path.join(root, ".gitignore"), "utf8")).toBe("*\n")
    fs.writeFileSync(path.join(root, ".gitignore"), "custom\n")
    ensureCodePuppyScaffold(projectDir) // idempotent — must not clobber user edits
    expect(fs.readFileSync(path.join(root, ".gitignore"), "utf8")).toBe("custom\n")
  })
})

describe("saveCloudRun", () => {
  test("happy path: status.json + contract.json + artifact bytes land under runs/<id>/", async () => {
    const res = await saveCloudRun(projectDir, "job-1", deps(), { autonomy: "pipeline", kind: "research" })
    expect(res.ok).toBe(true)
    if (!res.ok) return
    expect(res.files.sort()).toEqual(["artifacts/report.md", "contract.json", "status.json"].sort())
    expect(res.warnings).toEqual([])
    const runDir = path.join(projectDir, PROJECT_HIDDEN_DIR, "runs", "job-1")
    expect(JSON.parse(fs.readFileSync(path.join(runDir, "status.json"), "utf8")).status).toBe("completed")
    expect(JSON.parse(fs.readFileSync(path.join(runDir, "contract.json"), "utf8")).kind).toBe("research")
    expect(fs.readFileSync(path.join(runDir, "artifacts", "report.md"), "utf8")).toBe("# hi")
    expect(fs.existsSync(path.join(projectDir, PROJECT_HIDDEN_DIR, ".gitignore"))).toBe(true)
  })

  test("no contract → only status + artifacts", async () => {
    const res = await saveCloudRun(projectDir, "job-1", deps())
    expect(res.ok && !res.files.includes("contract.json")).toBe(true)
  })

  test("rejects bad run id and bad project dir before any I/O", async () => {
    expect(await saveCloudRun(projectDir, "../evil", deps())).toEqual({ ok: false, reason: "invalid run id" })
    expect(await saveCloudRun("/nope-not-here", "job-1", deps())).toEqual({ ok: false, reason: "invalid project directory" })
  })

  test("status error → ok:false, nothing written", async () => {
    const res = await saveCloudRun(projectDir, "job-1", deps({ status: async () => ({ error: "unauthorized" }) }))
    expect(res).toEqual({ ok: false, reason: "status: unauthorized" })
    expect(fs.existsSync(path.join(projectDir, PROJECT_HIDDEN_DIR, "runs", "job-1", "status.json"))).toBe(false)
  })

  // #1551 AC2(R2):列表失败不再被折成「空列表 + 一条 warning」—— 那正是「已回流」假成功的来源。
  test("artifact list error is a structured list failure (status.json still written)", async () => {
    const res = await saveCloudRun(projectDir, "job-1", deps({ artifacts: async () => ({ error: "network" }) }))
    expect(res.ok).toBe(true)
    if (!res.ok) return
    expect(res.failures).toEqual([{ scope: "list", code: "network" }])
    expect(res.files).toEqual(["status.json"])
  })

  test("#1551 manifest register failure is a structured register failure, not a warning", async () => {
    // 列表取自平台契约的 producer 夹具(vendor/alpha-platform contracts v1 artifact-list.json),真 descriptor 形状。
    const list = (
      await Bun.file(
        path.join(import.meta.dir, "../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/artifact-list.json"),
      ).json()
    ).value
    const res = await saveCloudRun(
      projectDir,
      "job-1",
      deps({
        artifacts: async () => list,
        register: () => ({ ok: false, reason: "manifest is read-only: corrupt (x)" }),
      }),
    )
    expect(res.ok).toBe(true)
    if (!res.ok) return
    expect(res.failures).toEqual([
      { scope: "register", artifactId: list.artifacts[0].id, code: "register-failed", detail: "manifest is read-only: corrupt (x)" },
    ])
    expect(res.warnings).toEqual([])
  })

  test("hostile artifact name is sanitized into the artifacts dir (no escape)", async () => {
    const res = await saveCloudRun(
      projectDir,
      "job-1",
      deps({
        artifacts: async () => ({ job_id: "job-1", status: "completed", artifacts: [{ id: "a1", name: "../../../../pwned" }], artifact_ids: ["a1"] }),
      }),
    )
    expect(res.ok).toBe(true)
    expect(fs.existsSync(path.join(projectDir, PROJECT_HIDDEN_DIR, "runs", "job-1", "artifacts", "pwned"))).toBe(true)
    expect(fs.existsSync(path.join(projectDir, "pwned"))).toBe(false)
  })

  test("name collision dedups with id prefix", async () => {
    const res = await saveCloudRun(
      projectDir,
      "job-1",
      deps({
        artifacts: async () => ({
          job_id: "job-1",
          status: "completed",
          artifacts: [{ id: "a1", name: "out.txt" }, { id: "a2", name: "out.txt" }],
          artifact_ids: ["a1", "a2"],
        }),
      }),
    )
    expect(res.ok).toBe(true)
    if (res.ok) expect(res.files).toContain(path.join("artifacts", "a2-out.txt"))
  })

  // #901: 只差大小写(APFS 默认大小写不敏感)在同一批(内存 Set 也能挡)与跨两次分开调用
  // (只能靠读盘)都必须被折叠比较挡住,否则第二次 rename 会静默覆盖第一次落盘的字节。
  test("case-insensitive collision within one batch dedups even though exact strings differ", async () => {
    const res = await saveCloudRun(
      projectDir,
      "job-1",
      deps({
        artifacts: async () => ({
          job_id: "job-1",
          status: "completed",
          artifacts: [
            { id: "a1", name: "Report.pdf" },
            { id: "a2", name: "report.pdf" },
          ],
          artifact_ids: ["a1", "a2"],
        }),
      }),
    )
    expect(res.ok).toBe(true)
    if (!res.ok) return
    expect(res.files).toContain(path.join("artifacts", "Report.pdf"))
    expect(res.files).toContain(path.join("artifacts", "a2-report.pdf"))
  })

  test("case-insensitive collision survives across separate saveCloudRun calls (not an in-memory set)", async () => {
    const first = await saveCloudRun(
      projectDir,
      "job-1",
      deps({
        artifacts: async () => ({ job_id: "job-1", status: "completed", artifacts: [{ id: "a1", name: "Report.pdf" }], artifact_ids: ["a1"] }),
        download: okDownload("first-content-AAA"),
      }),
    )
    expect(first.ok).toBe(true)

    const second = await saveCloudRun(
      projectDir,
      "job-1",
      deps({
        artifacts: async () => ({ job_id: "job-1", status: "completed", artifacts: [{ id: "a2", name: "report.pdf" }], artifact_ids: ["a2"] }),
        download: okDownload("second-content-BBB"),
      }),
    )
    expect(second.ok).toBe(true)
    if (!second.ok) return
    expect(second.files).toContain(path.join("artifacts", "a2-report.pdf"))

    const runDir = path.join(projectDir, PROJECT_HIDDEN_DIR, "runs", "job-1", "artifacts")
    // both files exist independently, each with the bytes its own download wrote — the first
    // artifact's content must not have been clobbered by the second, differently-cased download.
    expect(fs.readFileSync(path.join(runDir, "Report.pdf"), "utf8")).toBe("first-content-AAA")
    expect(fs.readFileSync(path.join(runDir, "a2-report.pdf"), "utf8")).toBe("second-content-BBB")
  })

  // ── #1112 C5.5 回归:精确同名 + 不同 artifactId,跨两次 saveCloudRun,走真账本 ────────────
  // #402 格 5 实测形态(修复前):第二件静默覆盖第一件的字节;register 事后发现冲突但只降级成
  // warning;manifest 仍为第一件断言已不成立的尺寸/摘要;第二件不在账本上;两次都报成功。
  // 本用例用真 registerDownloadedArtifact + 真 registeredArtifactNameOwner(与 cloud-ipc /
  // codepuppy-cloud-schedules 相同的生产装配),在修复前的 reserveArtifactSavedName 上必红。
  test("#1112 exact same name, different artifactId, across separate calls → second diverted, ledger and disk agree", async () => {
    const mkDescriptor = (id: string, name: string, size: number): ArtifactDescriptor => ({
      schemaVersion: ARTIFACT_SCHEMA_VERSION,
      id,
      source: "cloud",
      name,
      size,
      trust: "sandboxed",
      role: "primary",
      contentRef: { kind: "http-stream", url: `/v1/cloud/artifacts/${id}/content`, auth: "bearer" },
      verification: { status: "unverified" },
      provenance: { producer: "pipeline", jobId: "job_c55same" },
    })
    const contentA = "AAA-first"
    const contentB = "BBBB-second-BBBB"
    const A = mkDescriptor("art_job_c55same_0_aaaaaaaa", "report.bin", Buffer.byteLength(contentA))
    const B = mkDescriptor("art_job_c55same_1_bbbbbbbb", "report.bin", Buffer.byteLength(contentB))
    const realLedgerDeps = (artifacts: ArtifactDescriptor[], content: string): SaveRunDeps => ({
      status: async () => STATUS,
      artifacts: async () => ({ job_id: "job-1", status: "completed", artifacts, artifact_ids: artifacts.map((a) => a.id), result: null }),
      download: okDownload(content),
      register: (input) => registerDownloadedArtifact(projectDir, "job-1", input),
      artifactNameOwner: (name) => registeredArtifactNameOwner(projectDir, "job-1", name),
    })

    const first = await saveCloudRun(projectDir, "job-1", realLedgerDeps([A], contentA))
    expect(first.ok).toBe(true)
    if (!first.ok) return
    expect(first.files).toContain(path.join("artifacts", "report.bin"))
    expect(first.warnings).toEqual([])

    const second = await saveCloudRun(projectDir, "job-1", realLedgerDeps([B], contentB))
    expect(second.ok).toBe(true)
    if (!second.ok) return
    // 第二件让路(id 前缀消歧),登记成功 —— 没有任何「manifest 登记失败」的 warning。
    expect(second.files).toContain(path.join("artifacts", `${B.id}-report.bin`))
    expect(second.warnings).toEqual([])

    const runDir2 = path.join(projectDir, PROJECT_HIDDEN_DIR, "runs", "job-1", "artifacts")
    // 盘面:第一件的字节原封未动,第二件在自己的名字下。
    expect(fs.readFileSync(path.join(runDir2, "report.bin"), "utf8")).toBe(contentA)
    expect(fs.readFileSync(path.join(runDir2, `${B.id}-report.bin`), "utf8")).toBe(contentB)
    // 账本:两件各自在册,savedPath 与盘面一致,bytesOnDisk 与各自内容一致。
    expect(registeredArtifactNameOwner(projectDir, "job-1", "report.bin")).toBe(A.id)
    expect(registeredArtifactNameOwner(projectDir, "job-1", `${B.id}-report.bin`)).toBe(B.id)

    // C5.4 保持:同一件重下(同 id、同名、同尺寸)仍旧原地覆盖,不产生第三个文件。
    const refreshed = "AAA-2nd!!"
    expect(Buffer.byteLength(refreshed)).toBe(Buffer.byteLength(contentA))
    const third = await saveCloudRun(projectDir, "job-1", realLedgerDeps([A], refreshed))
    expect(third.ok).toBe(true)
    if (!third.ok) return
    expect(third.files).toContain(path.join("artifacts", "report.bin"))
    expect(third.warnings).toEqual([])
    expect(fs.readFileSync(path.join(runDir2, "report.bin"), "utf8")).toBe(refreshed)
    expect(fs.readdirSync(runDir2).sort()).toEqual([`${B.id}-report.bin`, "report.bin"])
  })

  test("download failure (e.g. over-limit at the streaming writer) is a structured download failure, no file listed", async () => {
    const res = await saveCloudRun(
      projectDir,
      "job-1",
      deps({ download: async () => ({ ok: false, error: "over-limit", detail: "descriptor size 5 > max 2" }) }),
    )
    expect(res.ok).toBe(true)
    if (res.ok) {
      expect(res.failures).toEqual([{ scope: "download", artifactId: "a1", code: "over-limit", detail: "descriptor size 5 > max 2" }])
      expect(res.files).toEqual(["status.json"])
      // REQ-092 AC#4:失败绝不产出看似成功的最终文件
      expect(fs.readdirSync(path.join(projectDir, PROJECT_HIDDEN_DIR, "runs", "job-1", "artifacts"))).toEqual([])
    }
  })

  test("download dep receives the guarded in-.codepuppy target path (path-escape guard reuse)", async () => {
    let seenTarget = ""
    const res = await saveCloudRun(
      projectDir,
      "job-1",
      deps({
        download: async (_a, targetPath) => {
          seenTarget = targetPath
          fs.writeFileSync(targetPath, "x")
          return { ok: true, path: targetPath, bytes: 1, sha256: "0".repeat(64), verification: "unverified", via: "stream" }
        },
      }),
    )
    expect(res.ok).toBe(true)
    expect(seenTarget).toBe(path.join(fs.realpathSync(projectDir), PROJECT_HIDDEN_DIR, "runs", "job-1", "artifacts", "report.md"))
  })
})
