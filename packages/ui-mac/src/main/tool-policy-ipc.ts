// REQ-131 / #1130 —— Settings「工具」节的 IPC 面(main 侧)。
// 与 settings-ipc.ts 同一形态:renderer 只拿闭集结果码(shared/tool-policy-wire.ts),引擎地址与
// Basic 凭据留在 main。输入形状不在这里二次校验 —— 记录 / selector 由引擎按 wire schema 拒(400 ⇒
// invalid-record),那是同一份判据;main 只挡「没有 directory」这一条,因为没有实例就没有分区。
//
// #1994:同四条通道还承载能力规则(文件夹 / 命令 / 能力类的「始终允许」,DESIGN §4.5.1)—— preload 原样转发,按输入形状分流;
// 规则文件由 main 独写,账户分区与 sidecar 启动文档同一个函数算。
import { app, ipcMain } from "electron"
import type { ToolPolicyApi } from "../../../ext/host/shared/tool-policy-wire"
import { installationMachineId } from "./artifact-service"
import { ANONYMOUS_POLICY_ACCOUNT, capabilityRulesFile, createCapabilityPolicyStore, declaredAddonRule, policyAccountPartition } from "../../../ext/host/main/capability-policy-store"
import { codepuppyGlobalRoot } from "../../../ext/host/main/engine-config-truth"
import { declaredAddonCommands } from "../../../ext/host/shared/extension-runtime-snapshot"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { getAuthIdentityTag } from "./codepuppy-auth"
import { createToolPolicyClient, type ToolPolicyServerInfo } from "./tool-policy-client"

export function registerToolPolicyIpcHandlers(deps: { awaitServer: () => Promise<ToolPolicyServerInfo> }) {
  const capabilities = createCapabilityPolicyStore({
    file: capabilityRulesFile(app.getPath("userData")),
    account: () => policyAccountPartition(getAuthIdentityTag(), installationMachineId()) ?? ANONYMOUS_POLICY_ACCOUNT,
    exact: (rule) => declaredAddonRule(declaredAddonCommands(readRuntimeSnapshot(codepuppyGlobalRoot())))(rule),
  })
  const client = createToolPolicyClient({ ...deps, capabilities })
  ipcMain.handle("tool-policy-inventory", (_event, input: Parameters<ToolPolicyApi["inventory"]>[0]) => client.inventory(input))
  ipcMain.handle("tool-policy-set-record", (_event, input: Parameters<ToolPolicyApi["setRecord"]>[0]) => client.setRecord(input))
  ipcMain.handle("tool-policy-remove-record", (_event, input: Parameters<ToolPolicyApi["removeRecord"]>[0]) => client.removeRecord(input))
  ipcMain.handle("tool-policy-reset", (_event, input: Parameters<ToolPolicyApi["reset"]>[0]) => client.reset(input))
}
