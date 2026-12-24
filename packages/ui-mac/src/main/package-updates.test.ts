import { expect, mock, spyOn, test } from "bun:test"
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { fixtureCommit, fixtureRoot } from "../../test-fixtures/plugin-helper/fixture"
import { fixtureFetch } from "../../test-fixtures/plugin-helper/source-fetch"
import type { PackageSourceV1 } from "../../../ext/host/shared/plugin-install"
import type { PackageGraphV1 } from "../shared/installed-package-view"
import { pluginContentDigest } from "./install-from-source"
import { createPackageUpdateChecker } from "./package-updates"
import { createPluginSources, parseGitHubSource } from "./plugin-sources"
import { sourceOf } from "./package-source"
import { validSource } from "../../../ext/host/shared/plugin-install"

// `latest` aliases are what a live registry/codeload answers; the recorded fixtures only hold pinned addresses.
const fetchLatest = (aliases: Record<string, string>) => async (url: string | URL | Request) => {
  const address = String(url)
  return fixtureFetch(aliases[address] ?? address)
}
const graphOf = (packageId: string, source: PackageSourceV1 | undefined, envelopeDigest = "sha256:" + "0".repeat(64)) => ({ packageId, source, envelopeDigest }) as unknown as PackageGraphV1
function checker(graphs: PackageGraphV1[], fetch: (url: string) => Promise<Response>, versions: Record<string, string | null> = {}, catalogVersion: (id: string) => Promise<string | undefined> = async () => undefined) {
  const sources = createPluginSources({ catalog: async () => [], fetch })
  return { sources, ...createPackageUpdateChecker({ installed: () => graphs.map(graph => ({ graph, version: versions[graph.packageId] ?? null })), sources, catalogVersion }) }
}
const npmLatest = { "https://registry.npmjs.org/opencode-skills-hub/latest": "https://registry.npmjs.org/opencode-skills-hub/0.0.5" }

test("an npm package is behind when the registry's latest version differs, and current when it matches", async () => {
  const npm = (version: string): PackageSourceV1 => ({ kind: "npm", ecosystem: "opencode", name: "opencode-skills-hub", version, integrity: "sha512-x" })
  const behind = await checker([graphOf("opencode:hub", npm("0.0.4"))], fetchLatest(npmLatest)).check()
  expect(behind).toMatchObject([{ packageId: "opencode:hub", status: "available", installed: "0.0.4", latest: "0.0.5", upgrade: { kind: "candidate" } }])
  expect(await checker([graphOf("opencode:hub", npm("0.0.5"))], fetchLatest(npmLatest)).check()).toEqual([{ packageId: "opencode:hub", status: "current", installed: "0.0.5" }])
})

test("the candidate an update names installs the newer release through the ordinary candidate capture", async () => {
  const source: PackageSourceV1 = { kind: "npm", ecosystem: "opencode", name: "opencode-skills-hub", version: "0.0.4", integrity: "sha512-x" }
  const h = checker([graphOf("opencode:hub", source)], fetchLatest(npmLatest))
  const [update] = await h.check()
  if (update?.status !== "available" || update.upgrade.kind !== "candidate") throw Error("expected an available candidate update")
  const converted = await h.sources.convertCandidate(update.upgrade.candidateId)
  expect(converted.ok && converted.capture.source).toMatchObject({ kind: "npm", version: "0.0.5" })
})

test("a Git package is behind when the repository's current commit differs from the installed one", async () => {
  const { trees } = await Bun.file(join(fixtureRoot, "opencode/provenance.json")).json() as { trees: { repository: string; commit: string }[] }
  const tree = trees.find(item => item.repository.endsWith("/superpowers"))!
  const head = fetchLatest({ [`https://codeload.github.com/obra/superpowers/tar.gz/HEAD`]: `https://codeload.github.com/obra/superpowers/tar.gz/${tree.commit}` })
  const git = (commit: string): PackageSourceV1 => ({ kind: "git", repository: tree.repository, commit, path: "" })
  expect(await checker([graphOf("local:sp", git("a".repeat(40)))], head).check()).toMatchObject([{ status: "available", installed: "a".repeat(12), latest: tree.commit.slice(0, 12), upgrade: { kind: "candidate" } }])
  expect(await checker([graphOf("local:sp", git(tree.commit))], head).check()).toMatchObject([{ status: "current" }])
})

test("a marketplace plugin is found again through its marketplace and compared by commit", async () => {
  const head = fetchLatest({
    "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/HEAD": "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/refs/heads/main",
  })
  const market = (commit: string): PackageSourceV1 => ({ kind: "marketplace", ecosystem: "claude", repository: "https://github.com/anthropics/claude-plugins-official", commit, path: "external_plugins/context7", entryName: "context7" })
  expect(await checker([graphOf("claude:context7", market("b".repeat(40)))], head).check()).toMatchObject([{ status: "available", latest: fixtureCommit.slice(0, 12) }])
  expect(await checker([graphOf("claude:context7", market(fixtureCommit))], head).check()).toMatchObject([{ status: "current" }])
})

test("a local folder is behind when its content changed on disk since it was installed", async () => {
  const directory = mkdtempSync(join(tmpdir(), "update-local-"))
  try {
    cpSync(join(fixtureRoot, "plugins/frontend-design"), directory, { recursive: true })
    const probe = createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
    const prepared = await probe.prepareCapture(await probe.captureFolder(directory))
    if (prepared.kind !== "package") throw Error("expected a single package")
    const converted = await probe.convertCandidate(prepared.candidateId)
    if (!converted.ok) throw Error("fixture must convert")
    const source: PackageSourceV1 = { kind: "local-folder", path: directory }
    const graph = graphOf("local:frontend-design", source, pluginContentDigest(converted.package))
    expect(await checker([graph], fixtureFetch).check()).toMatchObject([{ status: "current" }])
    writeFileSync(join(directory, "added-after-install.md"), "# new\n")
    expect(await checker([graph], fixtureFetch).check()).toMatchObject([{ status: "available", upgrade: { kind: "candidate" } }])
  } finally { rmSync(directory, { recursive: true, force: true }) }
})

test.each(["package:github", "mcp:playwright"])("catalog package %s compares its installed version with the catalog's current one", async packageId => {
  const source: PackageSourceV1 = { kind: "catalog" }
  const run = (installed: string, latest: { listed: true; version: string } | { listed: false } | undefined) => checker([graphOf(packageId, source)], fixtureFetch, { [packageId]: installed }, async () => latest).check()
  expect(await run("1.0.0", { listed: true, version: "1.1.0" })).toEqual([{ packageId, status: "available", installed: "1.0.0", latest: "1.1.0", upgrade: { kind: "catalog", catalogId: packageId } }])
  expect(await run("1.1.0", { listed: true, version: "1.1.0" })).toEqual([{ packageId, status: "current", installed: "1.1.0" }])
  // DESIGN-v033-plugins-preview-office §4.7:目录取不到才是 unreachable;目录里已没有这个包是 not-listed。
  expect(await run("1.1.0", undefined)).toEqual([{ packageId, status: "unknown", reason: "unreachable" }])
  expect(await run("1.1.0", { listed: false })).toEqual([{ packageId, status: "unknown", reason: "not-listed" }])
})

// §4.7:marketplace 条目按清单里插件自己的 name(pluginKey)找回,显示名改了也照样对上。
test("a marketplace plugin is matched by the entry's plugin key, not its display name", async () => {
  const source: PackageSourceV1 = { kind: "marketplace", ecosystem: "claude", repository: "https://github.com/example/market", commit: "a".repeat(40), path: "plugins/tool", entryName: "tool" }
  const capture = { source: { kind: "marketplace", locator: "https://github.com/example/market", commit: "b".repeat(40) } }
  const sources = {
    captureGit: async () => capture,
    prepareCapture: async () => ({ kind: "marketplace", entries: [{ id: "candidate:renamed", pluginKey: "tool", displayName: "A renamed tool", description: "", source: "claude-marketplace" }] }),
    isCommandCandidate: () => false,
    convertCandidate: async () => ({ ok: true, capture: { source: { kind: "marketplace", locator: "https://github.com/example/market", repository: "https://github.com/example/market", commit: "b".repeat(40), pluginPath: "plugins/tool", ecosystem: "claude", entryName: "tool" } } }),
    latestRelease: async () => { throw Error("unused") },
    captureFolder: async () => { throw Error("unused") },
  } as unknown as Parameters<typeof createPackageUpdateChecker>[0]["sources"]
  const updates = createPackageUpdateChecker({ installed: () => [{ graph: graphOf("claude:tool", source), version: null }], sources, catalogVersion: async () => undefined })
  expect(await updates.check()).toEqual([{ packageId: "claude:tool", status: "available", installed: "a".repeat(12), latest: "b".repeat(12), upgrade: { kind: "candidate", candidateId: "candidate:renamed" } }])
})

test("an unreachable source or a package without a source is unknown, never reported as current", async () => {
  const down = async () => new Response("unavailable", { status: 503 })
  const npm: PackageSourceV1 = { kind: "npm", ecosystem: "opencode", name: "opencode-skills-hub", version: "0.0.4", integrity: "sha512-x" }
  expect(await checker([graphOf("a", npm), graphOf("b", { kind: "created" }), graphOf("c", undefined)], down).check()).toEqual([
    { packageId: "a", status: "unknown", reason: "unreachable" },
    { packageId: "b", status: "unknown", reason: "no-source" },
    { packageId: "c", status: "unknown", reason: "no-source" },
  ])
})

test("a recorded local-folder without a path has no update source", async () => {
  expect(await checker([graphOf("local:old", { kind: "local-folder" })], fixtureFetch).check()).toEqual([
    { packageId: "local:old", status: "unknown", reason: "no-source" },
  ])
})

test("checking a command marketplace entry compares its archive commit without running its locator", async () => {
  // xcode is the source: command entry in the recorded official marketplace (fixture provenance.json).
  const locateCommand = mock(async () => { throw Error("locator must never run") })
  const sources = createPluginSources({ catalog: async () => [], fetch: fetchLatest({
    "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/HEAD": "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/refs/heads/main",
  }), locateCommand })
  const conversion = spyOn(sources, "convertCandidate")
  const updates = createPackageUpdateChecker({ sources, catalogVersion: async () => undefined, installed: () => [{ graph: graphOf("claude:xcode", {
    kind: "marketplace", ecosystem: "claude", repository: "https://github.com/anthropics/claude-plugins-official", commit: fixtureCommit, path: "", entryName: "xcode",
  }), version: null }] })
  expect(await updates.check()).toEqual([{ packageId: "claude:xcode", status: "current", installed: fixtureCommit.slice(0, 12) }])
  expect(conversion).not.toHaveBeenCalled()
  expect(locateCommand).not.toHaveBeenCalled()
})

test("checking a local marketplace command entry has no source and never runs its locator", async () => {
  const h = checker([graphOf("local:xcode", { kind: "local-folder", path: fixtureRoot })], fixtureFetch)
  const convert = spyOn(h.sources, "convertCandidate")
  expect(await h.check()).toEqual([{ packageId: "local:xcode", status: "unknown", reason: "no-source" }])
  expect(convert).not.toHaveBeenCalled()
})

test("repeated Git and marketplace update checks refetch mutable refs and retain pinned archives", async () => {
  const { trees } = await Bun.file(join(fixtureRoot, "opencode/provenance.json")).json() as { trees: { repository: string; commit: string }[] }
  const tree = trees.find(item => item.repository.endsWith("/superpowers"))!
  const fetched: string[] = []
  const head = fetchLatest({
    "https://codeload.github.com/obra/superpowers/tar.gz/HEAD": `https://codeload.github.com/obra/superpowers/tar.gz/${tree.commit}`,
    "https://codeload.github.com/obra/superpowers/tar.gz/refs/heads/main": `https://codeload.github.com/obra/superpowers/tar.gz/${tree.commit}`,
    "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/HEAD": "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/refs/heads/main",
  })
  const h = checker([
    graphOf("local:head", { kind: "git", repository: tree.repository, commit: tree.commit, path: "" }),
    graphOf("local:branch", { kind: "git", repository: tree.repository, ref: "refs/heads/main", commit: tree.commit, path: "" }),
    graphOf("local:pinned", { kind: "git", repository: tree.repository, ref: tree.commit, commit: tree.commit, path: "" }),
    graphOf("claude:context7", { kind: "marketplace", ecosystem: "claude", repository: "https://github.com/anthropics/claude-plugins-official", commit: fixtureCommit, path: "external_plugins/context7", entryName: "context7" }),
  ], async url => { fetched.push(url); return head(url) })
  await h.check()
  await h.check()
  for (const ref of ["HEAD", "refs/heads/main"]) expect(fetched.filter(url => url === `https://codeload.github.com/obra/superpowers/tar.gz/${ref}`)).toHaveLength(2)
  expect(fetched.filter(url => url === `https://codeload.github.com/obra/superpowers/tar.gz/${tree.commit}`)).toHaveLength(1)
  expect(fetched.filter(url => url === "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/HEAD")).toHaveLength(2)
})

// I-07:装的是 Git 仓库里的一个插件,而该仓库同时用 marketplace 清单列出多个插件 —— 按插件键(包 ID local:<键>)找回那一个。
test("a Git package whose repository lists several plugins in a marketplace manifest is found again by its plugin key", async () => {
  const head = fetchLatest({ "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/HEAD": "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/refs/heads/main" })
  const git = (commit: string): PackageSourceV1 => ({ kind: "git", repository: "https://github.com/anthropics/claude-plugins-official", commit, path: "" })
  const h = checker([graphOf("local:frontend-design", git("b".repeat(40)))], head)
  const [update] = await h.check()
  expect(update).toMatchObject({ status: "available", installed: "b".repeat(12), latest: fixtureCommit.slice(0, 12), upgrade: { kind: "candidate" } })
  if (update?.status !== "available" || update.upgrade.kind !== "candidate") throw Error("expected an available candidate update")
  const converted = await h.sources.convertCandidate(update.upgrade.candidateId)
  expect(converted.ok && converted.package.name).toBe("frontend-design")
  expect(await checker([graphOf("local:frontend-design", git(fixtureCommit))], head).check()).toMatchObject([{ status: "current" }])
})

test("a local folder marketplace entry is behind after its own plugin changed on disk, and the upgrade candidate carries the new content", async () => {
  const directory = mkdtempSync(join(tmpdir(), "update-local-market-"))
  try {
    for (const name of ["frontend-design", "design-notes"]) cpSync(join(fixtureRoot, "plugins/frontend-design"), join(directory, "plugins", name), { recursive: true })
    writeFileSync(join(directory, "plugins/design-notes/.claude-plugin/plugin.json"), JSON.stringify({ name: "design-notes", description: "notes" }))
    mkdirSync(join(directory, ".claude-plugin"), { recursive: true })
    writeFileSync(join(directory, ".claude-plugin/marketplace.json"), JSON.stringify({ name: "mine", owner: { name: "me" }, plugins: [
      { name: "frontend-design", source: "./plugins/frontend-design", description: "design" },
      { name: "design-notes", source: "./plugins/design-notes", description: "notes" },
    ] }))
    const probe = createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
    const prepared = await probe.prepareCapture(await probe.captureFolder(directory))
    if (prepared.kind !== "marketplace") throw Error("expected a marketplace")
    const installed = await probe.convertCandidate(prepared.entries.find(entry => entry.pluginKey === "design-notes")!.id)
    if (!installed.ok) throw Error("fixture must convert")
    const graph = graphOf("local:design-notes", { kind: "local-folder", path: directory }, pluginContentDigest(installed.package))
    expect(await checker([graph], fixtureFetch).check()).toMatchObject([{ status: "current" }])
    writeFileSync(join(directory, "plugins/frontend-design/added-elsewhere.md"), "# other plugin\n")
    expect(await checker([graph], fixtureFetch).check()).toMatchObject([{ status: "current" }])
    writeFileSync(join(directory, "plugins/design-notes/added-after-install.md"), "# new\n")
    const h = checker([graph], fixtureFetch)
    const [update] = await h.check()
    if (update?.status !== "available" || update.upgrade.kind !== "candidate") throw Error("expected an available candidate update")
    const next = await h.sources.convertCandidate(update.upgrade.candidateId)
    expect(next.ok && next.package.name).toBe("design-notes")
    expect(next.ok && pluginContentDigest(next.package)).not.toBe(pluginContentDigest(installed.package))
  } finally { rmSync(directory, { recursive: true, force: true }) }
})

// I-07 R1:从 owner/repo#stable 的多插件仓库装的条目,来源记下 stable;查更新读的是 stable,不是 HEAD。
test("a marketplace plugin installed from a named branch keeps that branch, and checking for updates reads that branch, not HEAD", async () => {
  const fetched: string[] = []
  const fetch = async (url: string) => { fetched.push(url); return fixtureFetch(url.replace(/\/tar\.gz\/stable$/, "/tar.gz/refs/heads/main")) }
  const sources = createPluginSources({ catalog: async () => [], fetch })
  const typed = parseGitHubSource("anthropics/claude-plugins-official#stable")!
  const prepared = await sources.prepareCapture(await sources.captureGit(typed.repository, typed.ref, typed.path))
  if (prepared.kind !== "marketplace") throw Error("expected a marketplace")
  const converted = await sources.convertCandidate(prepared.entries.find(entry => entry.pluginKey === "context7")!.id)
  if (!converted.ok) throw Error("fixture must convert")
  const source = sourceOf(converted.capture)
  expect(source).toMatchObject({ kind: "marketplace", ref: "stable", entryName: "context7", commit: fixtureCommit })
  expect(validSource(source)).toBe(true)
  fetched.length = 0
  const updates = createPackageUpdateChecker({ installed: () => [{ graph: graphOf("claude:context7", { ...source, commit: "b".repeat(40) } as PackageSourceV1), version: null }], sources: createPluginSources({ catalog: async () => [], fetch }), catalogVersion: async () => undefined })
  expect(await updates.check()).toMatchObject([{ status: "available", latest: fixtureCommit.slice(0, 12) }])
  expect(fetched.some(url => url.endsWith("/anthropics/claude-plugins-official/tar.gz/stable"))).toBe(true)
  expect(fetched.some(url => url.endsWith("/tar.gz/HEAD"))).toBe(false)
})
