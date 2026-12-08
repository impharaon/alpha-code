// 顶栏右侧(#1911 3A;已批样张 frames.js):「问题 N」入口与后台活动胶囊四个模式都在;对话模式另有会话「⋯」菜单位与
// 右栏开关(spec 能力保留表「Problems 问题入口」)。没有未恢复问题时「问题」入口不占位;有就列出每条与它现有的处理入口。
import { For, Show, type JSX } from "solid-js"
import { takeProblemAction, unresolvedProblems } from "../codepuppy-ui/problems"
import { rightPanelOpen, toggleRightPanel } from "../codepuppy-ui/session-workspace/right-panel-state"
import { Button, Icon, IconButton, Popover } from "../design-system"

export function ProblemsTrigger() {
  const count = () => unresolvedProblems().length
  return (
    <Show when={count() > 0}>
      <Popover
        label={`${count()} 个未恢复问题`}
        // #topbar-activity:「问题 N」是一枚警示色徽标(不是普通按钮),一眼看出有事要处理。
        triggerClass="ui-badge warning num ui-problems-trigger"
        placement="bottom-end"
        title="未恢复问题"
        trigger={
          <>
            <Icon name="circle-alert" size={12} />
            <span>{`问题 ${count()}`}</span>
          </>
        }
      >
        <div class="ui-problems-list" data-problems>
          <For each={unresolvedProblems()}>
            {(problem) => (
              <div class="ui-problem-row">
                <div class="grow">
                  <div>{problem.title}</div>
                  <Show when={problem.detail}>
                    <small class="muted">{problem.detail}</small>
                  </Show>
                </div>
                <Show when={problem.action}>
                  {(action) => (
                    <Button size="xs" variant="secondary" onClick={() => takeProblemAction(problem.key)}>
                      {action().label}
                    </Button>
                  )}
                </Show>
              </div>
            )}
          </For>
        </div>
      </Popover>
    </Show>
  )
}

/** 顶栏右侧:问题与后台活动四个模式都在;会话菜单与右栏开关只在对话模式。 */
export function TopbarRight(props: { chat: boolean; activity?: () => JSX.Element; sessionMenu?: () => JSX.Element }) {
  return (
    <>
      <ProblemsTrigger />
      {props.activity?.()}
      <Show when={props.chat}>
        {props.sessionMenu?.()}
        <IconButton
          icon="panel-right"
          label={rightPanelOpen() ? "收起右栏" : "展开右栏"}
          active={rightPanelOpen()}
          aria-expanded={rightPanelOpen()}
          aria-controls="codepuppy-session-rail-host"
          data-codepuppy-right-rail-toggle
          onClick={toggleRightPanel}
        />
      </Show>
    </>
  )
}
