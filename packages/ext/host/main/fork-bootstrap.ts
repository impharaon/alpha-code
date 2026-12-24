import type { EnginePurpose } from "../shared/host-code"
import { tryCodePuppyBootstrap, type CodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"

// `#1889` §4.4 item 4: one bootstrap document per generation. The sidecar reads the copy it published; main (which never
// publishes into its own process) reads the very document it handed that purpose's fork, recorded beside the fork build.
const forks = new Map<EnginePurpose, CodePuppyBootstrap>()

/** server.ts, right after building a fork's bootstrap: later projections of that purpose read its launchers and resources. */
export function recordForkBootstrap(bootstrap: CodePuppyBootstrap) {
  forks.set(bootstrap.purpose, bootstrap)
}

/** This generation's bootstrap: the published one inside the sidecar, the recorded fork's in main, else none. */
export function generationBootstrap(purpose: EnginePurpose = "interactive"): CodePuppyBootstrap | undefined {
  return tryCodePuppyBootstrap() ?? forks.get(purpose)
}

/** Tests only. */
export function __resetForkBootstrapsForTests() {
  forks.clear()
}
