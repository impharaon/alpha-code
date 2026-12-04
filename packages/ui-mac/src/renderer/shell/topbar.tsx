// 对话模式顶栏右侧:后台活动胶囊位(3C 挂)、「问题 N」入口、会话「⋯」菜单位(#1911 3A;spec 能力保留表「Problems 问题入口」)。
// 没有未恢复问题时「问题」入口不占位;有就列出每条与它现有的处理入口。
import { For, Show, type JSX } from "solid-js"
import { takeProblemAction, unresolvedProblems } from "../codepuppy-ui/problems"
import { Button, Icon, Popover } from "../design-system"

export function ProblemsTrigger() {
  const count = () => unresolvedProblems().length
  return (
    <Show when={count() > 0}>
      <Popover
        label={`${count()} 个未恢复问题`}
        triggerClass="ui-btn ui-btn--ghost ui-btn--sm"
        placement="bottom-end"
        title="未恢复问题"
        trigger={
          <>
            <Icon name="circle-alert" size={14} />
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

export function ChatTopbarRight(props: { activity?: () => JSX.Element; sessionMenu?: () => JSX.Element }) {
  return (
    <>
      {props.activity?.()}
      <ProblemsTrigger />
      {props.sessionMenu?.()}
    </>
  )
}
