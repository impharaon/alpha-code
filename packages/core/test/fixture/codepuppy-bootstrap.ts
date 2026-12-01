import { CODEPUPPY_BOOTSTRAP_VERSION } from "@opencode/util/codepuppy-bootstrap"
// north-star:codepuppy-owned
import { parseCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"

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
