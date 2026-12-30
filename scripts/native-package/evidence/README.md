# 原生验收证据

G12 通过只证明采集与误判反例成立。项目要求来自原生升级的完成判定。协调仓生成的 requirements.json 绑定证明表，执行时显式提供文件，无需将私有协调仓复制到本仓、CI 或客户端。另备一份从构建清单和设备独立核对的目标文件：revision、platform、environment、candidate（包 SHA-256，非包可为 null）与 inputs（依赖、配置及样本指纹）。单条要求只描述一次连续执行。测试程序输出的 Execution 见 journal.ts；缺少关键观察记录为部分或待证，不能从进程退出推断 asserted。

`bun scripts/native-package/evidence/collect.ts --requirements "$REQ" --target "$TARGET" --run "$RUN" --out "$OUT"`

应从受控运行器取得 RUN，保留原始观察，在候选摘要或版本、平台、运行号、要求标识下独占写入。每项列出实际与预期值、断言是否执行和状态。遇到跳过、失败或异常，收集器保存能取得的诊断并返回非零。复验换运行号并关联原证据。摘要不包含凭据或本机路径。`governance acceptance validate --requirements "$REQ" --target "$TARGET" --receipt "$BUNDLE" --requirement "$ID"` 只检查指定范围，不能据此宣称其他入口通过。正式结论还需要独立验收人核对来源、真实入口、完整覆盖和反例。

候选包批量运行按 runs/运行号 分离，保留每次 journey 的独立日志和已产出的报告。失败中止时以该次日志和失败状态为准，尚未启动的步骤按零秒记录。最后一次只有在整批步骤成功时才可用于既有记录输出。程序输出的检测成功不自动变成产品验收。仅编译、缺屏幕或测试设备时沿用项目待证规则，分别记录各平台。

G12 可在干净的本机检出中执行 `bun scripts/native-architecture/g12.ts --requirements FILE --target TARGET --out DIR`。核对当前平台和 HEAD 后，只记录实际运行过的静态反例，目录应在仓库外。用 `governance acceptance validate --requirements FILE --target TARGET --requirement AC-15.g12 --receipt BUNDLE --github` 核对该项。省略单项筛选时其余适用要求仍会显示缺证。

只跑点名的权限场景用 `bun scripts/native-package/verify-permissions.ts --bundle APP --evidence DIR --scene NAME`，`--scene` 可重复，程序里没有的名字直接拒绝。一次运行留一份 `permission-scenes.json`：候选包身份（平台、源码提交、包摘要）、测试程序摘要、退出码、外层与内层汇总、场景数到的事实，另有标准输出和标准错误两份原文及摘要。`notInExpectations` 列出 `permission-expectations.json` 还没有登记的场景，验收表里的条目不能引用它们。场景会再启动一次自己的程序，原文里就有套在里面的一次运行：最外层必须恰好一次、有头有尾、与点名和退出码相符，里面的每一次也必须跑完并全部通过，两者分开写。不论套在第几层，每次运行都按自己的逐条结果核对：开始时说几条就要有几条结果，并与自己的汇总一致。一条事实只算一次，只认条目自己的场景。

`--replay DIR` 按留存的原文、退出码和事实重新判定，不启动任何程序，在旁边另写 `permission-scenes.replay-N.json` 并列出所读文件的摘要，旧文件不改不删。它先核对两份原文的摘要、记录里的 `bound`（候选包、测试程序、场景、事实、判定文件和原文摘要合成的一个摘要）和现在的判定文件，同时给出 `--bundle APP` 时还要与这个包一致。对不上判为 invalid；缺少源码提交、包摘要、测试程序摘要、原文或 `bound` 时写明缺什么，判为 partial。两者都不算通过。

对旧权限回执运行 `bun scripts/native-package/evidence/diagnose.ts --permissions FILE`，逐项统计之外单列整次运行异常。对单次测试程序的原始输出用 `--log LOG --tests EXPECTED_JSON --exit CODE`，从独立计划提供预期测试名数组及进程实际退出码。仅供诊断，缺项或无效时返回非零；即使执行无异常，也须另查身份、子分支和实际断言。
