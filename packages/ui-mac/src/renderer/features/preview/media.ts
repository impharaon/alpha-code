// 预览里的音视频(spec 体验约定 6、AC-07):按扩展名判断可播放的种类;回答里的 [mm:ss] 经同一个桥跳到
// 当前预览中播放器的那个时刻。没有正在预览的音视频时,跳转不发生(调用方据返回值决定是否提示)。
import type { MediaController } from "../../design-system"

const AUDIO = new Set(["mp3", "m4a", "aac", "wav", "ogg", "oga", "opus", "flac"])
const VIDEO = new Set(["mp4", "m4v", "mov", "webm", "ogv"])
const MIME: Record<string, string> = {
  mp3: "audio/mpeg",
  m4a: "audio/mp4",
  aac: "audio/aac",
  wav: "audio/wav",
  ogg: "audio/ogg",
  oga: "audio/ogg",
  opus: "audio/ogg",
  flac: "audio/flac",
  mp4: "video/mp4",
  m4v: "video/mp4",
  mov: "video/quicktime",
  webm: "video/webm",
  ogv: "video/ogg",
}

export type MediaKind = { kind: "audio" | "video"; mime: string }

export function mediaKindOf(name: string): MediaKind | undefined {
  const extension = /\.([a-z0-9]+)$/i.exec(name)?.[1]?.toLowerCase()
  if (!extension) return undefined
  if (AUDIO.has(extension)) return { kind: "audio", mime: MIME[extension]! }
  if (VIDEO.has(extension)) return { kind: "video", mime: MIME[extension]! }
  return undefined
}

/** 当前预览里的播放器(至多一个,与唯一预览位置一致)。 */
export function createMediaSeekBridge() {
  let active: MediaController | undefined
  return {
    /** 播放器挂载时登记;返回的函数在卸载时调用,只撤销自己。 */
    attach(controller: MediaController) {
      active = controller
      return () => {
        if (active === controller) active = undefined
      }
    },
    /** 跳到某秒并播放;没有可跳的播放器返回 false。 */
    seek(seconds: number) {
      if (!active) return false
      active.seekTo(seconds)
      active.play()
      return true
    },
    get attached() {
      return active !== undefined
    },
  }
}

export type MediaSeekBridge = ReturnType<typeof createMediaSeekBridge>
