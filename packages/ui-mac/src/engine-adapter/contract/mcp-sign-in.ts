// I-01(INT-mcp-and-plugin-platform):桌面上进行中的 MCP 登录(OAuth)—— Code Puppy 自有的约定,代际无关(规则 2 自声明)。
// v1 的「去授权」是一个长调用(POST /mcp/:name/auth/authenticate);调用进行中,界面经这里看到它、帮用户把浏览器地址栏里的回调
// 地址交回去(浏览器连不到这台电脑时),或者取消。到期由引擎判(尝试的 expires),长调用随之返回。

export type McpSignIn = {
  readonly id: string
  /** MCP 服务器名。 */
  readonly name: string
  /** 在浏览器里打开的授权地址。 */
  readonly url: string
  /** 引擎收不收粘贴的回调地址。 */
  readonly paste: boolean
  /** 这次登录作废的时刻(毫秒时间戳)。 */
  readonly expires: number
}

export interface McpSignIns {
  list(): readonly McpSignIn[]
  subscribe(listener: () => void): () => void
  /** 交回浏览器地址栏里的回调地址;引擎不认时以它给的原因拒绝,登录照旧等着。 */
  complete(id: string, url: string): Promise<void>
  /** 取消这次登录;长调用随即返回失败。 */
  cancel(id: string): void
}
