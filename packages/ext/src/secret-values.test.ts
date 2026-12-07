import { expect, test } from "bun:test"
import { parseEnv } from "node:util"
import { credentialExtraction, credentialValues, documentValues, envAssignments } from "./secret-values"
import { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"

// Fixture source/version/hash: fixtures/secret-files/provenance.json. All CLI writers used isolated paths.
const fixture = (name: string) => Bun.file(new URL(`./fixtures/secret-files/${name}`, import.meta.url))
const file = (
  profile: ProtectedFiles.CredentialProfile,
  format: ProtectedFiles.ProtectedFormat,
): ProtectedFiles.ProtectedFile => ({ rule: "fixture", path: "/fixture/sample", profile, format, view: "notice" })
const strings = (values: readonly Uint8Array[]) => values.map((value) => Buffer.from(value).toString())

test("published profiles collect credential values", async () => {
  const samples = [
    ["aws-credentials.ini", "aws", "ini", "fixture-secret-key"],
    ["npm.ini", "npm", "assignments", "fixture-npm-token"],
    ["kube.yaml", "kube", "assignments", "fixture-kube-token"],
    ["git-credentials.txt", "git-credentials", "credential-url", "fixture-git-password"],
  ] as const
  for (const [name, profile, format, expected] of samples) {
    const values = strings(credentialValues(file(profile, format), await fixture(name).bytes()))
    expect(values.includes(expected), name).toBe(true)
    expect(values).not.toContain("json")
    expect(values).not.toContain("us-east-1")
  }
  expect(credentialValues(file("aws", "ini"), await fixture("aws-config.ini").bytes())).toEqual([])
  for (const [name, profile, key] of [
    ["gcp.json", "gcp-adc", "refresh_token"],
    ["azure-entry.json", "azure", "secret"],
  ] as const) {
    const document = await fixture(name).json()
    expect(
      strings(credentialValues(file(profile, "json"), await fixture(name).bytes())).includes(document[key]),
      name,
    ).toBe(true)
    expect(strings(documentValues(profile, document))).not.toContain(document.client_id)
  }
  const docker = await fixture("docker.json").json()
  const auth = Object.values(docker.auths)[0] as { auth: string }
  expect(
    strings(credentialValues(file("docker", "json"), await fixture("docker.json").bytes())).includes(auth.auth),
  ).toBe(true)
  const key = await fixture("private-key.txt").bytes()
  expect(credentialValues(file("private-key", "opaque"), key).some((value) => Buffer.from(value).equals(key))).toBe(
    true,
  )
  expect(credentialValues(file("encrypted-store", "opaque"), key).length).toBe(1)
  expect(credentialValues(file("netrc", "netrc"), await fixture("netrc.txt").bytes()).length).toBeGreaterThan(0)
  expect(credentialValues(file("pypi", "ini"), await fixture("pypi.ini").bytes()).length).toBeGreaterThan(0)
  expect(
    credentialValues(file("credential-document", "assignments"), await fixture("credentials.toml").bytes()).length,
  ).toBeGreaterThan(0)
  const gcp = await fixture("gcp.json").json()
  expect(strings(documentValues("credential-document", gcp)).includes(gcp.client_secret)).toBe(true)
})

test("env records preserve every assignment occurrence", async () => {
  const text = await fixture("node-env.txt").text()
  const records = envAssignments(text)
  expect(Object.fromEntries(records.map((row) => [row.name, row.value]))).toEqual(parseEnv(text))
  const original = records[0]
  const first = text.slice(original.start, original.end)
  const second = first.slice(0, original.valueStart - original.start) + '"another-fixture-value"'
  const repeated = envAssignments(`${first}\n${second}\n`)
  expect(repeated.map((row) => row.occurrence)).toEqual([1, 2])
  expect(repeated[0].value === repeated[1].value).toBe(false)
  expect(repeated.map((row) => `${first}\n${second}\n`.slice(row.valueStart, row.valueEnd))).toEqual([
    text.slice(original.valueStart, original.valueEnd),
    '"another-fixture-value"',
  ])
})

test("env files collect only credential-named values", () => {
  // Node dotenv assignment grammar (node-env.txt); fixture values only.
  const env: ProtectedFiles.ProtectedFile = { rule: "env", path: "/fixture/.env", profile: "env", format: "env", view: "variables" }
  const source = "DB_HOST=db\nAPI_KEY=fixture-api-key\nPORT=3000\nPASSWORD=1234\nexport authToken='fixture-auth'\nREGION=us-east-1\n"
  expect(strings(credentialValues(env, Buffer.from(source)))).toEqual(["fixture-api-key", "1234", "fixture-auth"])
})

test("embedded URL passwords are credential fields in every format", () => {
  // Node dotenv assignment grammar and static YAML mapping syntax; fixture values only.
  const env: ProtectedFiles.ProtectedFile = { rule: "env", path: "/fixture/.env", profile: "env", format: "env", view: "variables" }
  const rows = [
    ["DATABASE_URL=postgres://app:fixture-db-pass@db:5432/x", ["fixture-db-pass"]],
    ["REDIS_URL='redis://:fixture-redis-pass@cache:6379/0'", ["fixture-redis-pass"]],
    // Multi-host URLs (MongoDB replica set, libpq) and several URLs in one value.
    ["MONGO_URL=mongodb://app:fixture-mongo-pass@h1:27017,h2:27017/db?replicaSet=rs0", ["fixture-mongo-pass"]],
    ["PG_HOSTS=postgresql://app:fixture-pq-pass@h1:5432,h2:5432/db", ["fixture-pq-pass"]],
    ["BOTH=postgres://a:fixture-p1@h1/x,postgres://b:fixture-p2@h2/y", ["fixture-p1", "fixture-p2"]],
    ["AT_SIGN=postgres://app:fixture-p@ss@db/x", ["fixture-p@ss"]],
    // The URL shape without an extractable password hides the whole value.
    ["EMPTY_URL=postgres://app:@db/x", ["postgres://app:@db/x"]],
    // Invalid UTF-8 percent escapes keep the written form instead of failing every refresh.
    ["ENCODED=postgres://app:fixture%9Apass@db/x", ["fixture%9Apass"]],
    // Credential-keyed segments inside a value: ADO/ODBC strings and query parameters.
    ["CONN=Server=db;Database=app;User Id=svc;Password=fixture-ado-pass;", ["fixture-ado-pass"]],
    ["ODBC=Driver={SQL};Pwd={fixture-odbc;pass};", ["fixture-odbc;pass"]],
    ["API=https://api.example.com/v1?user=svc&password=fixture-query-pass&pwd=fixture-pwd#top", ["fixture-query-pass", "fixture-pwd"]],
    ["SITE_URL=https://example.com/path?page=2", []],
    ["DB_HOST=db", []],
  ] as const
  for (const [line, expected] of rows) expect(strings(credentialValues(env, Buffer.from(`${line}\n`))), line).toEqual([...expected])
  const document = "database:\n  url: postgres://svc:fixture-yaml-pass@db/app\n  host: db\n"
  expect(strings(credentialValues(file("credential-document", "assignments"), Buffer.from(document)))).toEqual(["fixture-yaml-pass"])
})

test("structured parse failures never become opaque values", async () => {
  const text = await fixture("gcp.json").text()
  expect(() => credentialValues(file("gcp-adc", "json"), Buffer.from(text.slice(0, -3)))).toThrow()
})

test("AWS EKS exec args and YAML aliases retain credential classification", async () => {
  // Official aws eks update-kubeconfig golden output; provenance.json pins its original bytes.
  expect(credentialValues(file("kube", "assignments"), await fixture("kube-eks.yaml").bytes())).toEqual([])
  // YAML 1.2 anchors/aliases/flow sequence and YAML merge-key examples, with fixture-only values.
  const document = `defaults: &default
  token: fixture-aliased-token
ordinary: &region us-east-1
users:
- name: fixture
  user:
    <<: *default
    exec:
      args: [--region, *region, eks]
    extras:
    - --region
    - *region
`
  const values = strings(credentialValues(file("kube", "assignments"), Buffer.from(document)))
  expect(values).toContain("fixture-aliased-token")
  expect(values).not.toContain("us-east-1")
  expect(values).not.toContain("--region")
})

// #1994 (DESIGN-desktop-sole-authority-and-ux §4.4.2 point 4): one odd line never ends collection of the whole file. Red
// today: `new URL` throws on a comment line, netrc throws on `port`, INI throws on a bare flag, staticDocument throws on a
// tagged anchor — and each throw used to hide every later output in the session.
test("#1994 tolerant parsing: comments, non-secret tokens and bare flags keep the file's secrets", () => {
  const gitCredentials = [
    "# work account",
    "",
    "https://fixture-user:fixture-git-secret-1@github.com",
    "not a url, but password=fixture-git-secret-2",
  ].join("\n")
  const git = strings(credentialValues(file("git-credentials", "credential-url"), Buffer.from(gitCredentials)))
  expect(git).toEqual(expect.arrayContaining(["fixture-git-secret-1", "fixture-git-secret-2"]))

  const netrc = "machine example.com port 443 protocol https login fixture-login password fixture-netrc-secret force yes\n"
  expect(strings(credentialValues(file("netrc", "netrc"), Buffer.from(netrc)))).toEqual(["fixture-netrc-secret"])

  const npmrc = ["//registry.npmjs.org/:_authToken=fixture-npm-secret", "always-auth", "// a comment with no assignment", "; ini comment", "save-exact=true"].join("\n")
  expect(strings(credentialValues(file("npm", "assignments"), Buffer.from(npmrc)))).toEqual(["fixture-npm-secret"])
})

test("#1994 a YAML document the static reader cannot parse falls back to a complete token-superset scan", () => {
  const kube = `apiVersion: v1
users:
- name: fixture
  user: &creds !!map
    token: fixture-kube-secret-token
    client-key-data: "fixture-quoted-key-data-123"
- name: other
  user: *creds
clusters:
- cluster:
    certificate-authority-data: |
      Zml4dHVyZS1tdWx0aS1saW5lLWNlcnQtb25l
      Zml4dHVyZS1tdWx0aS1saW5lLWNlcnQtdHdv
`
  const extraction = credentialExtraction(file("kube", "assignments"), Buffer.from(kube))
  expect(extraction.kind).toBe("fallback")
  expect(extraction.kind === "fallback" && extraction.coverage).toBe("complete")
  const values = strings(extraction.values)
  expect(values).toEqual(expect.arrayContaining(["fixture-kube-secret-token", "fixture-quoted-key-data-123", "Zml4dHVyZS1tdWx0aS1saW5lLWNlcnQtb25l", "Zml4dHVyZS1tdWx0aS1saW5lLWNlcnQtdHdv"]))
  // Short, public and structural words are never masking units: they would garble every output.
  for (const word of ["v1", "fixture", "other", "true", "|"]) expect(values).not.toContain(word)
  // A document the static reader understands is still read exactly, with no superset.
  const plain = credentialExtraction(file("kube", "assignments"), Buffer.from("users:\n- name: fixture\n  user:\n    token: fixture-plain-token\n"))
  expect(plain).toEqual({ kind: "complete", values: [Buffer.from("fixture-plain-token")] })
})

// #1994 R1: the superset scan claims complete coverage, so it reads what YAML/TOML can say without a nested block. Red
// before R1: an aliased short credential and every flow-collection value were missed.
test("#1994 R1 the superset scan resolves aliases under the key that uses them and reads flow collections", () => {
  const extract = (document: string) => {
    const extraction = credentialExtraction(file("kube", "assignments"), Buffer.from(document))
    expect(extraction.kind).toBe("fallback")
    expect(extraction.kind === "fallback" && extraction.coverage).toBe("complete")
    return strings(extraction.values)
  }
  // An anchored short scalar used under a credential key, and a short anchored scalar not used anywhere.
  const aliased = extract("shared: &cred !!str s3cr3t\nunused: &spare !!str x7k2q\nusers:\n- name: fixture\n  user:\n    token: *cred\n")
  expect(aliased).toEqual(expect.arrayContaining(["s3cr3t", "x7k2q"]))
  // Flow mappings and sequences, nested and multi-line, each value under its own key; a credential key has no threshold.
  const flow = extract(
    [
      "users: !!seq",
      "- name: fixture",
      "  user: {token: audit-long-secret-value, short_api_key: abc123, note: tiny}",
      "  tokens: [s3cr3t-a, long-token-value]",
      "  nested: {auth: {password: pw9x, mode: plain}, list: [{secret: q1w2}]}",
      "  multi: {",
      "    refresh_token: 'rt-7y',",
      "    url: https://example.com:8443/path",
      "  }",
      "  aliased: {token: *inner}",
      "  anchored: {value: &inner zz9}",
    ].join("\n"),
  )
  expect(flow).toEqual(expect.arrayContaining(["audit-long-secret-value", "abc123", "s3cr3t-a", "long-token-value", "pw9x", "q1w2", "rt-7y", "zz9"]))
  // The written collection is not a unit, and short public or structural words stay out.
  for (const word of ["{token: audit-long-secret-value, short_api_key: abc123, note: tiny}", "tiny", "plain", "fixture", "token"]) expect(flow).not.toContain(word)
  // A malformed flow collection keeps the line read as written.
  expect(extract("broken: !!str x\nuser: {token: never-closed-secret-value\n")).toEqual(expect.arrayContaining(["{token: never-closed-secret-value"]))
})

// #1994 integration audit: YAML 1.2 is a JSON superset and TOML inline tables need no space around `=`, and a quoted
// scalar is decoded before it is used. Red before the fix: a quoted key with no space after `:` and a TOML `=` with no
// space dropped the value; an anchored quoted scalar was stored undecoded (or cut at a `#` inside its quotes), so the
// alias masked only the written form.
const superset = (document: string) => {
  const extraction = credentialExtraction(file("kube", "assignments"), Buffer.from(document))
  expect(extraction.kind).toBe("fallback")
  expect(extraction.kind === "fallback" && extraction.coverage).toBe("complete")
  return strings(extraction.values)
}

test("#1994 the superset scan reads a quoted key with no space after `:` and a TOML key with no space around `=`", () => {
  const values = superset(
    ["broken: !!str x", `user: !!map {"token":"abc123","api_key":'xy#z'}`, `toml: {token="abc124"}`, `"token":"abc125"`, `inline: {"password":*shortpw}`, "pw: &shortpw p4w"].join("\n"),
  )
  expect(values).toEqual(expect.arrayContaining(["abc123", "xy#z", "abc124", "abc125", "p4w"]))
  // A plain flow item that only looks like `key=value` is still kept whole.
  expect(superset("broken: !!str x\ncerts: [Zm9vYmFyYmF6==]\n")).toContain("Zm9vYmFyYmF6==")
})

test("#1994 the superset scan decodes an anchored quoted scalar (YAML escapes, `#` inside quotes) before its alias masks it", () => {
  const values = superset(
    [
      `shared: &cred !!str "s3cr\\u0033t"`,
      `other: &hex !!str "k\\x33y"`,
      `hash: &h !!str "p@ss #1" # a comment`,
      `wide: &wide !!str "w\\U00000033d"`,
      `single: &single !!str 'it''s'`,
      `flow: !!map {token: "f\\x34g"}`,
      "users:",
      "- name: fixture",
      "  user:",
      "    token: *cred",
      "    password: *hex",
      "    secret: *h",
      "    api_key: *wide",
    ].join("\n"),
  )
  expect(values).toEqual(expect.arrayContaining(["s3cr3t", "k3y", "p@ss #1", "w3d", "it's", "f4g"]))
  expect(values).not.toContain('"p@ss')
})

test("#1994 a private key that is not UTF-8 is kept as its raw bytes", () => {
  const raw = Buffer.from([0x30, 0x82, 0x04, 0xa4, 0xff, 0xfe, 0x00, 0x01, 0x80])
  expect(credentialValues(file("private-key", "opaque"), raw)).toEqual([raw])
  const pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nfixturePemLineOne\nfixturePemLineTwo\n-----END OPENSSH PRIVATE KEY-----\n"
  expect(strings(credentialValues(file("private-key", "opaque"), Buffer.from(pem)))).toEqual([pem, "fixturePemLineOne", "fixturePemLineTwo"])
})
