"""G11 integration cases. Run the real checker on copies of the repository inputs."""
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from adr import ENTRIES, GUIDES

source = Path(__file__).resolve().parents[1]


def exercise(root):
    def cli(*args, reject=None):
        result = subprocess.run([sys.executable, source / "scripts/adr.py", *args],
                                cwd=root, capture_output=True, text=True)
        if reject is None:
            if result.returncode:
                raise RuntimeError(result.stderr)
        elif result.returncode != 1 or reject not in result.stderr:
            raise RuntimeError(f"expected rejection containing {reject!r}, got {result}")
        return result.stdout

    def mutate(path, edit, reject, *args):
        before = path.read_text()
        after = edit(before)
        if before == after:
            raise RuntimeError(f"fixture no longer matches {path}")
        path.write_text(after)
        try:
            cli(*(args or ["--check"]), reject=reject)
        finally:
            path.write_text(before)

    for folder in ("docs/decisions",):
        shutil.copytree(source / folder, root / folder)
    for spec in [*map(Path, GUIDES), *(p.relative_to(source) for p in (source / "docs/specs").glob("*/spec.md"))]:
        (root / spec).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / spec, root / spec)
    for name in ENTRIES:
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / name, root / name)
    cli("--check")
    native = json.loads(cli("--scope", "native"))
    engine = json.loads(cli("--scope", "engine"))
    union = json.loads(cli("--scope", "native", "--scope", "engine"))
    if union != {**native, **engine} or not (native.keys() - engine.keys() and engine.keys() - native.keys()):
        raise RuntimeError("scoped clauses must form a lossless union")
    cli("--scope", "native", "--scope", "engine", "--require", "ADR-038#deadline")
    cli("--scope", "engine", "--scope", "native", "--require", "ADR-019#global-root", reject="retired")
    for ident in ("ADR-003", "ADR-020", "ADR-031", "ADR-004", "ADR-047", "ADR-019",
                  "ADR-019#global-root", "ADR-038", "ADR-999"):
        cli("--scope", "native", "--require", ident, reject=ident)
    cli("--scope", "native", "--require", "ADR-019#project")
    cli("--scope", "v1", "--require", "ADR-038")
    native = cli("--scope", "native")
    if "ADR-003" in native or "global-root" in native or "ADR-060" not in native:
        raise RuntimeError("invalid native projection")
    for key in ("ADR-033#permissions", "ADR-054#mcp", "ADR-006#ext", "ADR-040#host-code"):
        cli("--scope", "native", "--require", key)
    for key in ("ADR-038#deadline", "ADR-045#injection"):
        cli("--scope", "engine", "--require", key)
    agents = root / "AGENTS.md"
    registry = json.loads((root / "docs/decisions/adr-registry.json").read_text())
    valid = f"[ADR-019#project]({registry['decisions']['ADR-019']['path']})"
    original = agents.read_text()
    work_ref = next(key for key in registry["external"]
                    if key.endswith(":ADR-003"))
    agents.write_text(original + f"\n{valid} {work_ref} ADR-056～058\n")
    cli("--check")
    agents.write_text(original)
    for ref, problem in (("ADR-033～035", "ADR-034"), ("ADR-056、020", "ADR-020"),
                         ("ADR-056/003", "ADR-003"), ("other-repo:ADR-005", "other-repo"),
                         (valid.replace("/ADR-019-", "/ADR-020-"), "ADR-020")):
        mutate(agents, lambda s: s+f"\n{ref}\n", problem)
    mutate(root / "docs/design/README.md", lambda s: s+"\nRequire ADR-020.\n", "ADR-020")
    mutate(root / "docs/runbooks/ci.md", lambda s: s+"\nRequire ADR-004.\n", "ADR-004")
    for ref in ("ADR-036", "ADR-040#all-host-code", "ADR-012", "ADR-014#legacy-bridge"):
        mutate(agents, lambda s: s+f"\nRequire {ref}.\n", ref)
    mutate(root / "docs/specs/opencode-js-runtime-plugins/spec.md",
           lambda s: s.replace("status: approved", "status: draft"), "SPEC-opencode-js-runtime-plugins")
    mutate(agents, lambda s: s+"\nRequire ADR-003.\n", "ADR-003")
    mutate(root / "CLAUDE.md", lambda s: s+"\n必须执行 ADR-028#receipt。\n", "ADR-028#receipt")
    rules = root / "docs/decisions"
    mutate(root / "CLAUDE.md", lambda _: "# No import", "CLAUDE.md")
    mutate(root / "codepuppy-desktop/features/AGENTS.md", lambda s: s+"\nUse ADR-020.\n", "ADR-020")
    mutate(root / "codepuppy-desktop/AGENTS.md", lambda _: "x", "codepuppy-desktop/AGENTS.md")
    mutate(root / "docs/architecture/constraints.md", lambda s: s+"\nUse ADR-020.\n", "ADR-020")
    duplicate = root / ".claude/rules/adrs/ADR-003-old.md"
    duplicate.parent.mkdir(parents=True)
    duplicate.write_text("archived copy")
    cli("--check", reject="ADR-003-old.md")
    duplicate.unlink()
    mutate(rules / "ADR-040-host-code-amendment.md", lambda s: s.replace("status: proposed", "status: accepted"), "ADR-040")
    mutate(root / "GOALS.md", lambda s: s+"\nFollow [old](adrs/ADR-020-frontend-freeze.md).\n", "ADR-020")
    mutate(agents, lambda s: s.replace("scripts/adr.py", "missing"), "AGENTS.md")
    mutate(rules / "DECISIONS.md", lambda s: s.replace("partially_superseded", "accepted"), "DECISIONS.md")
    mutate(root / "docs/decisions/adr-registry.json", lambda _: "{}", "adr-registry.json")
    old = next(rules.glob("ADR-003-*.md"))
    mutate(old, lambda s: s.replace(':"ADR-016"', ':"ADR-003"'), "cycle", "--write")
    mutate(old, lambda s: s.replace(':"ADR-016"', ':"ADR-999"'), "ADR-999", "--write")
    mutate(old, lambda s: s.replace(':"ADR-016"', ':"ADR-031"'), "ADR-031", "--write")
    mutate(old, lambda s: s.replace("status: superseded", "status: accepted"), "ADR-003", "--write")
    mutate(old, lambda s: s.replace('kind: adr', 'kind: adr\npaths: []'), "ADR-003", "--write")
    partial = next(rules.glob("ADR-019-*.md"))
    mutate(partial, lambda s: s.replace('"global-root":', '"project":'), "ADR-019", "--write")
    # A legitimate historical explanation may mention a retired predecessor.
    old.write_text(old.read_text()+"\n历史依据 ADR-003。\n")
    cli("--write")
    cli("--check")
    print("G11 regression cases passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        exercise(Path(directory))
