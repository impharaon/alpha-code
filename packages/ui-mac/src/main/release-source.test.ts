import { afterEach, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { assertReleaseSource } from "../../scripts/release-source"

const packageDir = path.resolve(import.meta.dir, "../..")
const dirs: string[] = []
afterEach(() => dirs.splice(0).forEach((dir) => fs.rmSync(dir, { recursive: true, force: true })))

function git(cwd: string, ...args: string[]) {
  const result = spawnSync("git", ["-c", "user.name=Release Test", "-c", "user.email=release@example.invalid", ...args], { cwd, encoding: "utf8" })
  expect(result.status, result.stderr).toBe(0)
  return result.stdout.trim()
}

// Git 格式由真实裸仓/克隆生成;打包配置及其依赖逐字复制本仓文件,不伪造配置。
function fixture() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-release-source-"))
  dirs.push(dir)
  git(dir, "init", "--bare", "origin.git")
  git(dir, "clone", path.join(dir, "origin.git"), "work")
  // The package lies where it does in the repository: its configuration reaches out of it (`../ext`, `../../scripts`).
  const cwd = path.join(dir, "work/packages/ui-mac")
  fs.mkdirSync(cwd, { recursive: true })
  git(cwd, "switch", "-c", "alpha")
  // The config's static load closure, including the bundled-runtime manifest and its pure Node leaves (#1882).
  for (const file of ["electron-builder.config.ts", "scripts/target-arch.ts", "scripts/release-source.ts", "scripts/build-identity.ts", "src/shared/route-manifest.ts", "../ext/scripts/bundled-runtimes.manifest.ts", "../ext/scripts/bundled-runtimes.ts", "scripts/bundled-runtimes.manifest.ts", "../ext/scripts/program-artifacts.ts", "scripts/bundled-runtimes.ts", "../ext/host/shared/connector-launchers-manifest.ts", "../ext/host/shared/binary-target.ts", "../ext/host/shared/document-build-paths.ts", "../ext/host/shared/computer-use-service.ts", "src/shared/asar-header.ts", "../ext/resources/connector-launchers/lock.json", "../util/src/codepuppy-office-layout.ts", "scripts/build-package-manager-helper.ts", "../ext/scripts/build-package-manager-helper.ts", "../ext/scripts/build-fence-addon.ts", "src/main/package-manager-helper.ts", "../ext/host/main/process-fence-apply.ts", "scripts/release-version.ts", "src/main/release-sbom.ts", "src/main/document-resources.ts", "../ext/host/shared/document-resources.ts", "src/main/connector-launcher-paths.ts", "../ext/host/main/user-data-layout.ts", "../../scripts/native-package/identity.ts"]) {
    fs.mkdirSync(path.dirname(path.join(cwd, file)), { recursive: true })
    fs.copyFileSync(path.join(packageDir, file), path.join(cwd, file))
  }
  fs.writeFileSync(path.join(cwd, ".gitignore"), "node_modules\n")
  git(cwd, "add", ".", "../..")
  git(cwd, "commit", "-m", "release source snapshot")
  git(cwd, "push", "-u", "origin", "alpha")
  fs.symlinkSync(path.join(packageDir, "node_modules"), path.join(cwd, "node_modules"))
  return cwd
}

/** The folder the clone and its bare origin lie in. */
const outside = (cwd: string) => path.resolve(cwd, "../../..")

function advance(cwd: string) {
  git(outside(cwd), "clone", "--branch", "alpha", path.join(outside(cwd), "origin.git"), "upstream")
  const upstream = path.join(outside(cwd), "upstream")
  git(upstream, "commit", "--allow-empty", "-m", "trunk advanced during packaging")
  git(upstream, "push", "origin", "alpha")
  return git(upstream, "rev-parse", "HEAD")
}

const codeOf = (run: () => unknown) => {
  try {
    run()
  } catch (error) {
    return (error as { code?: string }).code
  }
  return "returned"
}

describe("assertReleaseSource", () => {
  test("最新且干净返回完整 SHA;忽略文件不算脏", () => {
    const cwd = fixture()
    expect(assertReleaseSource(cwd, undefined)).toBe(git(cwd, "rev-parse", "HEAD"))
  })
  test("R-08:打包途中主线前进(正常并发合并)不取消发布 —— 源仍是主线祖先", () => {
    const cwd = fixture()
    const head = git(cwd, "rev-parse", "HEAD")
    advance(cwd)
    expect(assertReleaseSource(cwd, head)).toBe(head)
  })
  test("R-08:本地独有提交不在主线上 ⇒ release-source-not-ancestor,并列出本地提交", () => {
    const cwd = fixture()
    git(cwd, "commit", "--allow-empty", "-m", "local release change")
    expect(codeOf(() => assertReleaseSource(cwd, undefined))).toBe("release-source-not-ancestor")
    expect(() => assertReleaseSource(cwd, undefined)).toThrow(/origin\/alpha\.\.HEAD[\s\S]*local release change/)
  })
  test("R-08:HEAD 离开冻结的发布源 ⇒ release-source-changed(即使新 HEAD 也在主线上)", () => {
    const cwd = fixture()
    const frozen = git(cwd, "rev-parse", "HEAD")
    const moved = advance(cwd)
    git(cwd, "fetch", "origin", "alpha")
    git(cwd, "merge", "--ff-only", "origin/alpha")
    expect(git(cwd, "rev-parse", "HEAD")).toBe(moved) // HEAD really left the frozen commit (and is on the main line)
    expect(codeOf(() => assertReleaseSource(cwd, frozen))).toBe("release-source-changed")
  })
  test("R-08:历史被改写、源不再可达 ⇒ release-source-not-ancestor", () => {
    const cwd = fixture()
    const frozen = git(cwd, "rev-parse", "HEAD")
    const upstream = path.join(outside(cwd), "rewrite")
    git(outside(cwd), "clone", "--branch", "alpha", path.join(outside(cwd), "origin.git"), "rewrite")
    git(upstream, "commit", "--amend", "--allow-empty", "-m", "rewritten trunk")
    git(upstream, "push", "--force", "origin", "alpha")
    expect(codeOf(() => assertReleaseSource(cwd, frozen))).toBe("release-source-not-ancestor")
  })
  for (const tracked of [true, false])
    test(tracked ? "已跟踪文件改动拒绝并点名" : "未跟踪文件拒绝并点名", () => {
      const cwd = fixture()
      const file = tracked ? ".gitignore" : "untracked.txt"
      fs.appendFileSync(path.join(cwd, file), "changed\n")
      expect(() => assertReleaseSource(cwd, undefined)).toThrow(` packages/ui-mac/${file}`)
      expect(() => assertReleaseSource(cwd, undefined)).toThrow("同步到最新主线 origin/alpha 后重新打包")
      expect(codeOf(() => assertReleaseSource(cwd, undefined))).toBe("release-source-dirty")
    })
  test("origin 不可达:fetch 失败即拒绝", () => {
    const cwd = fixture()
    git(cwd, "remote", "set-url", "origin", path.join(cwd, "missing-origin"))
    expect(() => assertReleaseSource(cwd, undefined)).toThrow("git fetch origin alpha 失败")
  })
})

describe("#1631 真实 beforePack", () => {
  for (const channel of ["prod", "beta", "dev"])
    for (const sign of ["1", "0"])
      test(`${channel} sign=${sign}:脏检出只拦 beta/prod 签名包,且先于架构检查`, () => {
        const cwd = fixture()
        fs.writeFileSync(path.join(cwd, "untracked.txt"), "dirty\n")
        const result = spawnSync(process.execPath, ["-e", `
          Object.defineProperty(process, "platform", { value: "darwin" })
          const { Arch } = await import("electron-builder")
          const config = (await import(${JSON.stringify(path.join(cwd, "electron-builder.config.ts"))})).default
          await config.beforePack({ electronPlatformName: "linux", arch: Arch.x64 })
          await config.beforePack({ electronPlatformName: "darwin", arch: Arch.x64 })
        `], { cwd, encoding: "utf8", env: { ...process.env, OPENCODE_CHANNEL: channel, CODEPUPPY_SIGN: sign, GITHUB_ACTIONS: "false", CODEPUPPY_TARGET_ARCH: "arm64" } })
        expect(result.status).toBe(1)
        expect(result.stderr).toContain(channel !== "dev" && sign === "1" ? "工作区有未提交改动" : "正在打 x64 包")
      })
})

describe("#1631 manifest CLI", () => {
  for (const channel of ["prod", "beta"])
    test(`${channel}:源不在主线上,produce 拒绝且不产出 manifest`, () => {
      const cwd = fixture()
      git(cwd, "commit", "--allow-empty", "-m", "unmerged release change")
      const dist = path.join(outside(cwd), "dist")
      const result = spawnSync(process.execPath, [path.join(packageDir, "scripts/release-manifest.ts"), "produce", "--channel", channel, "--dist", dist], {
        cwd, encoding: "utf8", env: { ...process.env, CODEPUPPY_TARGET_ARCH: "arm64", CODEPUPPY_RELEASE_SOURCE_COMMIT: "" },
      })
      expect(result.status).toBe(1)
      expect(result.stderr).toContain("unmerged release change")
      expect(fs.existsSync(path.join(dist, "codepuppy-release-manifest.json"))).toBe(false)
    })
})
