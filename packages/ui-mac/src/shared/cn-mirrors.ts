import raw from "../../../ext/host/shared/cn-mirrors.v1.json"

export function loadCnMirrors(value: unknown): Readonly<Record<string, string>> {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("[cn-mirrors] invalid document")
  const doc = value as Record<string, unknown>
  if (doc.schema_version !== 1 || Object.keys(doc).some((key) => key !== "schema_version" && key !== "environment") || !doc.environment || typeof doc.environment !== "object" || Array.isArray(doc.environment)) throw new Error("[cn-mirrors] invalid environment")
  const env = doc.environment as Record<string, unknown>
  const keys = ["UV_DEFAULT_INDEX", "PIP_INDEX_URL", "npm_config_registry"]
  if (Object.keys(env).length !== keys.length || !keys.every((key) => Object.hasOwn(env, key))) throw new Error("[cn-mirrors] unexpected environment key")
  for (const key of keys) {
    const raw = env[key]
    const url = typeof raw === "string" ? URL.parse(raw) : null
    if (!url || url.protocol !== "https:" || url.username || url.password || url.hash || /\s/.test(String(raw))) throw new Error(`[cn-mirrors] ${key} must be an HTTPS URL`)
  }
  return Object.freeze({ ...env }) as Readonly<Record<string, string>>
}

export const CN_MIRROR_ENV = loadCnMirrors(raw)
