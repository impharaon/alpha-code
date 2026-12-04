// MediaPlayer(音视频:章节标记、键盘可操作的进度条、对外暴露 seekTo) 与 Timestamp(文字里的 [mm:ss] 跳转点)。
import { createSignal, For, onCleanup, Show } from "solid-js"
import { Icon } from "../icons"
import { clampTime, formatTime } from "./media-time"

export type MediaChapter = { at: number; title: string }
export type MediaController = { seekTo: (seconds: number) => void; play: () => void; pause: () => void }

export function MediaPlayer(props: {
  src: string
  kind: "audio" | "video"
  title: string
  chapters?: ReadonlyArray<MediaChapter>
  /** 拿到控制句柄(时间线里的时间戳经它跳转)。 */
  controller?: (controller: MediaController) => void
}) {
  let media: HTMLMediaElement | undefined
  const [playing, setPlaying] = createSignal(false)
  const [time, setTime] = createSignal(0)
  const [duration, setDuration] = createSignal(0)
  const seekTo = (seconds: number) => {
    if (!media) return
    media.currentTime = clampTime(seconds, media.duration)
    setTime(media.currentTime)
  }
  const controller: MediaController = { seekTo, play: () => void media?.play(), pause: () => media?.pause() }
  const bind = (element: HTMLMediaElement) => {
    media = element
    const sync = () => {
      setTime(element.currentTime)
      setDuration(Number.isFinite(element.duration) ? element.duration : 0)
      setPlaying(!element.paused)
    }
    for (const name of ["timeupdate", "durationchange", "play", "pause", "ended", "loadedmetadata"]) element.addEventListener(name, sync)
    onCleanup(() => {
      for (const name of ["timeupdate", "durationchange", "play", "pause", "ended", "loadedmetadata"]) element.removeEventListener(name, sync)
    })
    props.controller?.(controller)
  }
  const ratio = () => (duration() > 0 ? Math.min(time() / duration(), 1) : 0)
  const seekFromPointer = (event: PointerEvent) => {
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
    if (rect.width > 0) seekTo(((event.clientX - rect.left) / rect.width) * duration())
  }
  const onKey = (event: KeyboardEvent) => {
    const step = event.shiftKey ? 15 : 5
    if (event.key === "ArrowRight") seekTo(time() + step)
    else if (event.key === "ArrowLeft") seekTo(time() - step)
    else if (event.key === "Home") seekTo(0)
    else if (event.key === "End") seekTo(duration())
    else return
    event.preventDefault()
  }
  return (
    <figure class="ui-media" aria-label={props.title}>
      <Show when={props.kind === "video"} fallback={<audio ref={bind} src={props.src} preload="metadata" />}>
        <video ref={bind} src={props.src} preload="metadata" class="ui-media-video" />
      </Show>
      <div class="ui-media-ctl">
        <button type="button" aria-label={playing() ? "暂停" : "播放"} onClick={() => (playing() ? controller.pause() : controller.play())}>
          <Icon name={playing() ? "pause" : "play"} size={16} />
        </button>
        <span>{formatTime(time())}</span>
        <div
          class="track"
          role="slider"
          tabIndex={0}
          aria-label="播放进度"
          aria-valuemin={0}
          aria-valuemax={Math.round(duration())}
          aria-valuenow={Math.round(time())}
          aria-valuetext={`${formatTime(time())} / ${formatTime(duration())}`}
          onPointerDown={seekFromPointer}
          onKeyDown={onKey}
        >
          <i style={{ width: `${ratio() * 100}%` }} />
          <For each={duration() > 0 ? props.chapters ?? [] : []}>{(chapter) => <u style={{ left: `${(chapter.at / duration()) * 100}%` }} />}</For>
          <b style={{ left: `${ratio() * 100}%` }} />
        </div>
        <span>{formatTime(duration())}</span>
      </div>
      <Show when={props.chapters && props.chapters.length > 0}>
        <ol class="ui-media-chapters">
          <For each={props.chapters}>
            {(chapter) => (
              <li>
                <Timestamp seconds={chapter.at} onSeek={seekTo} />
                <span>{chapter.title}</span>
              </li>
            )}
          </For>
        </ol>
      </Show>
    </figure>
  )
}

/** 可点的时间戳:点了跳到对应时刻。 */
export function Timestamp(props: { seconds: number; onSeek: (seconds: number) => void }) {
  return (
    <button type="button" class="ui-ts" aria-label={`跳到 ${formatTime(props.seconds)}`} onClick={() => props.onSeek(props.seconds)}>
      <Icon name="play" size={12} />
      {formatTime(props.seconds)}
    </button>
  )
}
