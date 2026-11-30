// north-star:codepuppy-owned
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"

/** Only a document accepted by this bundle enables the desktop's configuration isolation. */
export function codepuppyIsolation() {
  return tryCodePuppyBootstrap()?.paths
}
