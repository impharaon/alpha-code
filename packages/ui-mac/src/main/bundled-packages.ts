import { convertBundledPlugin, sha256Hex } from "@codepuppy/kernel"
import { readFileSync, readdirSync } from "node:fs"
import { join } from "node:path"
import { resourcesRoot } from "./runtime-resources"

/** appResources declarations are decoded only by the kernel's bundled adapter. */
export async function readBundledPackages(appResources = resourcesRoot()) {
  return Promise.all(readdirSync(join(appResources, "bundled-packages")).map(async name => {
    const declaration = readFileSync(join(appResources, "bundled-packages", name, "codepuppy-package.json"))
    const converted = await convertBundledPlugin({ source: { kind: "folder", locator: "appResources" }, materialization: "copy", nodes: [], readFile: async path => path === "codepuppy-package.json" ? declaration : readFileSync(join(appResources, path)) })
    const manifest = converted.package
    if (manifest.materialization !== "copy" || manifest.tree.some(node => node.kind === "symlink")) throw Error("Invalid bundled package tree")
    const files = new Map(manifest.tree.flatMap(node => node.kind === "file" ? [[node.path, readFileSync(join(appResources, node.path))] as const] : []))
    for (const node of manifest.tree) if (node.kind === "file" && (files.get(node.path)!.length !== node.bytes || "sha256:" + sha256Hex(files.get(node.path)!) !== node.digest)) throw Error("Bundled package integrity check failed")
    return { manifest, files }
  }))
}
