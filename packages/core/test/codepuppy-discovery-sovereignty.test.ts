import path from "path"
import fs from "fs/promises"
import { expect } from "bun:test"
import { Effect, Layer } from "effect"
import { ConfigDiscovery } from "@opencode/core/config/discovery"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { Location } from "@opencode/core/location"
import { AbsolutePath } from "@opencode/core/schema"
import { FSUtil } from "@opencode/util/fs-util"
import { Global } from "@opencode/util/global"
import { location } from "./fixture/location"
import { tmpdir } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"
import { __resetCodePuppyBootstrapForTests, publishCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { hostedConfigDocument } from "./fixture/codepuppy-bootstrap"

const it = testEffect(Layer.empty)

function discoverWith(root: string, directory: string) {
  const globalDir = path.join(root, "global")
  return ConfigDiscovery.discover({ system: false }).pipe(
    Effect.provide(
      Layer.mergeAll(
        AppNodeBuilder.build(FSUtil.node),
        Global.layerWith({ config: globalDir, home: path.join(globalDir, "home") }),
        Layer.succeed(
          Location.Service,
          Location.Service.of(
            location(
              { directory: AbsolutePath.make(directory) },
              { projectDirectory: AbsolutePath.make(directory) },
            ),
          ),
        ),
      ),
    ),
  )
}

it.live("hosted discovery excludes legacy aliases and descendants; a normal host still discovers them", () =>
    Effect.acquireDisposable(Effect.promise(() => tmpdir())).pipe(Effect.flatMap(tmp => Effect.gen(function* () {
      const root = yield* Effect.promise(() => fs.realpath(tmp.path))
      const standalone = path.join(root, "standalone")
      const nested = path.join(standalone, "nested")
      const project = path.join(root, "project")
      yield* Effect.promise(async () => {
        await fs.mkdir(nested, { recursive: true })
        await fs.mkdir(project)
        await fs.writeFile(path.join(nested, "opencode.json"), "{}")
        await fs.symlink(standalone, path.join(project, ".opencode"))
      })
      try {
        __resetCodePuppyBootstrapForTests()
        const ordinary = yield* discoverWith(root, nested)
        expect(ordinary.direct).toContain(AbsolutePath.make(path.join(nested, "opencode.json")))
        publishCodePuppyBootstrap(hostedConfigDocument(root, path.join(root, "global"), standalone))
        const hosted = yield* discoverWith(root, nested)
        expect(hosted.direct).toEqual([])
        expect(hosted.project).toEqual([])
        const alias = yield* discoverWith(root, project)
        expect(alias.project.some(item => item.path === path.join(project, ".opencode"))).toBe(false)
        __resetCodePuppyBootstrapForTests()
        const normalAlias = yield* discoverWith(root, project)
        expect(normalAlias.project.some(item => item.path === path.join(project, ".opencode") && item.present)).toBe(true)
      } finally {
        __resetCodePuppyBootstrapForTests()
      }
    }))),
  )

// #1994 DESIGN-desktop-sole-authority-and-ux §4.1.1: hosted, the engine offers only Code Puppy's own root and an explicit
// file. Known-bad: the upstream walk still lists a project's opencode.json, .opencode, .claude and .agents, and the global
// ~/.claude and ~/.agents.
it.live("hosted discovery offers no upstream system, MDM, project or global compatibility source; a normal host does", () =>
  Effect.acquireDisposable(Effect.promise(() => tmpdir())).pipe(Effect.flatMap(tmp => Effect.gen(function* () {
    const root = yield* Effect.promise(() => fs.realpath(tmp.path))
    const project = path.join(root, "project")
    const home = path.join(root, "global", "home")
    yield* Effect.promise(async () => {
      for (const directory of [".opencode", ".claude", ".agents"]) await fs.mkdir(path.join(project, directory), { recursive: true })
      for (const directory of [".claude", ".agents"]) await fs.mkdir(path.join(home, directory), { recursive: true })
      await fs.writeFile(path.join(project, "opencode.json"), "{}")
    })
    const explicit = path.join(root, "explicit.jsonc")
    const discover = () => ConfigDiscovery.discover({ file: explicit }).pipe(
      Effect.provide(Layer.mergeAll(
        AppNodeBuilder.build(FSUtil.node),
        Global.layerWith({ config: path.join(root, "global"), home }),
        Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(project) }, { projectDirectory: AbsolutePath.make(project) }))),
      )),
    )
    try {
      __resetCodePuppyBootstrapForTests()
      const ordinary = yield* discover()
      expect(ordinary.direct).toContain(AbsolutePath.make(path.join(project, "opencode.json")))
      expect(ordinary.project.map(item => item.path)).toContain(AbsolutePath.make(path.join(project, ".opencode")))
      expect(ordinary.claude).toEqual(expect.arrayContaining([path.join(home, ".claude"), path.join(project, ".claude")]))
      expect(ordinary.agents).toEqual(expect.arrayContaining([path.join(home, ".agents"), path.join(project, ".agents")]))
      expect(ordinary.system).toBeDefined()
      publishCodePuppyBootstrap(hostedConfigDocument(root, path.join(root, "global"), path.join(root, "standalone")))
      const hosted = yield* discover()
      expect(hosted.system).toBeUndefined()
      expect(hosted.preferences).toBeUndefined()
      expect(hosted.direct).toEqual([])
      expect(hosted.project).toEqual([])
      expect(hosted.claude).toEqual([])
      expect(hosted.agents).toEqual([])
      // Code Puppy's own engine root and an explicit file stay.
      expect(hosted.global).toBe(AbsolutePath.make(path.join(root, "global")))
      expect(hosted.explicit).toBe(AbsolutePath.make(explicit))
    } finally {
      __resetCodePuppyBootstrapForTests()
    }
  }))),
)
