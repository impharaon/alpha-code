import { CODEPUPPY_BOOTSTRAP_VERSION } from "@opencode/util/codepuppy-bootstrap"
// north-star:codepuppy-owned
import { afterAll, beforeAll } from "bun:test"
import os from "node:os"
import { __resetCodePuppyBootstrapForTests, parseCodePuppyBootstrap, publishCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"

/** Minimal document, validated by the real contract; callers supply only their isolated directories. */
export function hostedConfigDocument(root: string, config = root, standalone = root) {
  return parseCodePuppyBootstrap({
    v: CODEPUPPY_BOOTSTRAP_VERSION,
    purpose: "interactive",
    paths: { userData: root, globalRoot: root, initialDirectory: root, database: ":memory:", engineConfigDirectory: config, standaloneConfigDirectory: standalone,
      engineStorage: { dataHome: root, cacheHome: root, stateHome: root, data: root, cache: root, state: root, database: ":memory:", config }, officeMcpManifest: `${root}/tools.json` },
    platform: { credentialRef: `{file:${root}/credential}` }, engine: { modelsFetch: false, filewatcher: false }, webSearch: { killSwitch: false }, skills: { factoryDirs: [] }, policy: {}, permission: {}, network: {},
    switches: { modelsDisabled: false, identityDisabled: false, behaviorDisabled: false, promptRebrandDisabled: false, automationDisabled: false, readonlyDisabled: false, ecosystemInherit: false, extVerbose: false },
  })
}

/** Runs the calling file's tests in a hosted engine, as production does: Code Puppy's own rules apply, not upstream's defaults. */
export function hostedEngine() {
  beforeAll(() => {
    __resetCodePuppyBootstrapForTests()
    publishCodePuppyBootstrap(hostedConfigDocument(os.tmpdir()))
  })
  afterAll(__resetCodePuppyBootstrapForTests)
}
