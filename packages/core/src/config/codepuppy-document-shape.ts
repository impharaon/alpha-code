// north-star:codepuppy-owned
export type EngineDocumentCheck =
  | { status: "loaded"; ignored: string[] }
  | { status: "rejected"; reason: "malformed" | "not-an-object" | "normalize-rejected" | "schema-rejected" }

export type NormalizeEngineConfigDocument = (text: string) => { check: EngineDocumentCheck; encoded?: Record<string, unknown> }
