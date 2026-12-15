import { expect, test } from "bun:test"
import { mkdtemp, mkdir, readdir, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { buildKernelTarball } from "../../../scripts/build-kernel-tarball"
import type { KernelDistributionPin } from "../../../scripts/build-kernel-tarball"
import { sha256Hex } from "./sha256"
import { captureFixture } from "../../ui-mac/test-fixtures/plugin-helper/fixture"

// Integration: execute the real packer and an isolated plain Node ESM consumer; no install step.
test("tarball is deterministic and imports standalone with no node_modules", async () => {
  const directory = await mkdtemp(join(tmpdir(), "kernel-tarball-"))
  const dirty = await mkdtemp(join(import.meta.dir, "../.tarball-test-"))
  try {
    await Bun.write(join(dirty, "input"), "uncommitted build input")
    await expect(buildKernelTarball(join(directory, "rejected.tgz"))).rejects.toThrow("Kernel distribution requires a clean working tree")
    const packageVersion = (await Bun.file(join(import.meta.dir, "../package.json")).json()).version
    const tarballFile = "codepuppy-kernel-" + packageVersion + ".tgz"
    const first = await buildKernelTarball(join(directory, "first", tarballFile), { allowDirty: true })
    const firstPin = await Bun.file(join(directory, "first/kernel-pin.json")).text()
    const second = await buildKernelTarball(join(directory, "second", tarballFile), { allowDirty: true })
    expect(await Bun.file(join(directory, "second/kernel-pin.json")).text()).toBe(firstPin)
    const pin: KernelDistributionPin = JSON.parse(firstPin)
    expect(pin).toEqual({
      schema: "codepuppy.kernel-pin.v1", packageVersion, kernelRevision: 9,
      alphaCodeCommit: Bun.spawnSync(["git", "rev-parse", "HEAD"], { cwd: import.meta.dir }).stdout.toString().trim(),
      tarballFile, tarballSha256: "sha256:" + sha256Hex(await Bun.file(first).bytes()),
    })
    expect(pin.alphaCodeCommit).toMatch(/^[a-f0-9]{40}$/)
    expect(pin.tarballSha256).toMatch(/^sha256:[a-f0-9]{64}$/)
    expect((await Bun.file(first).bytes())[9]).toBe(0xff)
    expect(sha256Hex(await Bun.file(first).bytes())).toBe(sha256Hex(await Bun.file(second).bytes()))
    const consumer = join(directory, "consumer")
    await mkdir(consumer)
    const extracted = Bun.spawnSync(["tar", "-xzf", first, "-C", consumer])
    expect(extracted.exitCode).toBe(0)
    expect(await readdir(consumer)).toEqual(["package"])
    const manifest = await Bun.file(join(consumer, "package/package.json")).json()
    expect(manifest.dependencies).toBeUndefined()
    expect(manifest.exports["."].default).toBe("./dist/index.js")
    const entry = join(consumer, "package/dist/index.js")
    // Syntax inspection catches imports even if they would otherwise resolve from the workspace.
    const source = await Bun.file(entry).text()
    expect(new Bun.Transpiler({ loader: "js" }).scan(source).imports).toEqual([])
    const fixture = await captureFixture("plugins/frontend-design")
    await Bun.write(join(consumer, "SKILL.md"), await fixture.readFile("skills/frontend-design/SKILL.md"))
    await Bun.write(join(consumer, "verify.mjs"), `
      import { strict as assert } from "node:assert";
      import { createHash } from "node:crypto";
      import { readFileSync } from "node:fs";
      import { KERNEL_REVISION, requiredKernelRevision, decodePluginPackageV2, sha256Hex, canonicalJsonBytes, decodePluginCatalogV2, convertBundledPlugin, convertPluginTree, targetPlatformOf, installedPackageTree, decodePlatformPayloadIndexV1 } from "./package/dist/index.js";
      assert.equal(KERNEL_REVISION, 9);
      assert.equal(targetPlatformOf("win32", "arm64"), "win32-arm64");
      assert.equal(typeof installedPackageTree, "function");
      assert.equal(typeof decodePlatformPayloadIndexV1, "function");
      const bytes = canonicalJsonBytes({ z: "中文", a: [true, null] });
      assert.equal(sha256Hex(bytes), createHash("sha256").update(bytes).digest("hex"));
      const source = new Uint8Array(readFileSync("SKILL.md"));
      const capture = { source: { kind: "folder", locator: "sample" }, materialization: "copy", nodes: [{ kind: "file", path: "SKILL.md", mode: 420, bytes: source.length, digest: "sha256:" + sha256Hex(source) }], readFile: async () => source };
      const converted = await convertPluginTree(capture, { id: "skill:sample", ownership: { authored: "sample", curated: false, distributed: "third-party", supportTier: "community" } });
      assert.equal(requiredKernelRevision(converted.package), 1);
      const presented = { ...converted.package, presentation: { displayName: "Word 文档读写", tools: ["read_document"] } };
      assert.equal(requiredKernelRevision(presented), 3);
      assert.equal(decodePluginPackageV2(presented).ok, true);
      const localized = { ...presented, presentation: { locales: { en: { displayName: "Documents", description: "Read documents" } } } };
      assert.equal(requiredKernelRevision(localized), 4);
      assert.equal(decodePluginPackageV2(localized).ok, true);
      const bundled = (locator) => ({ ...localized, provider: "bundled", source: { kind: "bundled", locator } });
      assert.equal(requiredKernelRevision(bundled("cua-mcp")), 9);
      assert.equal(requiredKernelRevision(bundled("office-mcp")), 4);
      assert.equal(converted.package.entries[0].sourceName, "frontend-design");
      const result = decodePluginCatalogV2({ schema: "codepuppy.plugin-catalog.v2", version: "1", generatedAt: "2026-11-30T00:00:00Z", kernelRevision: KERNEL_REVISION, packages: [{ id: "skill:sample", minKernelRevision: converted.package.requires.kernelRevision, manifest: converted.package }] });
      assert.equal(result.ok, true);
      assert.equal(result.usable.length, 1);
      assert.equal(typeof convertBundledPlugin, "function");
      console.log("standalone kernel OK on Node " + process.versions.node);
    `)
    const executed = Bun.spawnSync([process.env.KERNEL_NODE22 ?? "node", "verify.mjs"], { cwd: consumer, env: { PATH: process.env.PATH! } })
    expect(executed.stderr.toString()).toBe("")
    expect(executed.exitCode).toBe(0)
    expect(executed.stdout.toString()).toContain("standalone kernel OK on Node")
  } finally { await rm(dirty, { recursive: true, force: true }); await rm(directory, { recursive: true, force: true }) }
})
