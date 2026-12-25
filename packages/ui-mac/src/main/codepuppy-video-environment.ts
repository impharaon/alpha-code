import type { EnginePurpose } from "../../../ext/host/shared/host-code"
import type { CodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import type { ManagedPinnedFilesResult } from "@opencode/util/codepuppy-connector-launch"
import type { PinnedFileId } from "@opencode/util/codepuppy-pinned-files"
import { codecExecutable, codecRecipeId } from "../../../ext/resources/video-mcp/assets"
import { VIDEO_DECLARATION_ID } from "../../../ext/host/shared/video-service"
const environments = new Map<EnginePurpose, { root: string | undefined; ffprobe: ((signal: AbortSignal) => Promise<string | undefined>) | undefined }>()
/**
 * Consume only the same-generation host bootstrap; never derive the launcher's cache layout here. `prepare` is this
 * generation's launcher authority preparing a video recipe entry; without launchers there is no prepared codec.
 */
export function publishVideoEnvironment(bootstrap: CodePuppyBootstrap, prepare?: (id: PinnedFileId, signal: AbortSignal) => Promise<ManagedPinnedFilesResult>) {
  // The parser already proved the map's keys and absolute values; a build without the video entry has no root.
  const root = bootstrap.launchers?.firstPartyCacheRoots[VIDEO_DECLARATION_ID]
  const platform = bootstrap.launchers?.platform
  const id = platform && codecRecipeId(platform)
  const ffprobe = prepare && platform && id
    ? async (signal: AbortSignal) => {
        const prepared = await prepare(id as PinnedFileId, signal)
        return prepared.ok ? codecExecutable(prepared.files[0]!.path, "ffprobe", platform) : undefined
      }
    : undefined
  environments.set(bootstrap.purpose, { root, ffprobe })
}
export const videoCacheRoot = (purpose: EnginePurpose = "interactive") => environments.get(purpose)?.root
export const videoFfprobe = (purpose: EnginePurpose = "interactive") => environments.get(purpose)?.ffprobe
