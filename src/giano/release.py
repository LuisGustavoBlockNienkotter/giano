"""Versions of the Giano and new releases (GIANO-19).

A GitHub release is made only when a version tag (`vX.Y.Z`) is pushed
(`.github/workflows/release.yml`). "Gerar nova versão" (desktop, `release.rs`, same rules) and
`giano versao nova` (CLI) write the new version in every file that has it, commit
"Versão X.Y.Z", create the tag and push `main` and the tag together (`git push --atomic`).

Standard library only: the release workflow runs it as a script, before any dependency is
installed (`python -I src/giano/release.py conferir v0.2.0`).
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

BRANCH = "main"
REMOTE = "origin"
TAG_RE = re.compile(r"^v(\d+)\.(\d+)\.(\d+)$")
VERSION_RE = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)$")

# Kinds of version (pt-BR names used by the CLI and the desktop dialog).
BUMPS = {"correcao": "patch", "melhoria": "minor", "grande": "major"}

# Every file that holds the version of the app: (path, kind, argument).
#   json  = the first N `"version": "..."` of the file
#   toml  = `version = "..."` of a [section]
#   lock  = `version` of the [[package]] entries with these names
VERSION_FILES: list[tuple[str, str, object]] = [
    ("desktop/src-tauri/tauri.conf.json", "json", 1),
    ("desktop/package.json", "json", 1),
    ("desktop/package-lock.json", "json", 2),
    ("desktop/Cargo.toml", "toml", "workspace.package"),
    ("desktop/Cargo.lock", "lock", ("giano-core", "giano-desktop")),
    ("pyproject.toml", "toml", "project"),
    ("uv.lock", "lock", ("giano",)),
]


class ReleaseError(Exception):
    """A refused operation; the message (pt-BR) is shown as is."""


# ---------------------------------------------------------------------------
# Versions
# ---------------------------------------------------------------------------


def parse_version(text: str) -> tuple[int, int, int]:
    m = VERSION_RE.match(text.strip())
    if not m:
        raise ReleaseError(f"Versão inválida: {text!r} (use X.Y.Z, ex.: 0.2.0).")
    return int(m[1]), int(m[2]), int(m[3])


def format_version(v: tuple[int, int, int]) -> str:
    return f"{v[0]}.{v[1]}.{v[2]}"


def bump(version: str, kind: str) -> str:
    """The next version: `correcao`/`patch`, `melhoria`/`minor` or `grande`/`major`."""
    major, minor, patch = parse_version(version)
    kind = BUMPS.get(kind, kind)
    if kind == "patch":
        return f"{major}.{minor}.{patch + 1}"
    if kind == "minor":
        return f"{major}.{minor + 1}.0"
    if kind == "major":
        return f"{major + 1}.0.0"
    raise ReleaseError(f"Tipo de versão desconhecido: {kind!r} (correcao, melhoria ou grande).")


def _spans(text: str, kind: str, arg: object) -> list[tuple[int, int]]:
    """Where the version strings are in a file (start, end of the value)."""
    if kind == "json":
        found = list(re.finditer(r'"version"\s*:\s*"([^"]*)"', text))[: int(arg)]  # type: ignore[arg-type]
        return [m.span(1) for m in found]
    if kind == "toml":
        header = re.search(rf"(?m)^\[{re.escape(str(arg))}\][ \t]*\r?$", text)
        if not header:
            return []
        end = re.compile(r"(?m)^\[").search(text, header.end())
        stop = end.start() if end else len(text)
        m = re.compile(r'(?m)^version\s*=\s*"([^"]*)"').search(text, header.end(), stop)
        return [m.span(1)] if m else []
    spans = []
    for name in arg:  # type: ignore[union-attr]
        m = re.search(
            rf'(?m)^\[\[package\]\]\r?\nname = "{re.escape(name)}"\r?\nversion = "([^"]*)"', text
        )
        if m:
            spans.append(m.span(1))
    return spans


def _expected(kind: str, arg: object) -> int:
    return int(arg) if kind == "json" else 1 if kind == "toml" else len(arg)  # type: ignore[arg-type]


def read_versions(repo: Path) -> dict[str, list[str]]:
    """The versions written in each file (a missing file or entry is an error)."""
    out: dict[str, list[str]] = {}
    for path, kind, arg in VERSION_FILES:
        file = repo / path
        if not file.is_file():
            raise ReleaseError(f"Arquivo de versão não encontrado: {path}.")
        text = file.read_text(encoding="utf-8")
        spans = _spans(text, kind, arg)
        if len(spans) != _expected(kind, arg):
            raise ReleaseError(f"Versão não encontrada em {path}.")
        out[path] = [text[a:b] for a, b in spans]
    return out


def current_version(repo: Path) -> str:
    """The version of the app; refused when the files disagree."""
    versions = read_versions(repo)
    found = {v for vs in versions.values() for v in vs}
    if len(found) != 1:
        detail = "; ".join(f"{p}: {', '.join(vs)}" for p, vs in versions.items())
        raise ReleaseError(f"Os arquivos têm versões diferentes ({detail}).")
    version = found.pop()
    parse_version(version)
    return version


def set_version(repo: Path, version: str) -> list[str]:
    """Write `version` in every version file; returns the paths."""
    parse_version(version)
    read_versions(repo)  # every file is there before writing any
    for path, kind, arg in VERSION_FILES:
        file = repo / path
        raw = file.read_bytes().decode("utf-8")
        for a, b in reversed(_spans(raw, kind, arg)):
            raw = raw[:a] + version + raw[b:]
        file.write_bytes(raw.encode("utf-8"))
    return [p for p, _, _ in VERSION_FILES]


def check_tag(repo: Path, tag: str) -> str:
    """The release workflow: the pushed tag must be `v` + the version of every file."""
    if not TAG_RE.match(tag):
        raise ReleaseError(f"A tag {tag!r} não é de versão (vX.Y.Z).")
    version = current_version(repo)
    if tag != f"v{version}":
        raise ReleaseError(f"A tag {tag} não bate com a versão dos arquivos ({version}).")
    return version


# ---------------------------------------------------------------------------
# git
# ---------------------------------------------------------------------------


def _git(repo: Path, *args: str, check: bool = True, timeout: int = 300) -> subprocess.CompletedProcess:
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo), "-c", "core.quotepath=off", *args],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
            env={**os.environ, "GIT_TERMINAL_PROMPT": "0"},
        )
    except FileNotFoundError:
        raise ReleaseError("O git não foi encontrado neste computador.") from None
    if check and proc.returncode != 0:
        msg = (proc.stderr.strip() or proc.stdout.strip()).splitlines()[:6]
        raise ReleaseError(f"git {' '.join(args)}: " + "\n".join(msg))
    return proc


def is_giano_source(repo: Path) -> bool:
    conf = repo / "desktop" / "src-tauri" / "tauri.conf.json"
    try:
        return '"app.giano.desktop"' in conf.read_text(encoding="utf-8")
    except OSError:
        return False


def last_tag(repo: Path) -> str | None:
    """The highest `vX.Y.Z` tag of the repository."""
    out = _git(repo, "tag", "-l", "v*", "--sort=-v:refname").stdout
    return next((t.strip() for t in out.splitlines() if TAG_RE.match(t.strip())), None)


def tag_exists(repo: Path, tag: str, remote: bool = True) -> bool:
    if _git(repo, "rev-parse", "-q", "--verify", f"refs/tags/{tag}", check=False).returncode == 0:
        return True
    if remote:
        out = _git(repo, "ls-remote", "--tags", REMOTE, f"refs/tags/{tag}", timeout=120).stdout
        return bool(out.strip())
    return False


@dataclass
class Plan:
    """What `giano versao nova` and the desktop dialog show before releasing."""

    current: str
    last_tag: str | None
    commits: list[str]  # "abc1234 Assunto", newest first
    branch: str
    dirty: int
    ahead: int
    behind: int
    problems: list[str] = field(default_factory=list)

    def next(self, kind: str) -> str:
        return bump(self.current, kind)

    @property
    def can_go_to_main(self) -> bool:
        """Going back to `main` and pulling fixes it (GIANO-33): another branch or behind
        `origin/main`, with no local changes."""
        return self.dirty == 0 and (self.branch != BRANCH or self.behind > 0)


def to_main(repo: Path) -> Plan:
    """`git checkout main` + `git pull --ff-only` (GIANO-33), then the plan again. Refused with
    local changes (they would go along to `main` or block the checkout)."""
    dirty = len(_git(repo, "status", "--porcelain").stdout.splitlines())
    if dirty:
        raise ReleaseError(
            f"Há {dirty} arquivo(s) com alterações não commitadas: faça o commit (ou descarte-as) "
            f"antes de voltar para a {BRANCH}."
        )
    if _git(repo, "rev-parse", "--abbrev-ref", "HEAD").stdout.strip() != BRANCH:
        _git(repo, "checkout", BRANCH)
    _git(repo, "pull", "--ff-only", timeout=600)
    return plan(repo)


def plan(repo: Path, fetch: bool = True) -> Plan:
    """The state of the repository for a new version (`problems` = what blocks it)."""
    if not is_giano_source(repo):
        raise ReleaseError(f"{repo} não é o repositório do Giano.")
    if fetch:
        _git(repo, "fetch", REMOTE, "--tags", timeout=300)
    current = current_version(repo)
    branch = _git(repo, "rev-parse", "--abbrev-ref", "HEAD").stdout.strip()
    dirty = len(_git(repo, "status", "--porcelain").stdout.splitlines())
    counts = _git(repo, "rev-list", "--left-right", "--count", f"HEAD...{REMOTE}/{BRANCH}", check=False)
    ahead, behind = (int(x) for x in counts.stdout.split()) if counts.returncode == 0 else (0, 0)
    tag = last_tag(repo)
    log = _git(repo, "log", "--format=%h %s", "--max-count=200", f"{tag}..HEAD" if tag else "HEAD").stdout
    problems = []
    if branch != BRANCH:
        problems.append(f"A branch atual é {branch}: a versão é gerada na {BRANCH}.")
    if dirty:
        problems.append(f"Há {dirty} arquivo(s) com alterações não commitadas.")
    if behind:
        problems.append(f"A {BRANCH} está {behind} commit(s) atrás de {REMOTE}/{BRANCH}: faça o pull antes.")
    if ahead:
        problems.append(f"A {BRANCH} tem {ahead} commit(s) que não estão em {REMOTE}/{BRANCH}: faça o push antes.")
    return Plan(current, tag, [line for line in log.splitlines() if line.strip()], branch, dirty, ahead, behind, problems)


@dataclass
class Release:
    version: str
    tag: str
    commit: str


def release(repo: Path, version: str, progress=lambda _msg: None) -> Release:
    """Commit "Versão X.Y.Z", tag `vX.Y.Z` and push both (atomic). On a failed push the
    local commit and tag are undone."""
    version = format_version(parse_version(version))
    p = plan(repo)
    if p.problems:
        raise ReleaseError("\n".join(p.problems))
    if parse_version(version) <= parse_version(p.current):
        raise ReleaseError(f"A versão nova ({version}) tem de ser maior que a atual ({p.current}).")
    tag = f"v{version}"
    if tag_exists(repo, tag):
        raise ReleaseError(f"A tag {tag} já existe.")
    head = _git(repo, "rev-parse", "HEAD").stdout.strip()
    progress(f"Atualizando a versão para {version}…")
    files = set_version(repo, version)
    try:
        _git(repo, "add", "--", *files)
        _git(repo, "commit", "-m", f"Versão {version}")
        _git(repo, "tag", "-a", tag, "-m", f"Giano {version}")
        progress(f"Enviando a {BRANCH} e a tag {tag}…")
        _git(repo, "push", "--atomic", REMOTE, BRANCH, tag, timeout=600)
    except ReleaseError as exc:
        _git(repo, "tag", "-d", tag, check=False)
        _git(repo, "reset", "--hard", head, check=False)
        raise ReleaseError(f"A versão não foi gerada (o commit e a tag locais foram desfeitos):\n{exc}") from None
    commit = _git(repo, "rev-parse", "--short=7", "HEAD").stdout.strip()
    return Release(version, tag, commit)


def main(argv: list[str]) -> int:
    """`python -I src/giano/release.py conferir vX.Y.Z` (release workflow) or `atual`."""
    repo = Path(__file__).resolve().parents[2]
    try:
        if len(argv) == 2 and argv[0] == "conferir":
            print(f"Versão {check_tag(repo, argv[1])} confere com a tag {argv[1]}.")
            return 0
        if argv == ["atual"]:
            print(current_version(repo))
            return 0
    except ReleaseError as exc:
        print(f"Erro: {exc}", file=sys.stderr)
        return 1
    print("Uso: release.py conferir vX.Y.Z | atual", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
