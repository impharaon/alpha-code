#!/usr/bin/env python3
"""G11. Read only the canonical, flat lifecycle fields, never interpret historical prose."""
import argparse
import json
import re
import sys
from pathlib import Path

RULES = Path("docs/decisions")
ENTRIES = ("AGENTS.md", "GOALS.md", "CLAUDE.md", "codepuppy-desktop/AGENTS.md",
           "codepuppy-desktop/apps/desktop/AGENTS.md", "codepuppy-desktop/crates/AGENTS.md",
           "codepuppy-desktop/features/AGENTS.md")
INDEX = RULES / "DECISIONS.md"
REGISTRY = Path("docs/decisions/adr-registry.json")
DEFINITIONS = json.loads(REGISTRY.with_suffix(".schema.json").read_text(encoding="utf-8"))["$defs"]
SCOPES = DEFINITIONS["scope"]["enum"]
STATES = DEFINITIONS["state"]["enum"]
KEY = r"[a-z][a-z0-9-]*"
REF = re.compile(r"(?:(?P<owner>[a-z][a-z0-9-]*):)?ADR-(?P<num>[0-9]+)(?P<key>#" + KEY + r")?", re.I | re.ASCII)
TAIL = re.compile(r"\s*([～~–—、/,，-])\s*([0-9]{3,})(?![0-9])")
CLAUSE_LINK = re.compile(r"\[(ADR-([0-9]+)#" + KEY + r")\]\((?:[./a-z0-9_-]+/)?ADR-\2-[a-z0-9-]+\.md(?:#[^()\s]+)?\)")
LOCAL_GUIDANCE = {
    "codepuppy-desktop/AGENTS.md": ("modules.md", "impact.ts", "native-architecture/check.ts"),
    "codepuppy-desktop/apps/desktop/AGENTS.md": ("bindings", "application", "domain", "runtime"),
    "codepuppy-desktop/features/AGENTS.md": ("ViewProps", "FeatureAction", "view"),
    "codepuppy-desktop/crates/AGENTS.md": ("contract", "consumer"),
}
GUIDES = ("docs/architecture/constraints.md", "docs/architecture/modules.md", "docs/runbooks/upstream-development.md",
          "docs/design/README.md", "docs/design/PAGE-MAP.md", "docs/design/system/contributing.md",
          "docs/design/system/replacing-opencode.md", "docs/runbooks/ci.md")
EXTERNAL = {
    "alpha-work:ADR-001": "https://github.com/impharaon/alpha-work/blob/main/governance/ADR-001-github-delivery-sot.md",
    "alpha-work:ADR-003": "https://github.com/impharaon/alpha-work/blob/main/governance/ADR-003-cross-repository-decision-ownership.md",
}
MOVED = {ident: "alpha-platform:" + ident for ident in ("ADR-010", "ADR-011", "ADR-013")}
BEGIN, END = "<!-- G11 begin -->", "<!-- G11 end -->"


def ensure(condition, message):
    if not condition:
        raise ValueError(message)


def unique(pairs):
    data = dict(pairs)
    ensure(len(data) == len(pairs), "duplicate key")
    return data


def read_record(path):
    text = path.read_text(encoding="utf-8")
    parts = text.split("---\n", 2)
    ensure(len(parts) == 3 and not parts[0] and parts[2].strip(), "missing ADR header or body")
    header = {}
    for line in parts[1].splitlines():
        if line.startswith("  - "):
            ensure(header and next(reversed(header)) == "owners" and not header["owners"], "unexpected list")
            continue
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        match = re.fullmatch(r"([a-z_]+):(?: (.*))?", line)
        ensure(match and match[1] not in header, f"noncanonical or duplicate field: {line}")
        name, value = match.groups()
        ensure(name not in ("supersedes", "superseded_by"), "derive replacements from retired_clauses")
        header[name] = value or ""
    ident, status = header["id"], header["status"]
    ensure(re.fullmatch(r"ADR-\d{3,}", ident) and path.name.startswith(ident+"-"), "id/path mismatch")
    ensure(status in STATES and header["kind"] == "adr" and header["title"] and header["date"], "invalid ADR metadata")
    ensure("paths" not in header and path.parent == RULES and header["summary"], "expected neutral ADR metadata")
    active, retired = [json.loads(header[k], object_pairs_hook=unique)
                       for k in ("active_clauses", "retired_clauses")]
    ensure(isinstance(active, dict) and isinstance(retired, dict), "expected clause maps")
    ensure(not active.keys() & retired.keys(), "overlapping live and retired keys")
    ensure(all(re.fullmatch(KEY, k) for k in [*active, *retired]), "invalid clause key")
    ensure(bool(active) == (status in ("accepted", "partially_superseded")), "wrong active clauses for status")
    if active:
        ensure(bool(retired) == (status == "partially_superseded") and "all" not in retired,
               "partial status needs both clause sets")
    if status == "superseded":
        ensure(retired, "missing successor")
    if status in ("trial", "proposed", "withdrawn", "deprecated"):
        ensure(header.get("review_note", "").strip(), "missing reason or trial boundary")
    for item in active.values():
        ensure(isinstance(item, dict) and set(item) == {"scope", "rule"} and item["scope"] in SCOPES
               and isinstance(item["rule"], str) and item["rule"].strip(), "invalid scope or rule")
    ensure(all(isinstance(v, str) for v in retired.values()), "invalid successor")
    record = dict(status=status, path=str(path), active_clauses=active, retired_clauses=retired)
    if header.get("review_note"):
        note = json.loads(header["review_note"])
        ensure(isinstance(note, str) and note.strip(), "invalid review note")
        record["review_note"] = note
    return ident, record


def records():
    # The signed proposal is supporting evidence, never a second numbered decision.
    amendment = RULES / "ADR-040-host-code-amendment.md"
    fields = amendment.read_text(encoding="utf-8").split("---\n", 2)[1].splitlines()
    ensure({"id: ADR-040-host-code-amendment", "status: proposed", "amends: ADR-040"} <= set(fields),
           f"{amendment}: expected original proposal")
    items = {}
    for path in sorted(RULES.rglob("ADR-*.md")):
        if path == RULES / "ADR-040-host-code-amendment.md":
            continue
        try:
            ident, record = read_record(path)
            ensure(ident not in items and ident not in MOVED, f"duplicate or transferred id {ident}")
            items[ident] = record
        except (ValueError, KeyError, TypeError) as error:
            raise ValueError(f"{path}: {error}") from error
    # Historical records keep their identities, including after retirement.
    missing = {f"ADR-{n:03}" for n in range(1, 64)} - MOVED.keys() - items.keys()
    ensure(not missing, f"missing records {sorted(missing)}")
    done = set()

    def visit(ident, route):
        ensure(ident not in route, f"cycle: {' -> '.join(route + [ident])}")
        if ident in done:
            return
        for target in items[ident]["retired_clauses"].values():
            if re.fullmatch(r"SPEC-[a-z][a-z0-9-]*", target):
                spec = Path("docs/specs") / target[5:] / "spec.md"
                prefix, fields, _ = spec.read_text(encoding="utf-8").split("---\n", 2)
                claims = [line for line in fields.splitlines() if line.startswith(("id:", "status:"))]
                ensure(not prefix and sorted(claims) == [f"id: {target}", "status: approved"],
                       f"{ident}: unapproved or mismatched successor {target}")
                continue
            if target in EXTERNAL:
                continue
            ensure(target in items and items[target]["status"] in ("accepted", "partially_superseded", "superseded"),
                   f"{ident}: unknown or nonbinding successor {target}")
            visit(target, route + [ident])
        done.add(ident)

    for ident in items:
        visit(ident, [])
    return items


def applicable(items, ref, scope):
    ident, _, key = ref.partition("#")
    ensure(ident in items, f"{ref}: unknown decision")
    decisions = items[ident]
    active = decisions["active_clauses"]
    if not key and decisions["status"] != "accepted":
        raise ValueError(f"{ref}: {decisions['status']}, use an active clause or check {INDEX}")
    if key in decisions["retired_clauses"]:
        raise ValueError(f"{ref}: retired, check {decisions['retired_clauses'][key]}")
    scopes = [scope] if isinstance(scope, str) else scope
    matches = {k: v for k, v in active.items() if (not key or k == key)
               and (not scopes or v["scope"] == "shared" or v["scope"] in scopes)}
    ensure(matches, f"{ref}: no active clause for {scope or 'current rules'}")
    return matches


def references(line):
    # A keyed link is a single citation. Unlabelled/mismatched targets still need validation.
    line = CLAUSE_LINK.sub(r"\1", line)
    for match in REF.finditer(line):
        owner, number, clause = match.groups()
        previous = int(number)
        yield owner, "ADR-" + number + (clause or "")
        pos = match.end()
        while tail := TAIL.match(line, pos):
            sep, num = tail.groups()
            last = int(num)
            if sep in "～~–—-":
                ensure(previous < last <= previous + 1000, f"invalid ADR range ending in {num}")
                for n in range(previous + 1, last):
                    yield owner, f"ADR-{n:03}"
            yield owner, "ADR-" + num
            previous, pos = last, tail.end()


def check_refs(items, text, source, scope):
    for n, line in enumerate(text.splitlines(), 1):
        try:
            for owner, ref in references(line):
                if owner and owner not in SCOPES and owner != "alpha-code":
                    ensure(f"{owner}:{ref}" in EXTERNAL, f"unverified external reference {owner}:{ref}")
                    continue
                actual = owner if owner in SCOPES else scope
                applicable(items, ref, actual)
        except ValueError as error:
            raise ValueError(f"{source}:{n}: {error}") from error


def check_inputs(items):
    for ident, decision in items.items():
        for item in decision["active_clauses"].values():
            check_refs(items, item["rule"], ident, item["scope"])
    for folder in (Path(".claude/rules"), Path(".codex")):
        for path in sorted(folder.rglob("*.md")):
            ensure(not path.name.startswith("ADR-") and path.name not in ("DECISIONS.md", "GOALS.md"),
                   f"{path}: duplicate governance source")
            check_refs(items, path.read_text(encoding="utf-8"), path, "native")
    for path in map(Path, (*ENTRIES, *GUIDES)):
        text = path.read_text(encoding="utf-8")
        check_refs(items, text, path, "native")
        if path == Path("AGENTS.md"):
            for token in ("ADR-062", "scripts/adr.py --scope native", "docs/decisions/adr-registry.json", "G11",
                          "codepuppy-desktop/AGENTS.md"):
                ensure(token in text, f"{path}: missing {token}")
        elif path.name == "CLAUDE.md":
            ensure(text.strip() == "@AGENTS.md", f"{path}: import AGENTS.md only")
        else:
            ensure(text.strip(), f"{path}: empty entry")
            for token in LOCAL_GUIDANCE.get(str(path), ()):
                ensure(token in text, f"{path}: missing {token}")


def table(items):
    rows = ["| 决策 | 状态 | 当前适用条款或查阅提示 | 已退出条款 → 接替依据 |", "|---|---|---|---|"]
    for ident, record in items.items():
        path = Path(record["path"]).relative_to(RULES)
        current = [f'{v["scope"]} · `{k}` {v["rule"]}' for k,v in record["active_clauses"].items()]
        retired = [f"{key} → {target}" for key,target in record["retired_clauses"].items()]
        note = " / ".join(current) or record.get("review_note", "仅供追溯")
        rows.append(f'| [{ident}]({path}) | {record["status"]} | {note} | {" / ".join(retired) or "—"} |')
    return "\n".join(rows)


def run():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--scope", choices=SCOPES, action="append")
    parser.add_argument("--require")
    args = parser.parse_args()
    if args.require and not args.scope:
        parser.error("--require needs --scope")
    items = records()
    check_inputs(items)
    original = INDEX.read_text(encoding="utf-8")
    ensure(original.count(BEGIN) == original.count(END) == 1 and original.index(BEGIN) < original.index(END),
           f"{INDEX}: missing generated range")
    prefix, suffix = original.split(BEGIN)[0], original.split(END)[1]
    check_refs(items, prefix, INDEX, "native")
    ensure(not suffix.strip(), f"{INDEX}: unexpected text after generated table")
    generated = prefix + BEGIN + "\n" + table(items) + "\n" + END + suffix
    registry = json.dumps(dict(version=1, external=EXTERNAL, transferred=MOVED, decisions=items),
                          ensure_ascii=False, indent=2) + "\n"
    for path, expected in [(INDEX, generated), (REGISTRY, registry)]:
        if args.write:
            path.write_text(expected, encoding="utf-8")
        else:
            ensure(path.read_text(encoding="utf-8") == expected, f"{path}: drift, run python3 scripts/adr.py --write")
    if args.scope:
        if args.require:
            result = applicable(items, args.require, args.scope)
        else:
            result = {f"{i}#{k}": v["rule"] for i, d in items.items() for k, v in d["active_clauses"].items()
                      if v["scope"] == "shared" or v["scope"] in args.scope}
        print(json.dumps(result, ensure_ascii=False, indent=2))
    else:
        print(f"G11: {len(items)} ADRs, {sum(len(i['active_clauses']) for i in items.values())} active clauses")


if __name__ == "__main__":
    try:
        run()
    except (ValueError, KeyError, OSError, TypeError) as error:
        sys.exit(f"G11: {error}")
