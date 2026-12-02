import { expect, test } from "bun:test"
import { decodePluginPackageV2 } from "./decoder"
import { pluginTreeDigest } from "./plugin-package"
import { manifest } from "../test/fixture"

// Pure decoder regressions using the existing package fixture and its native TreeNode grammar.
test("copy tree resolves symlink chains, loops and symlink ancestors within the package", () => {
  const value = manifest()
  if (value.materialization !== "copy") throw Error("Expected copy fixture")
  for (const [links, accepted] of [
    [[ ["a", "b"], ["b", "../.."] ], false],
    [[ ["a", "a"] ], false],
    [[ ["a", "b"], ["b", "a"] ], false],
    [[ ["a", "a/child"] ], false],
    [[ ["dir", ".."], ["dir/sub", "x"] ], false],
    [[ ["dir/sub", ".."], ["dir", "."] ], false],
    [[ ["a", "b/../.."], ["b", "."] ], false],
    [[ ["a", "b"], ["b", "safe/file"] ], true],
    [[ ["a", "b/../b/file"], ["b", "safe"] ], true],
    [[ ["a", "safe/../file"] ], true],
  ] as const) {
    const tree = [...value.tree, ...links.map(([path, target]) => ({ kind: "symlink" as const, path, target }))]
    const result = decodePluginPackageV2({ ...value, tree, treeDigest: pluginTreeDigest(tree) })
    expect(result.ok).toBe(accepted)
    if (!accepted && !result.ok) expect(result.errors).toContainEqual({ code: "path-escape", path: "/tree/" + value.tree.length + "/target", detail: "Symlink escapes the package" })
  }
})
