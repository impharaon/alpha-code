// features/session-dock 唯一公开入口:输入框上方的停靠区(子助手、连接器提问、审批、排队输入,AC-14)。
export { SessionDock, approvalTitle, type ConsentRequest, type SessionDockProps, type SubagentCard } from "./session-dock"
export { applyInboxEvent, createInboxQueue, inboxApiOf, inboxEventOf, type InboxApi, type InboxDelivery, type InboxEvent, type InboxQueue, type QueuedItem } from "./inbox-queue"
export { acceptReply, elicitationSchema, externalFields } from "./elicitation"
