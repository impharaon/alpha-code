// #1994 design §4.7:原生视图占位的认领随测量走。占位自己的宽高没变、只是被左栏折叠 / 拖宽推着平移时也要 update;
// 零尺寸(隐藏、折叠)先释放,恢复后重新认领;没变就不发。
import { describe, expect, test } from "bun:test"
import { createBoundsTracker, type NativeBounds } from "./native-slot"

function harness(initial: NativeBounds) {
  let bounds = initial
  const calls: string[] = []
  let claims = 0
  const tracker = createBoundsTracker({
    measure: () => bounds,
    claim: (at) => {
      const id = ++claims
      calls.push(`claim#${id} ${at.x},${at.y} ${at.width}x${at.height}`)
      return {
        update: (next) => void calls.push(`update#${id} ${next.x},${next.y} ${next.width}x${next.height}`),
        release: () => void calls.push(`release#${id}`),
      }
    },
  })
  return { tracker, calls, move: (next: Partial<NativeBounds>) => void (bounds = { ...bounds, ...next }) }
}

describe("createBoundsTracker", () => {
  test("左栏折叠把占位往左推(宽高不变)⇒ update 新坐标;没变不发", () => {
    const { tracker, calls, move } = harness({ x: 800, y: 80, width: 480, height: 640 })
    tracker.sync()
    tracker.sync()
    move({ x: 552 })
    tracker.sync()
    expect(calls).toEqual(["claim#1 800,80 480x640", "update#1 552,80 480x640"])
  })

  test("零尺寸先释放,恢复后重新认领;卸载释放", () => {
    const { tracker, calls, move } = harness({ x: 800, y: 80, width: 480, height: 640 })
    tracker.sync()
    move({ width: 0 })
    tracker.sync()
    tracker.sync()
    move({ width: 480, x: 760 })
    tracker.sync()
    tracker.dispose()
    expect(calls).toEqual(["claim#1 800,80 480x640", "release#1", "claim#2 760,80 480x640", "release#2"])
  })

  test("一开始就是零尺寸不认领,等有了尺寸才认领", () => {
    const { tracker, calls, move } = harness({ x: 0, y: 0, width: 0, height: 0 })
    tracker.sync()
    expect(calls).toEqual([])
    move({ x: 800, y: 80, width: 480, height: 640 })
    tracker.sync()
    expect(calls).toEqual(["claim#1 800,80 480x640"])
  })
})
