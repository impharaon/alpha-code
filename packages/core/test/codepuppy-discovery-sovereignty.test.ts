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
