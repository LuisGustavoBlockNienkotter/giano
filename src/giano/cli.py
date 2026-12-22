"""Command line interface (Typer). Without a subcommand, opens the TUI."""

from __future__ import annotations

import locale
import sqlite3
import subprocess
import sys
from dataclasses import replace
from pathlib import Path
from typing import Annotated, Optional

import typer
from rich.console import Console
from rich.markdown import Markdown
from rich.markup import escape
from rich.table import Table
from rich.text import Text

from giano import config as cfg
from giano.config import DbTarget, normalize_turso_url, resolve_db_target
from giano.domain import (
    GROUP_COLORS,
    GroupSummary,
    ItemGroup,
    auto_archive_label,
    ItemData,
    ItemPr,
    ItemStatus,
    ItemType,
    ItemView,
    Priority,
    ValidationError,
    parse_choice,
    parse_item_keys,
    pr_label,
    pr_summary,
)
from giano.services import Giano
from giano.services import clipboard
from giano.services.formatting import diff_markdown, item_preview
from giano.services.exports import format_date
from giano.services.notes import parse_date

app = typer.Typer(
    help="Giano — gerenciador de melhorias de sistemas. Sem subcomando, abre a interface (TUI).",
    no_args_is_help=False,
    add_completion=False,
    rich_markup_mode="rich",
)
export_app = typer.Typer(help="Exporta a lista de um projeto (Claude ou HTML).", no_args_is_help=True)
app.add_typer(export_app, name="export")
item_app = typer.Typer(
    help="Cria, mostra, edita e arquiva itens (sem abrir a interface).", no_args_is_help=True
)
app.add_typer(item_app, name="item")
turso_app = typer.Typer(
    help="Banco no Turso: use as mesmas listas em vários computadores.", no_args_is_help=True
)
app.add_typer(turso_app, name="turso")

console = Console()
err = Console(stderr=True)


def _open(target=None) -> Giano:
    """Open a database, turning connection problems into a readable error."""
    try:
        g = Giano.open(target)
        g.items.source = "cli"  # item_events.source of the changes made here (GIANO-23)
        return g
    except (sqlite3.Error, RuntimeError, OSError) as exc:
        where = getattr(target, "location", None) or target or "o banco de dados"
        _fail(f"Não foi possível abrir {where}: {exc}")
        raise  # unreachable: _fail exits


def _giano(ctx: typer.Context) -> Giano:
    obj = ctx.find_root().obj
    if obj.get("giano") is None:
        if obj.get("db") is not None:
            obj["giano"] = _open(obj["db"])
        else:
            obj["giano"] = _open(resolve_db_target())
    return obj["giano"]


def _fail(message: str) -> None:
    err.print(f"[bold red]Erro:[/] {escape(message)}")
    raise typer.Exit(1)


@app.callback(invoke_without_command=True)
def root(
    ctx: typer.Context,
    db: Annotated[
        Optional[Path],
        typer.Option(
            "--db",
            help="Arquivo SQLite local a usar (ignora o Turso). Padrão: GIANO_DB, o Turso "
            "configurado (giano turso configurar) ou a pasta de dados do usuário.",
        ),
    ] = None,
) -> None:
    ctx.obj = {"db": db, "giano": None}
    if ctx.invoked_subcommand is None:
        from giano.tui.app import GianoApp

        GianoApp(_giano(ctx)).run()


@app.command()
def nota(
    ctx: typer.Context,
    nome: Annotated[str, typer.Argument(help="Nome da anotação (ex.: nome da reunião).")],
    projeto: Annotated[Optional[str], typer.Option("--projeto", "-p", help="Sigla do projeto.")] = None,
    data: Annotated[Optional[str], typer.Option("--data", "-d", help="Data AAAA-MM-DD (padrão: hoje).")] = None,
    texto: Annotated[
        Optional[str], typer.Option("--texto", "-t", help="Corpo da anotação; não abre o editor.")
    ] = None,
    sem_editor: Annotated[
        bool, typer.Option("--sem-editor", help="Apenas cria a anotação, sem abrir o editor.")
    ] = False,
) -> None:
    """Cria uma anotação rápida e abre o editor (com salvamento automático)."""
    g = _giano(ctx)
    try:
        project_id = g.projects.require(projeto).id if projeto else None
        body = texto or ""
        if texto is None and not sys.stdin.isatty():
            body = sys.stdin.read()
            sem_editor = True
        note = g.notes.create(nome, project_id, body, parse_date(data) if data else None)
    except ValidationError as exc:
        _fail(str(exc))
        return
    if texto is not None or sem_editor:
        console.print(f"Anotação [bold]{escape(note.name)}[/] criada ({note.note_date}).")
        return
    from giano.tui.app import GianoApp

    GianoApp(g, quick_note_id=note.id).run()
    console.print(f"Anotação [bold]{escape(note.name)}[/] salva.")


@export_app.command("claude")
def export_claude(
    ctx: typer.Context,
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    desde: Annotated[
        Optional[str], typer.Option("--desde", help="Somente anotações a partir desta data (AAAA-MM-DD).")
    ] = None,
    todas: Annotated[bool, typer.Option("--todas", help="Inclui todas as anotações, não só as pendentes.")] = False,
    sem_projeto: Annotated[
        bool, typer.Option("--sem-projeto", help="Inclui também anotações sem projeto.")
    ] = False,
    saida: Annotated[Optional[Path], typer.Option("--saida", "-o", help="Arquivo ou pasta de saída.")] = None,
    copiar: Annotated[
        bool, typer.Option("--copiar/--sem-copiar", help="Copia o conteúdo para a área de transferência.")
    ] = True,
    grupo: Annotated[
        Optional[str],
        typer.Option("--grupo", "-g", help="Só os itens deste grupo (G1, 1 ou o nome), na ordem do grupo."),
    ] = None,
) -> None:
    """Gera um .md para analisar as anotações com o Claude e copia para a área de transferência."""
    g = _giano(ctx)
    try:
        group_id = g.groups.find(g.projects.require(projeto).id, grupo).id if grupo else None
        result = g.exports.export_claude(
            projeto, desde, todas, sem_projeto, saida, group_id=group_id
        )
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(result.summary, markup=False)
    if copiar:
        if clipboard.copy(result.content):
            console.print("Conteúdo copiado para a área de transferência.")
        else:
            err.print("[yellow]Não foi possível copiar para a área de transferência.[/]")


@export_app.command("html")
def export_html(
    ctx: typer.Context,
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    rev: Annotated[Optional[int], typer.Option("--rev", "-r", help="Revisão (padrão: a última).")] = None,
    saida: Annotated[Optional[Path], typer.Option("--saida", "-o", help="Pasta de saída.")] = None,
    alteracoes: Annotated[
        bool, typer.Option("--alteracoes/--sem-alteracoes", help="Inclui a seção 'Alterações nesta revisão'.")
    ] = True,
    comparar_com: Annotated[
        Optional[int],
        typer.Option("--comparar-com", help="Revisão base da seção de alterações (padrão: a anterior)."),
    ] = None,
    itens: Annotated[
        Optional[str],
        typer.Option(
            "--itens", "-i",
            help="Itens a incluir, ex.: 1,3-5 ou 33.1 para um adendo (padrão: todos).",
        ),
    ] = None,
    grupo: Annotated[
        Optional[str],
        typer.Option("--grupo", "-g", help="Só os itens deste grupo (G1, 1 ou o nome; em vez de --itens)."),
    ] = None,
    em_desenvolvimento: Annotated[
        bool,
        typer.Option(
            "--em-desenvolvimento",
            help="Marca os itens exportados como 'Em desenvolvimento' (exceto concluídos e "
            "descartados; só na última revisão).",
        ),
    ] = False,
    data_controle: Annotated[
        bool,
        typer.Option(
            "--data-controle/--sem-data-controle",
            help="Grava a data de hoje como data de controle dos itens exportados.",
        ),
    ] = True,
) -> None:
    """Gera um HTML autocontido da lista de um projeto numa revisão."""
    g = _giano(ctx)
    try:
        if itens and grupo:
            raise ValidationError("Use --itens ou --grupo, não os dois.")
        numbers = parse_item_keys(itens) if itens else None
        if grupo:
            numbers = g.exports.group_keys(g.groups.find(g.projects.require(projeto).id, grupo).id)
        result = g.exports.export_html(
            projeto, rev, saida, alteracoes, comparar_com, numbers,
            mark_in_progress=em_desenvolvimento, control_date=data_controle,
        )
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(result.summary, markup=False)


@app.command()
def demo(ctx: typer.Context) -> None:
    """Gera dados de exemplo (projetos LOJA e RH, com revisões e anotações)."""
    from giano.services.demo import create_demo

    g = _giano(ctx)
    try:
        codes = create_demo(g)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(f"Dados de exemplo criados em {g.db_path}: projetos {', '.join(codes)}.")
    console.print("Abra a interface com: [bold]giano[/]")


@app.command()
def projetos(ctx: typer.Context) -> None:
    """Lista os projetos."""
    g = _giano(ctx)
    table = Table("Sigla", "Nome", "Rev.", "Itens", "Arquivados", "Situação")
    for p in g.projects.list():
        rev = g.items.latest_revision(p.id)
        items = g.items.list_items(p.id, rev)
        archived = sum(v.data.archived for v in items)
        table.add_row(p.code, Text(p.name), str(rev), str(len(items) - archived), str(archived),
                      "ativo" if p.active else "arquivado")
    console.print(table)


projeto_app = typer.Typer(help="Configurações de um projeto.", no_args_is_help=True)
app.add_typer(projeto_app, name="projeto")

_PRAZOS = {"desativado": None, "7": 7, "15": 15, "30": 30, "90": 90, "180": 180,
           "3m": 90, "6m": 180}


@projeto_app.command("arquivamento")
def projeto_arquivamento(
    ctx: typer.Context,
    sigla: Annotated[str, typer.Argument(help="Sigla do projeto.")],
    prazo: Annotated[
        Optional[str],
        typer.Argument(help="Dias em Concluído até arquivar: 7, 15, 30, 90 (3m), 180 (6m) ou desativado."),
    ] = None,
    executar: Annotated[
        bool, typer.Option("--executar", help="Arquiva agora os itens concluídos há mais que o prazo.")
    ] = False,
) -> None:
    """Mostra ou define o arquivamento automático dos itens concluídos de um projeto."""
    g = _giano(ctx)
    try:
        p = g.projects.require(sigla)
        if prazo is not None:
            key = prazo.strip().lower()
            if key not in _PRAZOS:
                raise ValidationError(
                    f"Prazo inválido: '{prazo}'. Use 7, 15, 30, 90 (3m), 180 (6m) ou desativado."
                )
            p = g.projects.set_auto_archive_days(p.id, _PRAZOS[key])
        console.print(
            f"{p.code}: arquivamento automático {auto_archive_label(p.auto_archive_days)}.",
            markup=False, highlight=False,
        )
        if executar:
            done = g.items.auto_archive_all(p)
            archived = done.items
            if archived:
                codes = ", ".join(v.code for v in archived)
                console.print(f"Arquivados (Rev. {archived[0].rev_start}): {codes}.",
                              markup=False, highlight=False)
            else:
                console.print("Nenhum item a arquivar.")
            if done.groups:
                names = ", ".join(f"{x.code} {x.name}" for x in done.groups)
                console.print(f"Grupos arquivados: {names}.", markup=False, highlight=False)
    except ValidationError as exc:
        _fail(str(exc))


@app.command()
def revisoes(
    ctx: typer.Context,
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
) -> None:
    """Lista as revisões de um projeto."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
    except ValidationError as exc:
        _fail(str(exc))
        return
    table = Table("Rev.", "Data", "Resumo")
    for r in g.items.revisions(p.id):
        number = f"{r.number} (aberta)" if r.is_open else str(r.number)
        table.add_row(number, r.created_at.replace("T", " "), Text(_revision_text(r)))
    console.print(table)


@app.command()
def diff(
    ctx: typer.Context,
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    de: Annotated[int, typer.Argument(help="Revisão inicial.")],
    ate: Annotated[Optional[int], typer.Argument(help="Revisão final (padrão: a última).")] = None,
) -> None:
    """Mostra as diferenças entre duas revisões."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        result = g.items.diff(p.id, de, g.items.latest_revision(p.id) if ate is None else ate)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(Markdown(diff_markdown(result)))


@app.command()
def config(
    ctx: typer.Context,
    pasta_exportacao: Annotated[
        Optional[str],
        typer.Option("--pasta-exportacao", help="Define a pasta de exportação ('' volta ao padrão)."),
    ] = None,
) -> None:
    """Mostra (ou altera) as configurações."""
    g = _giano(ctx)
    if pasta_exportacao is not None:
        g.settings.export_dir = pasta_exportacao
    console.print(f"Banco de dados:      {g.db_path}")
    console.print(f"Pasta de exportação: {g.settings.export_dir}")
    console.print("Template do pedido de análise (edite na TUI, tecla g):")
    console.print(g.settings.claude_prompt, markup=False)


# ---------------------------------------------------------------------------
# Turso (shared database)
# ---------------------------------------------------------------------------


def _mask(token: str) -> str:
    return f"{token[:4]}…{token[-4:]} ({len(token)} caracteres)" if len(token) > 12 else "(definido)"


def _describe(g: Giano) -> str:
    projects = g.projects.list()
    return f"{len(projects)} projeto(s)" + (f": {', '.join(p.code for p in projects)}" if projects else "")


@turso_app.command("configurar")
def turso_configurar(
    url: Annotated[str, typer.Option("--url", help="URL do banco (libsql://nome-org.turso.io).", prompt="URL do banco")],
    token: Annotated[
        str,
        typer.Option("--token", help="Token de acesso (turso db tokens create <banco>).", prompt="Token",
                     hide_input=True),
    ],
) -> None:
    """Conecta este computador a um banco Turso (testa a conexão e salva a URL e o token)."""
    url, token = normalize_turso_url(url), token.strip()
    target = DbTarget(url, token)
    if not target.remote:
        _fail("A URL deve começar com libsql:// (ou https://).")
    g = _open(target)
    summary = _describe(g)
    g.close()
    path = cfg.save_config(**{cfg.TURSO_URL: url, cfg.TURSO_TOKEN: token})
    console.print(f"Conectado a {url} ({summary}).", markup=False)
    console.print(f"Configuração salva em {path}.", markup=False)
    local = cfg.default_db_path()
    if not summary.startswith("0 ") or not local.exists():
        return
    console.print(
        f"O banco no Turso está vazio. Para levar as listas deste computador ({local}) para lá: "
        "[bold]giano turso enviar[/]"
    )


@turso_app.command("status")
def turso_status() -> None:
    """Mostra qual banco está em uso e testa a conexão com o Turso."""
    import os

    target = resolve_db_target()
    if not target.remote:
        console.print(f"Usando o banco local {target.location} (Turso não configurado).", markup=False)
        if os.environ.get("GIANO_DB") and cfg.turso_target():
            console.print("GIANO_DB está definida e tem prioridade sobre o Turso.")
        return
    source = "variáveis GIANO_TURSO_URL/GIANO_TURSO_TOKEN" if os.environ.get("GIANO_TURSO_URL") else str(cfg.config_path())
    console.print(f"Turso: {target.location}", markup=False)
    console.print(f"Token: {_mask(target.auth_token or '')}  (de {source})", markup=False)
    g = _open(target)
    console.print(f"Conexão OK: {_describe(g)}.", markup=False)
    g.close()


@turso_app.command("desconectar")
def turso_desconectar() -> None:
    """Remove a URL e o token deste computador (volta a usar o banco local)."""
    path = cfg.save_config(**{cfg.TURSO_URL: None, cfg.TURSO_TOKEN: None})
    console.print(f"Turso removido de {path}. O Giano volta a usar {cfg.default_db_path()}.", markup=False)


@turso_app.command("enviar")
def turso_enviar(
    de: Annotated[
        Optional[Path],
        typer.Option("--de", help="Arquivo local a enviar (padrão: o banco local deste computador)."),
    ] = None,
) -> None:
    """Copia o banco local (projetos, itens, revisões, anotações) para o Turso, que deve estar vazio."""
    source = de or cfg.default_db_path()
    if not source.exists():
        _fail(f"Arquivo não encontrado: {source}")
    target = cfg.turso_target()
    if target is None:
        _fail("Configure o Turso antes: giano turso configurar")
        return
    local = _open(DbTarget(str(source)))
    remote = _open(target)
    try:
        counts = local.copy_to(remote)
    except ValidationError as exc:
        _fail(str(exc))
        return
    finally:
        local.close()
    console.print(
        f"Enviado para {target.location}: {counts['projects']} projeto(s), {counts['items']} item(ns), "
        f"{counts['revisions']} revisão(ões), {counts['notes']} anotação(ões).",
        markup=False,
    )
    console.print(
        f"Os dados continuam também no arquivo local {source}, que não é mais usado enquanto o "
        "Turso estiver configurado (giano turso desconectar volta a usá-lo).",
        markup=False,
    )
    remote.close()


# ---------------------------------------------------------------------------
# Items (non-interactive: usable from scripts and by Claude)
# ---------------------------------------------------------------------------

TIPO_HELP = "Tipo: melhoria, discussao ou ajuste."
PRIORIDADE_HELP = "Prioridade: critica, alta, media ou baixa."
STATUS_HELP = (
    "Status: aberto, em-analise, aprovado, em-desenvolvimento, desenvolvido (feito, em PR), "
    "concluido ou descartado."
)
CORPO_HELP = "Corpo em Markdown; use '-' para ler da entrada padrão (stdin)."


def _read_body(value: str | None) -> str | None:
    if value != "-":
        return value
    raw = sys.stdin.buffer.read()
    try:
        return raw.decode("utf-8-sig")
    except UnicodeDecodeError:
        return raw.decode(locale.getpreferredencoding(False), errors="replace")


def _item(g: Giano, code: str) -> ItemView:
    view = g.items.get_by_code(code)
    if view is None:
        raise ValidationError(
            f"Item não encontrado: {code} (use SIGLA-NÚMERO, ex.: MERC-12, ou MERC-12.1 para um adendo)."
        )
    return view


def _item_line(v: ItemView, prs: list[ItemPr] | None = None, group: ItemGroup | None = None) -> str:
    d = v.data
    tags = ", ".join(d.tags) or "—"
    of = f" · adendo de {v.parent_code}" if v.is_addendum else ""
    summary = pr_summary(prs or [])
    pr = f" · {summary.label}" if summary else ""
    grp = f" · grupo {group.code} {group.name}" if group else ""
    return (f"{v.code} · {d.title} · {d.type.label} · {d.priority.label} · "
            f"dif. {d.difficulty}/5 · {d.status.label} · tags: {tags}{of}{pr}{grp}")


def _pr_state(p: ItemPr) -> str:
    """`` · Mergeado em 03/12/2026`` (the status last read from GitHub), or nothing."""
    if p.state is None:
        return ""
    if p.merged_at:
        return f" · {p.state.label} em {format_date(p.merged_at)}"
    return f" · {p.state.label}"


@app.command()
def itens(
    ctx: typer.Context,
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    arquivados: Annotated[
        bool, typer.Option("--arquivados", help="Mostra o arquivo em vez da lista normal.")
    ] = False,
    rev: Annotated[Optional[int], typer.Option("--rev", "-r", help="Revisão (padrão: a última).")] = None,
) -> None:
    """Lista os itens de um projeto (uma linha por item)."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        views = g.items.list_items(p.id, rev, archived=arquivados)
        prs = g.items.prs_by_item(p.id)
        group_of = {m.item_id: grp for grp in g.groups.list(p.id) for m in grp.members}
    except ValidationError as exc:
        _fail(str(exc))
        return
    if not views:
        console.print("Nenhum item arquivado." if arquivados else "Nenhum item.")
    for v in views:
        console.print(_item_line(v, prs.get(v.item_id), group_of.get(v.item_id)), markup=False,
                      highlight=False, soft_wrap=True)


@item_app.command("novo")
def item_novo(
    ctx: typer.Context,
    titulo: Annotated[str, typer.Argument(help="Título do item.")],
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    tipo: Annotated[str, typer.Option("--tipo", "-t", help=TIPO_HELP)] = "melhoria",
    prioridade: Annotated[str, typer.Option("--prioridade", help=PRIORIDADE_HELP)] = "media",
    dificuldade: Annotated[int, typer.Option("--dificuldade", "-d", help="Dificuldade de 1 a 5.")] = 3,
    status: Annotated[str, typer.Option("--status", "-s", help=STATUS_HELP)] = "aberto",
    tags: Annotated[str, typer.Option("--tags", help="Tags separadas por vírgula.")] = "",
    corpo: Annotated[Optional[str], typer.Option("--corpo", "-c", help=CORPO_HELP)] = None,
) -> None:
    """Cria um item na lista de um projeto (gera uma nova revisão)."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        data = ItemData(
            title=titulo,
            type=parse_choice(ItemType, tipo),
            priority=parse_choice(Priority, prioridade),
            difficulty=dificuldade,
            status=parse_choice(ItemStatus, status),
            tags=tags,
            body=_read_body(corpo) or "",
        )
        v = g.items.create(p.id, data)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(f"{v.code} criado (Rev. {v.rev_start}): {v.data.title}", markup=False, highlight=False)


@item_app.command("ver")
def item_ver(
    ctx: typer.Context,
    codigo: Annotated[str, typer.Argument(help="Identificador do item, ex.: MERC-12.")],
) -> None:
    """Mostra um item (Markdown)."""
    g = _giano(ctx)
    try:
        v = _item(g, codigo)
    except ValidationError as exc:
        _fail(str(exc))
        return
    note = g.notes.get(v.source_note_id) if v.source_note_id else None
    original = g.items.parent(v) if v.is_addendum else None
    addenda = [] if v.is_addendum else g.items.addenda(v)
    console.print(item_preview(v, note, original, addenda), markup=False, highlight=False,
                  soft_wrap=True)
    dates = f"Criado em {format_date(v.created_at)}"
    if v.control_date:
        dates += f" · Data de controle: {format_date(v.control_date)}"
    console.print(dates, markup=False, highlight=False)
    for p in g.items.prs(v.item_id):
        console.print(f"PR: {p.label} · {p.url}{_pr_state(p)}", markup=False, highlight=False,
                      soft_wrap=True)
    group = g.groups.group_of(v.item_id)
    if group:
        console.print(f"Grupo: {group.code} {group.name}", markup=False, highlight=False)


@item_app.command("controle")
def item_controle(
    ctx: typer.Context,
    codigo: Annotated[str, typer.Argument(help="Identificador do item, ex.: MERC-12.")],
    data: Annotated[
        Optional[str],
        typer.Argument(help="Data (AAAA-MM-DD, DD/MM/AAAA ou 'hoje'). Padrão: hoje."),
    ] = None,
    limpar: Annotated[bool, typer.Option("--limpar", help="Remove a data de controle.")] = False,
) -> None:
    """Define a data de controle de um item (não gera revisão)."""
    g = _giano(ctx)
    try:
        v = _item(g, codigo)
        day = None if limpar else parse_date(None if (data or "hoje").lower() == "hoje" else data)
        g.items.set_control_date([v.item_id], day)
    except ValidationError as exc:
        _fail(str(exc))
        return
    if day is None:
        console.print(f"{v.code}: data de controle removida.", markup=False, highlight=False)
    else:
        console.print(f"{v.code}: data de controle {format_date(day)}.", markup=False, highlight=False)


@item_app.command("adendo")
def item_adendo(
    ctx: typer.Context,
    codigo: Annotated[str, typer.Argument(help="Item original, ex.: MERC-33.")],
    titulo: Annotated[str, typer.Argument(help="Título do adendo.")],
    tipo: Annotated[str, typer.Option("--tipo", "-t", help=TIPO_HELP)] = "ajuste",
    prioridade: Annotated[
        Optional[str], typer.Option("--prioridade", help=PRIORIDADE_HELP + " Padrão: a do original.")
    ] = None,
    dificuldade: Annotated[
        Optional[int], typer.Option("--dificuldade", "-d", help="1 a 5. Padrão: a do original.")
    ] = None,
    status: Annotated[str, typer.Option("--status", "-s", help=STATUS_HELP)] = "aberto",
    tags: Annotated[
        Optional[str], typer.Option("--tags", help="Tags separadas por vírgula. Padrão: as do original.")
    ] = None,
    corpo: Annotated[Optional[str], typer.Option("--corpo", "-c", help=CORPO_HELP)] = None,
) -> None:
    """Cria um adendo de um item (MERC-33 → MERC-33.1): um ajuste/retorno que é gerido
    à parte, sem mexer no texto do original (gera uma nova revisão)."""
    g = _giano(ctx)
    try:
        original = _item(g, codigo)
        o = original.data
        data = ItemData(
            title=titulo,
            type=parse_choice(ItemType, tipo),
            priority=parse_choice(Priority, prioridade) if prioridade is not None else o.priority,
            difficulty=dificuldade if dificuldade is not None else o.difficulty,
            status=parse_choice(ItemStatus, status),
            tags=tags if tags is not None else o.tags,
            body=_read_body(corpo) or "",
        )
        v = g.items.create_addendum(original.item_id, data)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(f"{v.code} criado (Rev. {v.rev_start}), adendo de {v.parent_code}: {v.data.title}",
                  markup=False, highlight=False)


@item_app.command("editar")
def item_editar(
    ctx: typer.Context,
    codigo: Annotated[str, typer.Argument(help="Identificador do item, ex.: MERC-12.")],
    titulo: Annotated[Optional[str], typer.Option("--titulo", help="Novo título.")] = None,
    tipo: Annotated[Optional[str], typer.Option("--tipo", "-t", help=TIPO_HELP)] = None,
    prioridade: Annotated[Optional[str], typer.Option("--prioridade", help=PRIORIDADE_HELP)] = None,
    dificuldade: Annotated[Optional[int], typer.Option("--dificuldade", "-d", help="1 a 5.")] = None,
    status: Annotated[Optional[str], typer.Option("--status", "-s", help=STATUS_HELP)] = None,
    tags: Annotated[
        Optional[str], typer.Option("--tags", help="Substitui as tags (separadas por vírgula).")
    ] = None,
    corpo: Annotated[Optional[str], typer.Option("--corpo", "-c", help="Substitui o corpo. " + CORPO_HELP)] = None,
) -> None:
    """Altera campos de um item; só os informados mudam (gera uma nova revisão)."""
    g = _giano(ctx)
    try:
        v = _item(g, codigo)
        changes: dict = {}
        if titulo is not None:
            changes["title"] = titulo
        if tipo is not None:
            changes["type"] = parse_choice(ItemType, tipo)
        if prioridade is not None:
            changes["priority"] = parse_choice(Priority, prioridade)
        if dificuldade is not None:
            changes["difficulty"] = dificuldade
        if status is not None:
            changes["status"] = parse_choice(ItemStatus, status)
        if tags is not None:
            changes["tags"] = tags
        if corpo is not None:
            changes["body"] = _read_body(corpo) or ""
        if not changes:
            raise ValidationError("Informe ao menos um campo para alterar (veja --help).")
        new = g.items.update(v.item_id, replace(v.data, **changes))
    except ValidationError as exc:
        _fail(str(exc))
        return
    if new is None:
        console.print(f"{v.code}: nenhuma alteração; nenhuma revisão criada.", markup=False)
    else:
        console.print(_change_line(g, new), markup=False, highlight=False)


def _change_line(g: Giano, view) -> str:
    """``Rev. N — <the change of this item in revision N>`` (N may be an open revision)."""
    latest = g.items.revision(view.project_id, g.items.latest_revision(view.project_id))
    if latest and latest.is_open and view.rev_start != latest.number:
        # Changed back to what it was before the open revision: it left the revision.
        return f"{view.code}: voltou ao que era; fora da Rev. {latest.number} (aberta)."
    rev = latest if latest and latest.number == view.rev_start else g.items.revision(
        view.project_id, view.rev_start
    )
    if rev is None:
        return f"Rev. {view.rev_start}"
    line = next((c.summary for c in rev.changes if c.item_id == view.item_id), rev.title)
    return f"Rev. {rev.number}{' (aberta)' if rev.is_open else ''} — {line}"


revisao_app = typer.Typer(
    help="Revisão aberta: junta um bloco de alterações numa revisão só.", no_args_is_help=True
)
app.add_typer(revisao_app, name="revisao")


def _revision_text(r) -> str:
    """Summary of a revision plus, for a block, one line per item changed."""
    text = r.title
    if len(r.changes) > 1:
        text += "".join(f"\n  • {c.summary}" for c in r.changes)
    return text


@revisao_app.command("abrir")
def revisao_abrir(
    ctx: typer.Context,
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    resumo: Annotated[str, typer.Option("--resumo", help="Resumo da revisão (pode ficar para o fechamento).")] = "",
) -> None:
    """Mostra a revisão aberta do projeto (todas as alterações entram nela; ela fecha na
    virada do dia, numa exportação, numa versão nova ou com `giano revisao fechar`). Se não
    há nenhuma aberta, abre uma."""
    g = _giano(ctx)
    try:
        r = g.items.open_revision(g.projects.require(projeto).id, resumo)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(f"Rev. {r.number} aberta.", markup=False, highlight=False)


@revisao_app.command("fechar")
def revisao_fechar(
    ctx: typer.Context,
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    resumo: Annotated[
        Optional[str], typer.Option("--resumo", help="Resumo da revisão (padrão: o da abertura).")
    ] = None,
) -> None:
    """Fecha a revisão aberta. Sem alterações, ela é descartada."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        open_rev = g.items.get_open_revision(p.id)
        r = g.items.close_revision(p.id, resumo)
    except ValidationError as exc:
        _fail(str(exc))
        return
    if r is None:
        number = open_rev.number if open_rev else "?"
        console.print(f"Rev. {number} descartada: nenhuma alteração.", markup=False, highlight=False)
    else:
        n = len(r.changes)
        console.print(
            f"Rev. {r.number} fechada ({n} {'item alterado' if n == 1 else 'itens alterados'}): "
            + _revision_text(r),
            markup=False, highlight=False, soft_wrap=True,
        )


@revisao_app.command("ver")
def revisao_ver(
    ctx: typer.Context,
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    numero: Annotated[Optional[int], typer.Argument(help="Revisão (padrão: a última).")] = None,
) -> None:
    """Mostra uma revisão e as alterações de cada item."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        n = g.items.latest_revision(p.id) if numero is None else numero
        r = g.items.revision(p.id, n)
        if r is None:
            raise ValidationError(f"Revisão {n} não existe.")
    except ValidationError as exc:
        _fail(str(exc))
        return
    state = " (aberta)" if r.is_open else ""
    console.print(f"Rev. {r.number}{state} — {r.created_at.replace('T', ' ')} — {r.title}",
                  markup=False, highlight=False, soft_wrap=True)
    for c in r.changes:
        console.print(f"  • {c.summary}", markup=False, highlight=False, soft_wrap=True)


@item_app.command("pr")
def item_pr(
    ctx: typer.Context,
    codigos: Annotated[
        str, typer.Argument(help="Item(ns) do PR, ex.: MERC-12 ou MERC-12,MERC-14.1.")
    ],
    url: Annotated[
        Optional[str], typer.Argument(help="Endereço do pull request. Sem ele, lista os PRs.")
    ] = None,
    remover: Annotated[
        bool, typer.Option("--remover", help="Desvincula o PR (o status não muda).")
    ] = False,
    manter_status: Annotated[
        bool, typer.Option("--manter-status", help="Só vincula, sem passar para Desenvolvido.")
    ] = False,
) -> None:
    """Vincula um pull request a item(ns). Os que ainda não estavam feitos (aberto, em
    análise, aprovado, em desenvolvimento) passam para Desenvolvido, numa revisão só."""
    g = _giano(ctx)
    try:
        views = [_item(g, c.strip()) for c in codigos.split(",") if c.strip()]
        if not views:
            raise ValidationError("Informe o item, ex.: MERC-12.")
        if url is None:
            if remover:
                raise ValidationError("Informe o endereço do PR a desvincular.")
            for v in views:
                prs = g.items.prs(v.item_id)
                if not prs:
                    console.print(f"{v.code}: nenhum PR vinculado.", markup=False, highlight=False)
                for p in prs:
                    of_group = f" (do grupo {p.group_code})" if p.group_id else ""
                    console.print(f"{v.code}: {p.label}{of_group} · {p.url} · vinculado em "
                                  f"{format_date(p.created_at)}{_pr_state(p)}",
                                  markup=False, highlight=False, soft_wrap=True)
            return
        if remover:
            for v in views:
                g.items.unlink_pr(v.item_id, url)
                console.print(f"{v.code}: PR desvinculado (o status não muda).",
                              markup=False, highlight=False)
            return
        result = g.items.link_pr([v.item_id for v in views], url, set_developed=not manter_status)
    except ValidationError as exc:
        _fail(str(exc))
        return
    label = pr_label(result.url)
    if result.linked:
        codes = ", ".join(v.code for v in result.linked)
        console.print(f"PR {label} vinculado a {codes}.", markup=False, highlight=False)
    if result.already:
        codes = ", ".join(v.code for v in result.already)
        console.print(f"Já estava vinculado: {codes}.", markup=False, highlight=False)
    changed = {v.item_id for v in result.changed}
    for v in result.changed:
        console.print(f"{v.code}: status → {v.data.status.label} (Rev. {v.rev_start}).",
                      markup=False, highlight=False)
    for v in result.linked:
        if v.item_id not in changed:
            console.print(f"{v.code}: status mantido ({v.data.status.label}).",
                          markup=False, highlight=False)


@item_app.command("arquivar")
def item_arquivar(
    ctx: typer.Context,
    codigo: Annotated[str, typer.Argument(help="Identificador do item, ex.: MERC-12.")],
) -> None:
    """Arquiva um item: sai da lista normal e das exportações, sem perder nada."""
    g = _giano(ctx)
    try:
        v = g.items.archive(_item(g, codigo).item_id)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(f"{v.code} arquivado (Rev. {v.rev_start}).", markup=False, highlight=False)


@item_app.command("restaurar")
def item_restaurar(
    ctx: typer.Context,
    codigo: Annotated[str, typer.Argument(help="Identificador do item, ex.: MERC-12.")],
) -> None:
    """Devolve um item arquivado para a lista normal."""
    g = _giano(ctx)
    try:
        v = g.items.unarchive(_item(g, codigo).item_id)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(f"{v.code} restaurado à lista (Rev. {v.rev_start}).", markup=False, highlight=False)


grupo_app = typer.Typer(
    help="Grupos de itens: cor, nome, descrição e ordem (não geram revisão).", no_args_is_help=True
)
app.add_typer(grupo_app, name="grupo")

GRUPO_HELP = "Grupo: G1, 1 ou o nome."
COR_HELP = "Cor: " + ", ".join(label.lower() for _, label in GROUP_COLORS) + " (padrão: a próxima livre)."


def _items_of(g: Giano, codigos: str) -> list[ItemView]:
    views = [_item(g, c.strip()) for c in codigos.split(",") if c.strip()]
    if not views:
        raise ValidationError("Informe os itens, ex.: MERC-12,MERC-14.1.")
    return views


def _group_line(group: ItemGroup, summary: GroupSummary) -> str:
    color = dict(GROUP_COLORS).get(group.data.color, group.data.color)
    parts = [f"{group.code} · {group.name} · {color.lower()} · {summary.status.label} · "
             f"{summary.done}/{summary.total} concluídos"]
    if summary.priority is not None:
        parts.append(f"prioridade {summary.priority.label}{' (auto)' if summary.priority_auto else ''}")
    if summary.difficulty is not None:
        parts.append(f"dif. {summary.difficulty}/5{' (auto)' if summary.difficulty_auto else ''}")
    if group.archived:
        parts.append("arquivado")
    return " · ".join(parts)


def _auto_choice(value: str | None, parse):
    """``None`` = not given; ``auto`` = back to automatic (returns ``None`` too, with a flag)."""
    if value is None:
        return False, None
    if value.strip().lower() in ("auto", "automatico", "automático"):
        return True, None
    return True, parse(value)


@grupo_app.command("criar")
def grupo_criar(
    ctx: typer.Context,
    nome: Annotated[str, typer.Argument(help="Nome do grupo.")],
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    cor: Annotated[Optional[str], typer.Option("--cor", help=COR_HELP)] = None,
    descricao: Annotated[Optional[str], typer.Option("--descricao", help=CORPO_HELP)] = None,
    dificuldade: Annotated[
        Optional[int], typer.Option("--dificuldade", "-d", help="1 a 5 (padrão: a maior dos itens).")
    ] = None,
    prioridade: Annotated[
        Optional[str], typer.Option("--prioridade", help="Padrão: a maior dos itens.")
    ] = None,
    itens: Annotated[
        Optional[str], typer.Option("--itens", "-i", help="Itens do grupo, ex.: MERC-12,MERC-14.1.")
    ] = None,
    mover: Annotated[
        bool, typer.Option("--mover", help="Move para este grupo os itens que já estão em outro.")
    ] = False,
) -> None:
    """Cria um grupo de itens (não gera revisão)."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        ids = [v.item_id for v in _items_of(g, itens)] if itens else []
        group = g.groups.create(
            p.id, nome, cor, _read_body(descricao) or "", dificuldade,
            parse_choice(Priority, prioridade) if prioridade else None, ids, move=mover,
        )
    except ValidationError as exc:
        _fail(str(exc))
        return
    color = dict(GROUP_COLORS)[group.data.color].lower()
    console.print(f"Grupo {group.code} criado: {group.name} ({color}, {len(group.members)} itens).",
                  markup=False, highlight=False)


@grupo_app.command("listar")
def grupo_listar(
    ctx: typer.Context,
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    arquivados: Annotated[
        bool, typer.Option("--arquivados", help="Inclui os grupos arquivados.")
    ] = False,
) -> None:
    """Lista os grupos de um projeto (uma linha por grupo; sem os arquivados)."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        groups = [x for x in g.groups.list(p.id) if arquivados or not x.archived]
        items = g.items.list_items(p.id)
    except ValidationError as exc:
        _fail(str(exc))
        return
    if not groups:
        console.print("Nenhum grupo.")
    for group in groups:
        console.print(_group_line(group, g.groups.summary(group, items)), markup=False,
                      highlight=False, soft_wrap=True)


@grupo_app.command("ver")
def grupo_ver(
    ctx: typer.Context,
    grupo: Annotated[str, typer.Argument(help=GRUPO_HELP)],
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
) -> None:
    """Mostra um grupo: resumo, descrição e os itens na ordem do grupo."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        group = g.groups.find(p.id, grupo)
        items = g.items.list_items(p.id)
        prs = g.items.prs_by_item(p.id)
        group_prs = g.items.group_prs(group.id)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(_group_line(group, g.groups.summary(group, items)), markup=False,
                  highlight=False, soft_wrap=True)
    for pr in group_prs:
        console.print(f"PR do grupo: {pr.label} · {pr.url}{_pr_state(pr)}", markup=False,
                      highlight=False, soft_wrap=True)
    if group.data.description:
        console.print(group.data.description, markup=False, highlight=False, soft_wrap=True)
    by_id = {v.item_id: v for v in items}
    if not group.members:
        console.print("Nenhum item no grupo.")
    for m in group.members:
        v = by_id.get(m.item_id)
        if v is not None:
            console.print(_item_line(v, prs.get(v.item_id)) + (" · arquivado" if v.data.archived else ""),
                          markup=False, highlight=False, soft_wrap=True)


@grupo_app.command("editar")
def grupo_editar(
    ctx: typer.Context,
    grupo: Annotated[str, typer.Argument(help=GRUPO_HELP)],
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    nome: Annotated[Optional[str], typer.Option("--nome", help="Novo nome.")] = None,
    cor: Annotated[Optional[str], typer.Option("--cor", help=COR_HELP)] = None,
    descricao: Annotated[Optional[str], typer.Option("--descricao", help=CORPO_HELP)] = None,
    dificuldade: Annotated[
        Optional[str], typer.Option("--dificuldade", "-d", help="1 a 5, ou 'auto' (a maior dos itens).")
    ] = None,
    prioridade: Annotated[
        Optional[str], typer.Option("--prioridade", help="Prioridade, ou 'auto' (a maior dos itens).")
    ] = None,
) -> None:
    """Altera só os campos informados de um grupo (não gera revisão)."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        group = g.groups.find(p.id, grupo)
        d = group.data
        set_dif, dif = _auto_choice(dificuldade, int)
        set_pri, pri = _auto_choice(prioridade, lambda v: parse_choice(Priority, v))
        data = replace(
            d,
            name=nome if nome is not None else d.name,
            color=cor if cor is not None else d.color,
            description=_read_body(descricao) if descricao is not None else d.description,
            difficulty=dif if set_dif else d.difficulty,
            priority=pri if set_pri else d.priority,
        )
        group = g.groups.update(group.id, data)
    except ValueError as exc:  # ValidationError, or a difficulty that is not a number
        _fail(str(exc) if isinstance(exc, ValidationError) else "Dificuldade deve ser um número de 1 a 5.")
        return
    console.print(f"Grupo {group.code} alterado: {group.name}.", markup=False, highlight=False)


@grupo_app.command("excluir")
def grupo_excluir(
    ctx: typer.Context,
    grupo: Annotated[str, typer.Argument(help=GRUPO_HELP)],
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
) -> None:
    """Exclui um grupo; os itens continuam na lista, sem grupo."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        group = g.groups.delete(g.groups.find(p.id, grupo).id)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(f"Grupo {group.code} excluído: {group.name}.", markup=False, highlight=False)


def _set_group_archived(ctx: typer.Context, grupo: str, projeto: str, archived: bool) -> None:
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        group = g.groups.set_archived(g.groups.find(p.id, grupo).id, archived)
    except ValidationError as exc:
        _fail(str(exc))
        return
    what = "arquivado" if archived else "restaurado"
    console.print(f"Grupo {group.code} {what}: {group.name}.", markup=False, highlight=False)


@grupo_app.command("arquivar")
def grupo_arquivar(
    ctx: typer.Context,
    grupo: Annotated[str, typer.Argument(help=GRUPO_HELP)],
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
) -> None:
    """Arquiva um grupo: sai das listas e do filtro; os itens continuam na lista e no grupo."""
    _set_group_archived(ctx, grupo, projeto, True)


@grupo_app.command("restaurar")
def grupo_restaurar(
    ctx: typer.Context,
    grupo: Annotated[str, typer.Argument(help=GRUPO_HELP)],
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
) -> None:
    """Restaura um grupo arquivado."""
    _set_group_archived(ctx, grupo, projeto, False)


@grupo_app.command("adicionar")
def grupo_adicionar(
    ctx: typer.Context,
    grupo: Annotated[str, typer.Argument(help=GRUPO_HELP)],
    codigos: Annotated[str, typer.Argument(help="Itens, ex.: MERC-12 ou MERC-12,MERC-14.1.")],
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    mover: Annotated[
        bool, typer.Option("--mover", help="Move os itens que já estão em outro grupo.")
    ] = False,
) -> None:
    """Põe itens no fim de um grupo (um item fica em um grupo só)."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        group = g.groups.find(p.id, grupo)
        r = g.groups.add(group.id, [v.item_id for v in _items_of(g, codigos)], move=mover)
    except ValidationError as exc:
        _fail(str(exc))
        return
    moved = {v.item_id: other for v, other in r.moved}
    for v in r.added:
        other = moved.get(v.item_id)
        where = f" (saiu de {other.code} {other.name})" if other else ""
        console.print(f"{v.code} → {r.group.code} {r.group.name}{where}.", markup=False, highlight=False)
    for v in r.already:
        console.print(f"{v.code} já estava em {r.group.code}.", markup=False, highlight=False)


@grupo_app.command("remover")
def grupo_remover(
    ctx: typer.Context,
    codigos: Annotated[str, typer.Argument(help="Itens, ex.: MERC-12 ou MERC-12,MERC-14.1.")],
) -> None:
    """Tira itens do grupo deles (continuam na lista)."""
    g = _giano(ctx)
    try:
        views = _items_of(g, codigos)
        removed = g.groups.remove([v.item_id for v in views])
    except ValidationError as exc:
        _fail(str(exc))
        return
    if not removed:
        console.print("Nenhum desses itens estava num grupo.")
    else:
        console.print(f"Fora do grupo: {', '.join(v.code for v in removed)}.", markup=False, highlight=False)


@grupo_app.command("pr")
def grupo_pr(
    ctx: typer.Context,
    grupo: Annotated[str, typer.Argument(help=GRUPO_HELP)],
    projeto: Annotated[str, typer.Option("--projeto", "-p", help="Sigla do projeto.")],
    url: Annotated[
        Optional[str], typer.Argument(help="Endereço do pull request. Sem ele, lista os PRs do grupo.")
    ] = None,
    remover: Annotated[
        bool, typer.Option("--remover", help="Desvincula o PR do grupo (o status dos itens não muda).")
    ] = False,
    manter_status: Annotated[
        bool, typer.Option("--manter-status", help="Só vincula, sem passar os itens para Desenvolvido.")
    ] = False,
) -> None:
    """Vincula um pull request a um grupo (um PR para o grupo inteiro). Os itens do grupo
    passam a mostrá-lo; os que ainda não estavam feitos passam para Desenvolvido, numa
    revisão só."""
    g = _giano(ctx)
    try:
        p = g.projects.require(projeto)
        group = g.groups.find(p.id, grupo)
        if url is None:
            if remover:
                raise ValidationError("Informe o endereço do PR a desvincular.")
            prs = g.items.group_prs(group.id)
            if not prs:
                console.print(f"{group.code}: nenhum PR vinculado.", markup=False, highlight=False)
            for pr in prs:
                console.print(f"{group.code}: {pr.label} · {pr.url} · vinculado em "
                              f"{format_date(pr.created_at)}{_pr_state(pr)}",
                              markup=False, highlight=False, soft_wrap=True)
            return
        if remover:
            g.items.unlink_group_pr(group.id, url)
            console.print(f"{group.code}: PR desvinculado (o status dos itens não muda).",
                          markup=False, highlight=False)
            return
        result = g.items.link_group_pr(group.id, url, set_developed=not manter_status)
    except ValidationError as exc:
        _fail(str(exc))
        return
    label = pr_label(result.url)
    if result.already:
        console.print(f"O PR {label} já estava vinculado a {group.code}.", markup=False, highlight=False)
        return
    console.print(f"PR {label} vinculado ao grupo {group.code} ({group.name}).",
                  markup=False, highlight=False)
    for v in result.changed:
        console.print(f"{v.code}: status → {v.data.status.label} (Rev. {v.rev_start}).",
                      markup=False, highlight=False)


migracao_app = typer.Typer(
    help="Migrações do banco (para quem desenvolve o Giano).", no_args_is_help=True
)
app.add_typer(migracao_app, name="migracao")


@migracao_app.command("nova")
def migracao_nova(
    descricao: Annotated[str, typer.Argument(help="O que a migração faz (vira o nome do arquivo).")],
    pasta: Annotated[
        Optional[Path],
        typer.Option("--pasta", help="Pasta das migrações (padrão: src/giano/migrations)."),
    ] = None,
) -> None:
    """Cria o arquivo da próxima migração (NNNN_descricao.sql), para escrever o SQL.
    O app desktop embute a mesma pasta no build."""
    from giano.db.migrations import new_migration_file

    try:
        path = new_migration_file(descricao, pasta)
    except ValidationError as exc:
        _fail(str(exc))
        return
    console.print(f"Migração criada: {path}", markup=False, highlight=False)


versao_app = typer.Typer(
    help="Versões do Giano: a release do GitHub sai do push de uma tag vX.Y.Z (para quem "
    "desenvolve o Giano).",
    no_args_is_help=True,
)
app.add_typer(versao_app, name="versao")

RepoOption = Annotated[
    Optional[Path],
    typer.Option("--repo", help="Repositório do Giano (padrão: a pasta atual)."),
]


def _repo_root(repo: Path | None) -> Path:
    from giano import release

    folder = (repo or Path.cwd()).resolve()
    out = subprocess.run(
        ["git", "-C", str(folder), "rev-parse", "--show-toplevel"], capture_output=True, text=True
    )
    root = Path(out.stdout.strip()) if out.returncode == 0 and out.stdout.strip() else folder
    if not release.is_giano_source(root):
        _fail(f"{root} não é o repositório do Giano (use --repo).")
    return root


@versao_app.command("ver")
def versao_ver(repo: RepoOption = None) -> None:
    """Versão atual, última tag vX.Y.Z e os commits desde ela."""
    from giano import release

    root = _repo_root(repo)
    try:
        p = release.plan(root, fetch=False)
    except release.ReleaseError as exc:
        _fail(str(exc))
        return
    console.print(f"Versão atual: {p.current}", markup=False, highlight=False)
    console.print(f"Última tag: {p.last_tag or '(nenhuma)'}", markup=False, highlight=False)
    console.print(f"Commits desde ela: {len(p.commits)}", markup=False, highlight=False)
    for line in p.commits[:30]:
        console.print(f"  {line}", markup=False, highlight=False)


def _close_release_revisions(ctx: typer.Context, root: Path, version: str) -> None:
    """A new version is a milestone (GIANO-23): the open revision of the projects whose
    repository (on this computer) is the released one closes as "Versão X.Y.Z"."""
    from giano.config import load_config

    try:
        cfg = load_config()
        codes = [
            k.removeprefix("repo.") for k, v in cfg.items()
            if k.startswith("repo.") and v and Path(v).resolve() == root.resolve()
        ]
        if not codes:
            return
        g = _giano(ctx)
        for code in codes:
            project = g.projects.get_by_code(code)
            if project is not None and project.active:
                rev = g.items.close_for(project.id, f"Versão {version}")
                console.print(f"{project.code}: marco na Rev. {rev}.", markup=False, highlight=False)
    except (ValidationError, RuntimeError, OSError) as exc:
        err.print(f"[yellow]A revisão da versão não foi fechada:[/] {escape(str(exc))}")


@versao_app.command("nova")
def versao_nova(
    ctx: typer.Context,
    tipo: Annotated[
        str,
        typer.Argument(help="correcao (0.1.0 → 0.1.1), melhoria (→ 0.2.0) ou grande (→ 1.0.0)."),
    ] = "melhoria",
    versao: Annotated[
        Optional[str], typer.Option("--versao", help="Versão exata (no lugar do tipo), ex.: 0.3.0.")
    ] = None,
    sim: Annotated[bool, typer.Option("--sim", "-y", help="Não pede confirmação.")] = False,
    repo: RepoOption = None,
) -> None:
    """Gera uma versão nova: atualiza a versão nos arquivos, commit "Versão X.Y.Z", tag vX.Y.Z
    e push da main com a tag (o workflow de release publica no GitHub). Só na main, sem
    alterações pendentes e sincronizada com origin/main."""
    from giano import release

    root = _repo_root(repo)
    try:
        p = release.plan(root)
        new = release.format_version(release.parse_version(versao)) if versao else p.next(tipo)
    except release.ReleaseError as exc:
        _fail(str(exc))
        return
    if p.problems:
        _fail("Nada foi feito:\n" + "\n".join(f"- {m}" for m in p.problems))
    console.print(
        f"Versão {p.current} → {new} (tag v{new}). Commits desde {p.last_tag or 'o início'}: "
        f"{len(p.commits)}.",
        markup=False,
        highlight=False,
    )
    for line in p.commits[:15]:
        console.print(f"  {line}", markup=False, highlight=False)
    if not sim and not typer.confirm(f"Gerar a versão {new} e enviar para o GitHub?"):
        raise typer.Exit(1)
    try:
        r = release.release(root, new, progress=lambda m: console.print(m, markup=False, highlight=False))
    except release.ReleaseError as exc:
        _fail(str(exc))
        return
    console.print(
        f"Versão {r.version} gerada (commit {r.commit}, tag {r.tag}): o workflow de release "
        "publica a release no GitHub em alguns minutos (gh run list --workflow release.yml).",
        markup=False,
        highlight=False,
    )
    _close_release_revisions(ctx, root, r.version)


@versao_app.command("conferir")
def versao_conferir(
    tag: Annotated[str, typer.Argument(help="Tag a conferir, ex.: v0.2.0.")],
    repo: RepoOption = None,
) -> None:
    """Confere se a tag bate com a versão de todos os arquivos (o workflow de release faz isso)."""
    from giano import release

    try:
        version = release.check_tag(_repo_root(repo), tag)
    except release.ReleaseError as exc:
        _fail(str(exc))
        return
    console.print(f"Versão {version} confere com a tag {tag}.", markup=False, highlight=False)


def _utf8_when_redirected() -> None:
    """Piped/redirected output (scripts, Claude) defaults to the ANSI code page on
    Windows, which garbles accents and cannot encode characters like "→". A real
    terminal is left alone."""
    for stream in (sys.stdout, sys.stderr):
        try:
            if not stream.isatty():
                stream.reconfigure(encoding="utf-8", errors="replace")
        except (AttributeError, ValueError, OSError):
            pass


def main() -> None:
    _utf8_when_redirected()
    app()


if __name__ == "__main__":
    main()
