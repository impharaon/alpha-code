// 设置页的真浏览器版式场景(#2000)。`?scene=primitives`:设计系统的设置原语(分组卡、留白正文、按钮忙碌、
// 只画进度条的额度表、禁用原因、选择框)按生产组件与生产 CSS 摆在一张设置页宽度里,供 settings-surfaces.browser.test.ts 量布局。
import { render } from "solid-js/web"
import "../src/renderer/design-system/components.css"
import { Button, QuotaMeter, Select, SettingGroup, SettingRow, disabledReason } from "../src/renderer/design-system"

const params = new URLSearchParams(location.search)
const scene = params.get("scene") ?? "primitives"

function Primitives() {
  return (
    <div class="ui-root a-ui" style={{ width: "640px", padding: "24px" }} data-scene="primitives">
      <SettingGroup title="第一节">
        <SettingRow title="一行" control={<Button size="sm">按钮</Button>} />
      </SettingGroup>
      <SettingGroup title="第二节" body="padded">
        <div data-padded-child>表单与图表放在留白正文里</div>
      </SettingGroup>
      <SettingGroup>
        <SettingRow title="接续卡" control={<span />} />
      </SettingGroup>
      <SettingGroup title="忙碌按钮">
        <SettingRow
          title="三种按钮"
          control={
            <>
              <Button variant="primary" size="sm" loading data-busy="primary">
                保存
              </Button>
              <Button variant="secondary" size="sm" loading data-busy="secondary">
                安装
              </Button>
              <Button variant="ghost" size="sm" loading data-busy="ghost">
                打开设置
              </Button>
            </>
          }
        />
        <SettingRow
          title="下载进度"
          description={<QuotaMeter variant="track" label="下载进度" used={86} total={212} />}
          control={<Button size="sm" disabledReason={disabledReason("先登录")} data-locked>
            充值
          </Button>}
        />
        {/* 选择框在表单里常被拉宽(两栏表单的整列);撑宽它,量文字靠哪边。 */}
        <style>{"[data-select-host] .ui-select { width: 100%; }"}</style>
        <SettingRow
          title="选择框"
          control={
            <div style={{ width: "220px" }} data-select-host>
              <Select label="选择" hideLabel value="a" options={[{ value: "a", label: "启用" }, { value: "b", label: "跟随整类(当前:询问)" }]} onChange={() => {}} />
            </div>
          }
        />
      </SettingGroup>
    </div>
  )
}

render(() => (scene === "primitives" ? <Primitives /> : <div />), document.getElementById("root")!)
;(window as unknown as { __harnessReady: boolean }).__harnessReady = true
