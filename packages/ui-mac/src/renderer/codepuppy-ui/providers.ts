// 契约健康(主进程读 Code Puppy 平台契约的结果)的窗口级提供者。命令、页签、服务器身份直接取 stores/。

import type { ContractFailure } from "@codepuppy/contracts-consumer"
import { createComponent, createContext, createSignal, onCleanup, onMount, useContext, type JSX } from "solid-js"

export { useCommand } from "../stores/commands"

const ContractHealthContext = createContext<() => ContractFailure | null>(() => null)

export function ContractHealthProvider(props: { children: JSX.Element }) {
  const [failure, setFailure] = createSignal<ContractFailure | null>(null)
  onMount(() => {
    void window.api.contracts.health().then(setFailure)
    const unsubscribe = window.api.contracts.subscribe(setFailure)
    onCleanup(unsubscribe)
  })
  return createComponent(ContractHealthContext.Provider, { value: failure, get children() { return props.children } })
}

export function useContractHealth() {
  return useContext(ContractHealthContext)
}
