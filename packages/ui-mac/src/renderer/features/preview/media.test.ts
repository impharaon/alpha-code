// 预览里的音视频:按扩展名判定种类;回答里的 [mm:ss] 只跳当前挂着的播放器。
import { describe, expect, test } from "bun:test"
import { createMediaSeekBridge, mediaKindOf } from "./media"

describe("mediaKindOf", () => {
  test("音频、视频各自识别;其他不是", () => {
    expect(mediaKindOf("会议录音.M4A")).toEqual({ kind: "audio", mime: "audio/mp4" })
    expect(mediaKindOf("demo.webm")).toEqual({ kind: "video", mime: "video/webm" })
    expect(mediaKindOf("报告.pdf")).toBeUndefined()
    expect(mediaKindOf("没有扩展名")).toBeUndefined()
  })
})

describe("createMediaSeekBridge", () => {
  test("跳到所选时刻并播放;没有播放器时不跳;卸载只撤销自己", () => {
    const bridge = createMediaSeekBridge()
    expect(bridge.seek(30)).toBe(false)
    const calls: string[] = []
    const first = { seekTo: (s: number) => calls.push(`seek:${s}`), play: () => calls.push("play"), pause: () => {} }
    const second = { seekTo: (s: number) => calls.push(`second:${s}`), play: () => {}, pause: () => {} }
    const detachFirst = bridge.attach(first)
    expect(bridge.seek(192)).toBe(true)
    expect(calls).toEqual(["seek:192", "play"])
    bridge.attach(second)
    detachFirst()
    expect(bridge.attached).toBe(true)
    bridge.seek(5)
    expect(calls.at(-1)).toBe("second:5")
  })
})
