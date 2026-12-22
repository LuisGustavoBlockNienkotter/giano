"""Versions and new releases (GIANO-19): src/giano/release.py and `giano versao`."""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
from typer.testing import CliRunner

from giano import release
from giano.cli import app

ROOT = Path(__file__).resolve().parents[1]

FILES = {
    "desktop/src-tauri/tauri.conf.json": '{\n  "productName": "Giano",\n  "version": "0.1.0",\n'
    '  "identifier": "app.giano.desktop",\n  "plugins": {"x": {"version": "9.9.9"}}\n}\n',
    "desktop/package.json": '{\n  "name": "giano-desktop",\n  "version": "0.1.0",\n'
    '  "devDependencies": {"vite": "^6"}\n}\n',
    "desktop/package-lock.json": '{\n  "name": "giano-desktop",\n  "version": "0.1.0",\n'
    '  "packages": {\n    "": {\n      "name": "giano-desktop",\n      "version": "0.1.0"\n    },\n'
    '    "node_modules/vite": {\n      "version": "6.0.0"\n    }\n  }\n}\n',
    "desktop/Cargo.toml": '[workspace]\nmembers = ["a"]\n\n[workspace.package]\nversion = "0.1.0"\n'
    'edition = "2021"\n\n[workspace.dependencies]\nserde = { version = "1" }\n',
    "desktop/Cargo.lock": 'version = 4\n\n[[package]]\nname = "giano-core"\nversion = "0.1.0"\n\n'
    '[[package]]\nname = "giano-desktop"\nversion = "0.1.0"\n\n[[package]]\nname = "vswhom"\n'
    'version = "0.1.0"\n',
    "pyproject.toml": '[project]\nname = "giano"\nversion = "0.1.0"\n\n[tool.x]\nversion = "5"\n',
    "uv.lock": 'version = 1\n\n[[package]]\nname = "giano"\nversion = "0.1.0"\nsource = { editable = "." }\n',
}


def git(cwd: Path, *args: str) -> str:
    out = subprocess.run(
        ["git", "-C", str(cwd), "-c", "user.name=Teste", "-c", "user.email=t@example.com",
         "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", *args],
        capture_output=True, text=True, encoding="utf-8",
    )
    assert out.returncode == 0, f"git {args}: {out.stderr}"
    return out.stdout.strip()


@pytest.fixture
def repo(tmp_path):
    """A clone of a bare `origin`, on main, with the version files at 0.1.0."""
    origin = tmp_path / "origin.git"
    git(tmp_path, "init", "--bare", "-b", "main", str(origin))
    work = tmp_path / "work"
    git(tmp_path, "clone", str(origin), str(work))
    git(work, "checkout", "-B", "main")
    for path, text in FILES.items():
        (work / path).parent.mkdir(parents=True, exist_ok=True)
        (work / path).write_text(text, encoding="utf-8", newline="\n")
    for key, value in [("user.name", "Teste"), ("user.email", "t@example.com"),
                       ("commit.gpgsign", "false"), ("tag.gpgsign", "false")]:
        git(work, "config", key, value)
    git(work, "add", ".")
    git(work, "commit", "-m", "Início")
    git(work, "push", "-u", "origin", "main")
    return work


def test_the_real_repository_has_one_version():
    version = release.current_version(ROOT)
    assert release.check_tag(ROOT, f"v{version}") == version
    with pytest.raises(release.ReleaseError, match="não bate"):
        release.check_tag(ROOT, "v999.0.0")
    with pytest.raises(release.ReleaseError, match="não é de versão"):
        release.check_tag(ROOT, "desktop-2026-12-18-abc1234")


def test_bump():
    assert release.bump("0.1.9", "correcao") == "0.1.10"
    assert release.bump("0.1.9", "melhoria") == "0.2.0"
    assert release.bump("0.1.9", "grande") == "1.0.0"
    assert release.bump("1.2.3", "minor") == "1.3.0"
    with pytest.raises(release.ReleaseError):
        release.bump("1.2", "patch")


def test_set_version_touches_only_the_app(repo):
    assert release.set_version(repo, "0.2.0")
    assert release.current_version(repo) == "0.2.0"
    conf = (repo / "desktop/src-tauri/tauri.conf.json").read_text(encoding="utf-8")
    assert '"version": "9.9.9"' in conf
    lock = (repo / "desktop/Cargo.lock").read_text(encoding="utf-8")
    assert 'name = "vswhom"\nversion = "0.1.0"' in lock
    assert '"version": "6.0.0"' in (repo / "desktop/package-lock.json").read_text(encoding="utf-8")
    assert 'version = "5"' in (repo / "pyproject.toml").read_text(encoding="utf-8")
    assert 'serde = { version = "1" }' in (repo / "desktop/Cargo.toml").read_text(encoding="utf-8")


def test_different_versions_are_refused(repo):
    path = repo / "pyproject.toml"
    path.write_text(path.read_text(encoding="utf-8").replace('"0.1.0"', '"0.1.1"'), encoding="utf-8")
    with pytest.raises(release.ReleaseError, match="versões diferentes"):
        release.current_version(repo)


def test_release_commits_tags_and_pushes(repo):
    (repo / "a.txt").write_text("x", encoding="utf-8")
    git(repo, "add", "a.txt")
    git(repo, "commit", "-m", "Recurso novo")
    git(repo, "push")
    p = release.plan(repo)
    assert p.problems == [] and p.current == "0.1.0" and p.last_tag is None
    assert [c.split(" ", 1)[1] for c in p.commits] == ["Recurso novo", "Início"]

    r = release.release(repo, p.next("melhoria"))
    assert (r.version, r.tag) == ("0.2.0", "v0.2.0")
    assert git(repo, "log", "-1", "--format=%s") == "Versão 0.2.0"
    assert git(repo, "ls-remote", "--tags", "origin", "v0.2.0")
    assert git(repo, "rev-parse", "origin/main") == git(repo, "rev-parse", "HEAD")

    p = release.plan(repo)
    assert p.last_tag == "v0.2.0" and p.commits == []
    with pytest.raises(release.ReleaseError, match="maior"):
        release.release(repo, "0.1.5")


def test_release_is_refused_when_the_repository_is_not_ready(repo):
    (repo / "pyproject.toml").write_text(FILES["pyproject.toml"] + "# x\n", encoding="utf-8")
    assert any("não commitadas" in m for m in release.plan(repo).problems)
    git(repo, "checkout", "--", "pyproject.toml")

    git(repo, "checkout", "-b", "outra")
    assert any("branch atual é outra" in m for m in release.plan(repo).problems)
    git(repo, "checkout", "main")

    (repo / "b.txt").write_text("y", encoding="utf-8")
    git(repo, "add", "b.txt")
    git(repo, "commit", "-m", "Local")
    problems = release.plan(repo).problems
    assert any("push antes" in m for m in problems)
    with pytest.raises(release.ReleaseError, match="push antes"):
        release.release(repo, "0.2.0")
    assert release.current_version(repo) == "0.1.0"


def test_existing_tag_is_refused(repo):
    git(repo, "tag", "v0.2.0")
    with pytest.raises(release.ReleaseError, match="já existe"):
        release.release(repo, "0.2.0")
    assert release.current_version(repo) == "0.1.0"


def test_failed_push_undoes_commit_and_tag(repo, tmp_path):
    head = git(repo, "rev-parse", "HEAD")
    # A hook that refuses every push (like a protected main).
    hooks = tmp_path / "origin.git" / "hooks"
    (hooks / "pre-receive").write_text("#!/bin/sh\necho protegida >&2\nexit 1\n", encoding="utf-8")
    (hooks / "pre-receive").chmod(0o755)
    with pytest.raises(release.ReleaseError, match="desfeitos"):
        release.release(repo, "0.1.1")
    assert git(repo, "rev-parse", "HEAD") == head
    assert git(repo, "tag", "-l") == ""
    assert release.current_version(repo) == "0.1.0"


def test_cli_versao(repo):
    runner = CliRunner()
    res = runner.invoke(app, ["versao", "ver", "--repo", str(repo)])
    assert res.exit_code == 0, res.output
    assert "Versão atual: 0.1.0" in res.output

    res = runner.invoke(app, ["versao", "conferir", "v0.1.0", "--repo", str(repo)])
    assert res.exit_code == 0, res.output

    res = runner.invoke(app, ["versao", "nova", "correcao", "--repo", str(repo)], input="n\n")
    assert res.exit_code == 1
    assert release.current_version(repo) == "0.1.0"

    res = runner.invoke(app, ["versao", "nova", "correcao", "--sim", "--repo", str(repo)])
    assert res.exit_code == 0, res.output
    assert "Versão 0.1.1 gerada" in res.output
    assert git(repo, "ls-remote", "--tags", "origin", "v0.1.1")


def test_back_to_main_and_pull(repo, tmp_path):
    """GIANO-33: from another branch and behind origin/main, with a clean tree."""
    other = tmp_path / "other"
    git(tmp_path, "clone", str(tmp_path / "origin.git"), str(other))
    (other / "c.txt").write_text("z", encoding="utf-8")
    git(other, "add", "c.txt")
    git(other, "commit", "-m", "De outro computador")
    git(other, "push")
    git(repo, "checkout", "-b", "giano-1-x")
    p = release.plan(repo)
    assert any("branch atual é giano-1-x" in m for m in p.problems) and p.can_go_to_main

    (repo / "pyproject.toml").write_text(FILES["pyproject.toml"] + "# x\n", encoding="utf-8")
    assert not release.plan(repo, fetch=False).can_go_to_main
    with pytest.raises(release.ReleaseError, match="não commitadas"):
        release.to_main(repo)
    assert git(repo, "rev-parse", "--abbrev-ref", "HEAD") == "giano-1-x"
    git(repo, "checkout", "--", "pyproject.toml")

    runner = CliRunner()
    res = runner.invoke(app, ["versao", "nova", "correcao", "--sim", "--repo", str(repo)])
    assert res.exit_code != 0 and "--voltar-main" in res.output
    res = runner.invoke(app, ["versao", "nova", "correcao", "--sim", "--voltar-main", "--repo", str(repo)])
    assert res.exit_code == 0, res.output
    assert git(repo, "rev-parse", "--abbrev-ref", "HEAD") == "main"
    assert git(repo, "log", "-1", "--format=%s") == "Versão 0.1.1"
    assert git(repo, "log", "-1", "--format=%s", "HEAD~1") == "De outro computador"


def test_cli_versao_outside_the_giano(tmp_path):
    res = CliRunner().invoke(app, ["versao", "ver", "--repo", str(tmp_path)])
    assert res.exit_code == 1
