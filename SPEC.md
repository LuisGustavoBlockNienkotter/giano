# Projeto: Giano — gerenciador TUI de melhorias de sistemas

Quero desenvolver o **Giano**, uma aplicação de terminal (TUI) para registrar e organizar
melhorias, discussões e ajustes dos sistemas que desenvolvo, separados por projeto.
Antes de escrever código, leia esta especificação inteira e me apresente um plano de
implementação em fases. Só comece depois da minha aprovação.

## Stack
- Python 3.12+, gerenciado com **uv** (pyproject.toml, entry point `giano`)
- **Textual** para a TUI
- **SQLite** via `sqlite3` da biblioteca padrão (sem ORM), com migrações em arquivos `.sql`
  (`src/giano/migrations/NNNN_descricao.sql`, as mesmas para o app desktop) controladas
  por uma tabela `schema_version` (versão e nome do arquivo); `giano migracao nova
  "descricao"` cria o esqueleto da próxima
- **markdown-it-py** + **Jinja2** + **Pygments** para gerar HTML
- **Typer** para os comandos de linha de comando
- **platformdirs** para a localização do banco (padrão: diretório de dados do usuário;
  pode ser sobrescrito pela variável `GIANO_DB`)
- **pytest** para os testes
- Deve funcionar em Windows e Linux (testados no CI); o macOS não é suportado
  oficialmente (o código multiplataforma fica, mas não é testado)
- Código e identificadores em inglês; textos da interface em português

## Conceitos

### Projetos (configuráveis)
Crio, edito e arquivo projetos na própria TUI. Cada projeto tem: sigla curta e única
(ex.: MERC, P2K), nome, descrição em Markdown (contexto do sistema, usado também na
exportação HTML) e o campo ativo/arquivado.

### Itens da lista de melhorias
Cada projeto tem a sua lista. Cada item tem:
- identificador estável por projeto: sigla + número sequencial (ex.: MERC-12)
- título
- tipo: Melhoria / Discussão / Ajuste
- prioridade: Crítica / Alta / Média / Baixa
- dificuldade: 1 a 5
- status: Aberto / Em análise / Aprovado / Em desenvolvimento / Desenvolvido / Concluído /
  Descartado. **Desenvolvido** = feito e esperando num pull request: ainda não é Concluído,
  porque o PR pode voltar com ajustes (não conta como fechado: continua na lista com
  "ocultar concluídos").
- tags livres (várias por item, com autocompletar das tags já existentes)
- corpo em **Markdown**, que é a única fonte de verdade. O HTML nunca é guardado no
  banco: é sempre gerado a partir do Markdown.
- data de criação: gravada ao criar o item (ou adendo); aparece só no detalhe do item.
- **data de controle**: uma data livre para o meu controle, mostrada como `DD/MM/AA` na
  listagem do app desktop (coluna "Controle", no lugar da antiga coluna de dificuldade, que
  passou a ser um pequeno indicador ao lado da prioridade). A exportação HTML grava a data
  de hoje nos itens exportados; também posso defini-la à mão no detalhe do item ou com
  `giano item controle`. **Não é versionada**: não gera revisão e vale para todas as
  revisões (é a mesma ao ver uma revisão antiga).

### Pull requests do item
- Posso vincular um ou mais **pull requests** (o endereço do PR: GitHub, GitLab, Bitbucket,
  Azure DevOps ou qualquer `https://`) a um item ou a vários de uma vez (um PR que resolve
  vários itens). O endereço é guardado sem o resto do caminho (`.../pull/12/files` →
  `.../pull/12`) e aparece como `dono/repo#12`.
- Ao vincular, os itens que ainda não estavam feitos (Aberto, Em análise, Aprovado, Em
  desenvolvimento) passam **automaticamente para Desenvolvido**, na revisão aberta do
  projeto (o evento do item diz "pelo PR"). Concluídos e descartados ficam como estão.
  Dá para só vincular sem mudar o status (CLI `--manter-status`).
- O vínculo em si **não é versionado** (como a data de controle): não gera revisão e vale
  para todas as revisões. Desvincular não muda o status. Item arquivado não recebe PR.
- App desktop: seção "Pull requests" no detalhe do item (abre o PR no navegador, vincula
  colando o endereço, desvincula) e um ícone de PR na lista. O botão direito no link do PR
  (no detalhe e na linha do tempo do item) abre um menu: "Abrir no navegador", "Copiar link"
  e "Copiar número" (`#12`), com aviso ao copiar. CLI: `giano item pr MERC-12
  URL` (ou `MERC-12,MERC-14 URL`), `giano item pr MERC-12` lista, `--remover` desvincula;
  `giano item ver` mostra os PRs.
- Quando o Claude (no chat do projeto ou em qualquer pasta, pela skill `giano`) abre um PR
  para um item, ele vincula o PR com `giano item pr`, e o item vai para Desenvolvido.
- Banco: tabela `item_prs` (V8). A V8 também reconstrói `item_versions` para aceitar o
  status `developed` (os ids das versões não mudam). CLI e app de versões anteriores não
  entendem esse status: atualizar os dois em todos os computadores.
- **Status do PR no GitHub** (GIANO-7, só app desktop): o app lê o status de cada PR do
  GitHub com o `gh` do computador (`gh pr view URL --json state,mergedAt`, autenticação do
  próprio `gh`; nenhum token vai para o banco) ao abrir o projeto, no F5 e a cada 5 minutos
  com o app aberto. Só consulta PRs abertos ou nunca lidos: mergeado ou fechado é final.
  O status (aberto, mergeado, fechado sem merge) fica no `item_prs` (V9: `state`,
  `merged_at`, `checked_at`), visível para todos os computadores, e **não é versionado**.
  Sem `gh`, sem login ou sem rede a lista não quebra: fica o último status conhecido e um
  aviso discreto aparece uma vez.
- O status do PR **nunca muda o status do item**: a lista só sinaliza. Ícone na lista
  (verde = mergeado, "1/2" = parte mergeada, cinza = fechado sem merge), filtro
  "PR mergeado" (itens com PR mergeado ainda não concluídos/descartados) com "Concluir"
  em lote, e no detalhe o status de cada PR e um "Concluir" rápido. Item com vários PRs
  conta como mergeado quando nenhum está aberto e ao menos um foi mergeado (um PR fechado
  sem merge foi substituído). `giano itens` acrescenta ao fim da linha o resumo
  (` · PR mergeado`, ` · PRs: 1 de 2 mergeados`...); `giano item ver`/`item pr` mostram o
  status de cada PR. GitLab, Bitbucket e Azure não são consultados.

### Grupos de itens (GIANO-18)
- Um projeto tem **grupos de itens**: código sequencial (`G1`, `G2`...), **nome**, **cor** de
  uma paleta fixa de 10 (azul, verde, laranja, roxo, rosa, ciano, amarelo, vermelho, lima,
  anil; legíveis no tema claro e no escuro; o grupo novo recebe a próxima cor que nenhum grupo
  usa), **descrição** em Markdown (objetivo/contexto), **dificuldade** e **prioridade**.
- Dificuldade e prioridade são **automáticas** por padrão: a maior entre os itens não
  arquivados do grupo. Definidas à mão, ficam fixas até "voltar ao automático".
- Um item fica em **no máximo um grupo** (adendos são itens: podem ter grupo próprio). Pôr num
  grupo um item que já está em outro pede confirmação ("mover de X para Y"). Itens arquivados
  continuam no grupo, mas ficam fora do progresso; item arquivado não entra num grupo.
- Grupo e participação **não são versionados** (como PRs e data de controle): não geram
  revisão e valem em todas as revisões. A ordem dos itens no grupo é guardada; a linha do
  tempo do item mostra "Entrou no grupo G1 · nome" na data em que entrou.
- **Progresso e status** do grupo vêm dos itens não arquivados (descartados ficam de fora):
  "3/7 concluídos"; Concluído (todos concluídos), Desenvolvido (todos desenvolvidos ou
  concluídos), Em andamento (algum em desenvolvimento ou adiante) ou Aberto.
- App desktop: na lista, barra vertical fina com a cor do grupo na ponta esquerda da linha
  (alarga no hover; dica "Grupo: nome · 3/7"; clique abre o grupo; botão direito "Abrir
  grupo" / "Remover do grupo"); os grupos aparecem na barra lateral, sob "Itens"; chip do
  grupo no detalhe do item. Seleção múltipla (ou o item selecionado) + "Adicionar ao grupo…"
  (`G`): busca de grupos e "Novo grupo" com o nome digitado. **Tela do grupo**: cabeçalho com
  a cor (paleta), nome editável no lugar, status, barra de progresso, prioridade/dificuldade
  ("Auto (…)" e botão para voltar ao automático), descrição e excluir grupo (os itens ficam
  na lista); a lista dos itens com a mesma linha da lista principal, na ordem do grupo
  (arrastar para reordenar), remover do grupo, "Adicionar itens" (busca) e "Novo item" já
  dentro do grupo.
- CLI: `giano grupo criar NOME -p SIGLA [--cor --descricao --dificuldade --prioridade
  --itens MERC-1,MERC-2 --mover]`, `grupo listar -p SIGLA`, `grupo ver G1 -p SIGLA`,
  `grupo editar G1 -p SIGLA [--nome --cor --descricao --dificuldade N|auto --prioridade
  P|auto]`, `grupo adicionar G1 MERC-3,MERC-4 -p SIGLA [--mover]`, `grupo remover
  MERC-3,MERC-4`, `grupo excluir G1 -p SIGLA` (o grupo pode ser dado por `G1`, `1` ou o nome).
  `giano itens` acrescenta ` · grupo G1 nome` e `giano item ver` mostra o grupo. MCP do chat:
  `listar_grupos` (`arquivados: true` = só os arquivados), `ver_grupo`, `criar_grupo`,
  `editar_grupo` (só os campos dados; `"auto"`/null volta ao automático), `reordenar_grupo`
  (os códigos dados vão para o início, os outros seguem na ordem), `arquivar_grupo`,
  `restaurar_grupo`, `excluir_grupo` (`destructiveHint`: confirmar com o usuário),
  `adicionar_ao_grupo` (`posicao` opcional), `remover_do_grupo` e `desvincular_pr` (itens ou
  `grupo`) — GIANO-22. Nenhuma abre revisão; o resultado traz `"recarregar": true` e o app
  recarrega o projeto ao fim da resposta.
- Banco: `item_groups` e `group_items` (V11; a chave primária de `group_items` é o item: um
  item, um grupo). A TUI não mostra grupos.
- **Desenvolver o grupo** (GIANO-18.2, app desktop): "Desenvolver grupo" no cabeçalho da tela
  do grupo e "Desenvolver grupo em novo chat" no botão direito da barra de cor. Abre um chat
  novo do projeto com o **nome do grupo** como título, ligado ao grupo, e envia: a descrição do
  grupo, os itens ainda por fazer (não arquivados, não concluídos, não descartados) citados
  **na ordem do grupo**, a branch `<sigla>-g<N>-<nome>` (ex.: `giano-g1-feature-grupos`) e o
  pedido de **um PR só**, vinculado ao grupo com `vincular_pr` + `grupo`. Mesmas recusas do
  "Desenvolver em novo chat" (sem pasta do repositório ou sem Claude Code neste computador).
- **Chat do grupo**: `project_chats.group_id`; o cabeçalho da tela do grupo lista os chats do
  grupo e reabre cada um (o de outro computador só avisa onde está). Excluir o grupo desliga
  os chats dele (continuam no projeto).
- **PR do grupo**: um PR vinculado ao grupo vale para todos os itens dele, como se fosse de
  cada um: indicador e filtro de PR (`pr_summary` considera os PRs próprios + os do grupo),
  detalhe do item ("do grupo G1", sem desvincular por ali), linha do tempo ("PR do grupo G1
  vinculado: ...") e status lido do GitHub (`check_prs` lê também os PRs dos grupos). Um item
  que entra no grupo passa a mostrá-lo; um que sai, deixa de mostrar. Vincular segue a regra de
  `link_pr`: os itens do grupo ainda antes de "Desenvolvido" (não arquivados) vão para
  "Desenvolvido" numa revisão só ("PR owner/repo#N"); desvincular não muda status. Não é
  versionado. O cabeçalho da tela do grupo mostra os PRs (com status, botão direito de
  GIANO-16: abrir, copiar link, copiar número), "Vincular PR" e desvincular. Excluir o grupo
  apaga os PRs dele.
- **Merge feito → concluir os itens** (GIANO-32): ao lado de um PR do grupo com status
  "Mergeado" (lido do GitHub), o cabeçalho mostra "Concluir N itens" quando há itens com
  aquele PR vinculado (próprio ou do grupo) ainda não concluídos, descartados ou arquivados.
  Com confirmação (lista os códigos), eles vão para "Concluído" num lote só, na revisão aberta
  do projeto. É sempre escolha do usuário: a leitura do status do PR nunca muda item.
- CLI: `giano grupo pr G1 [URL] -p SIGLA [--remover] [--manter-status]` (sem URL, lista os PRs
  do grupo); `giano item pr MERC-3` mostra os do grupo com "(do grupo G1)" e `grupo ver` mostra
  "PR do grupo". MCP: `vincular_pr` aceita `grupo` no lugar de `codigos`.
- Banco: `group_prs` (group_id, url, created_at, state/merged_at/checked_at como em V9) e
  `project_chats.group_id` (V12).
- **Lista, filtro e busca** (GIANO-18.3, app desktop): filtro "Grupo" na lista (um grupo ou
  "Sem grupo") e botão **Agrupar**: seções recolhíveis por grupo (cor, código, nome, progresso
  e "Abrir grupo"), na ordem dos grupos, com os itens sem grupo numa seção própria no fim. O
  filtro de texto da lista e a **busca** (Ctrl K, também na TUI e no CLI) encontram os itens
  pelo nome (ou código `G1`) do grupo: cada palavra buscada deve começar uma palavra do nome;
  o trecho mostra "Grupo G1 · [nome]".
- **Exportar por grupo**: na tela do grupo, "Exportar HTML" (o diálogo começa com os itens do
  grupo selecionados; nele, "Só o grupo…" seleciona os itens de qualquer grupo). CLI:
  `giano export html -p SIGLA --grupo G1` (em vez de `--itens`). (A exportação para o
  Claude em Markdown foi removida no GIANO-30: o chat do projeto a substitui.)
- **Arquivar o grupo** (não gera revisão): sai da barra lateral (fica em "Grupos arquivados",
  recolhido), do filtro, da lista agrupada, da barra de cor da lista e da busca; os itens
  continuam na lista e no grupo (o chip do detalhe mostra "(arquivado)"); a cor fica livre e
  o grupo não recebe itens até ser restaurado. **Automático**: junto com o arquivamento
  automático dos itens (GIANO-4), um grupo de um item arquivado nessa vez é arquivado quando
  todos os itens dele estão arquivados e ao menos um está "Concluído" (toast no app; `giano
  projeto arquivamento --executar` lista os grupos). Um grupo restaurado à mão continua
  restaurado. CLI: `giano grupo arquivar|restaurar G1 -p SIGLA`; `grupo listar` omite os
  arquivados (`--arquivados` os inclui).
- **Citar o grupo no chat** (GIANO-18.4): o `@` do chat também lista os grupos (cor, código,
  nome e quantos itens; `@G1`, `@1` ou parte do nome; os arquivados só com "Mostrar todos"),
  antes dos itens. O grupo citado vira um chip com a cor dele que abre nos itens; ao enviar,
  vai o conteúdo atual dos itens não arquivados do grupo, na ordem do grupo (um item citado
  também à parte vai uma vez só), e uma linha `<grupo codigo="G1" itens="...">nome</grupo>`
  no bloco dos itens citados, para o Claude saber que andam juntos e para o histórico mostrar
  o chip do grupo de novo.
- **Grupos sugeridos pelo Claude** (GIANO-18.4, só no app): "Sugerir grupos" na barra da
  lista roda o Claude Code (`claude -p`, só leitura, no repositório do projeto quando há um
  neste computador) sobre os itens em aberto (nem concluídos, nem descartados, nem
  arquivados) que ainda não estão em grupo, e ele propõe grupos por tema, tags e arquivos
  (nome, objetivo, motivo e itens na ordem de desenvolver; cada item em um grupo só, ao menos
  dois por grupo). Nada é criado sozinho: o usuário ajusta o nome, desmarca itens e aceita
  (cria o grupo, com a descrição proposta) ou descarta cada sugestão. Enquanto o Claude
  trabalha o banco não fica preso; fechar o diálogo cancela.

### Arquivo de itens
- Um item pode ser **arquivado manualmente**: sai da lista normal
  e da exportação HTML, mas continua guardado com todas as características que
  tinha no momento do arquivamento.
- Arquivar e restaurar (voltar para a lista normal) geram revisão, como qualquer alteração.
  O arquivamento é um campo da versão (`archived`), então a lista de qualquer revisão
  antiga continua reproduzível.
- Item arquivado é somente leitura: para editá-lo, restaure-o primeiro.
- Na TUI, `v` alterna entre a lista e o arquivo; `z` arquiva (ou, no arquivo, restaura).
- **Arquivamento automático** (GIANO-4), configurado por projeto (no banco, compartilhado):
  Desativado (padrão), 7 dias, 15 dias, 30 dias, 3 meses (90) ou 6 meses (180). Itens em
  **Concluído** (não Descartado nem Desenvolvido; adendos contam como itens próprios) há
  mais tempo que o prazo são arquivados juntos na revisão aberta (evento "arquivamento
  automático"). O prazo conta de quando o item passou para Concluído
  (editar o texto não reinicia; restaurar um item concluído reinicia a contagem). Roda no app
  desktop ao carregar a lista atual do projeto (abrir o projeto, F5, reconectar, depois da
  checagem do repositório ou do Claude mexer nos itens pelo chat), com uma query só; depois
  de uma alteração feita no próprio app a lista é atualizada no lugar (GIANO-15.3) e não roda
  de novo (o prazo é em dias). Projeto arquivado não arquiva nada. Mudar o prazo não desarquiva; diminuí-lo
  arquiva na próxima rodada. CLI: `giano projeto arquivamento SIGLA [7|15|30|90|3m|180|6m|
  desativado] [--executar]`.

### Adendos
- Quando um item volta do desenvolvimento com problema ou ajustes, crio um **adendo** em vez
  de reescrever o item: o texto original continua intacto.
- O adendo mantém o número do original com um sub-número: `MERC-33.1`, `MERC-33.2`… Pedir
  um adendo de um adendo cria o próximo adendo do original.
- O adendo é um item próprio, gerido de forma independente: título, tipo, prioridade,
  dificuldade, status, tags, corpo, revisões e arquivamento são dele. Posso concluir ou
  arquivar o original e deixar só o adendo na lista.
- Criar um adendo gera revisão ("MERC-33.1 criado (adendo de MERC-33): …"). Um item com
  adendos (mesmo arquivados) não pode ser excluído.
- Na exportação HTML posso escolher só o adendo (`--itens 33.1`); ele sai com a referência
  ao original (código, título, status) e o texto do original recolhido. Se o original
  também estiver no documento, os dois se ligam por links. Original arquivado aparece só
  como referência, sem o texto.
- Na TUI, `d` cria um adendo do item selecionado (começa como Ajuste, com prioridade,
  dificuldade e tags do original); no editor, `ctrl+o` mostra o original.

### Lista de itens no app desktop (GIANO-24, GIANO-25, GIANO-26)
- **Botões flutuantes**, da esquerda para a direita: "Atualizar repositório" (o mesmo
  "Atualizar e verificar" da tela Repositório: pull, resumo do Claude e o painel da
  verificação no fim; mostra que está rodando e não dispara duas vezes; sem pasta do
  repositório neste computador, abre a tela Repositório para vinculá-la), "Novo chat" (a
  tela de chat com uma conversa nova) e "Novo item". Exportar HTML fica no menu e no atalho `X`.
- **Filtros**: só o campo de texto e um ícone de filtro que abre um painel com Tipo,
  Status, Prioridade, Dificuldade, Tag, Grupo, PR mergeado, Ocultar
  concluídos/descartados e Agrupar por grupo (seções); o ícone mostra quantos estão
  ativos, e o painel tem "Limpar filtros".
- **Detalhe do item** (na lista e na tela do grupo): o grupo do item em destaque abaixo do
  título (cor, código, nome; clicar abre o grupo); os dados numa linha e as tags na linha
  de baixo; Arquivar/Restaurar só com ícone, ao lado da lixeira (`Z`). A largura do painel
  é ajustável arrastando a borda esquerda (mínimo e máximo; guardada neste computador, a
  mesma na lista e no grupo).
- **Editor do item**: mostra o grupo e os PRs (próprios e do grupo, com o status do
  GitHub), só leitura; clicar abre o grupo ou o PR. Um item existente abre com o texto
  renderizado; "Escrever" ou um duplo clique no texto passa a editar. Item novo e adendo
  abrem editando. Modos: Escrever e Visualizar.

### Revisões da lista (requisito central)
- **Revisões são marcos** (GIANO-23): o projeto tem sempre uma revisão aberta, e toda
  alteração (criar, editar, excluir, mudar status, prioridade ou tags, arquivar, restaurar,
  adendos, PRs, chat, verificação do repositório, arquivamento automático) entra nela.
- Uma edição entra na revisão apenas ao ser salva, nunca a cada tecla. Salvar sem
  mudança real não muda nada.
- A revisão aberta só fecha em quatro casos:
  1. **Virada do dia**: na primeira alteração (ou ao carregar o projeto) num dia local
     posterior ao da abertura da revisão aberta: com alterações, ela fecha datada da última
     alteração com o resumo "Alterações de DD/MM/AAAA" e outra abre; vazia, só recomeça a
     contagem do dia. A checagem vai na mesma transação, sem consulta a mais.
  2. **Exportação** HTML: as marcações entram na revisão aberta e ela fecha como
     "Exportação HTML"; o arquivo mostra o número dela. Sem nenhuma
     alteração, vale a última revisão fechada e nada é criado.
  3. **Fechamento manual** (desktop ou `giano revisao fechar`), com resumo opcional.
  4. **Versão nova** (`giano versao nova` / Configurações → Versão): fecha como
     "Versão X.Y.Z" no projeto do repositório lançado.
- A numeração das revisões é sequencial por projeto (Rev. 1, 2, 3…). Cada revisão
  guarda data/hora, um resumo e uma linha por item alterado
  (ex.: "MERC-12: prioridade Alta → Média").
- **Eventos do item** (`item_events`): cada alteração grava um evento (criado, status de →
  para, arquivado, restaurado, editado), com data/hora, origem (manual, chat, PR,
  exportação, arquivamento automático, verificação do repositório, CLI) e a revisão, mesmo
  quando a versão da revisão aberta é reescrita ou desfeita. É o que a linha do tempo mostra.
- Implemente com **versionamento temporal, só por inserção** (append-only):
  - `items` guarda a identidade estável (id, project_id, numero)
  - `item_versions` guarda o conteúdo, com `rev_inicio` e `rev_fim`
    (rev_fim NULL = versão vigente)
  - Uma alteração fecha a versão vigente (`rev_fim = N+1`) e insere a nova
    (`rev_inicio = N+1`). Excluir apenas fecha a versão vigente.
  - A lista na revisão N é composta pelas versões com
    `rev_inicio <= N AND (rev_fim IS NULL OR rev_fim > N)`
  - As tags ficam ligadas à versão do item, não ao item.
  - Cada alteração roda numa única transação.
- **Uma revisão tem N alterações**:
  - **Revisão aberta**: toda alteração, de qualquer tela ou computador, entra nela. Só uma
    aberta por projeto, e ela é sempre a última; `giano revisao abrir` continua aceito (mostra
    a aberta ou abre uma). Ao fechar, ela recebe a data do fechamento; uma revisão sem
    alterações é descartada.
  - A revisão guarda só o **estado final** de cada item: alterar o mesmo item de novo
    reescreve a versão daquela revisão, e um item que volta ao que era sai da revisão.
  - Cada revisão tem uma linha por item alterado (`revision_changes`, ex.:
    "MERC-12: prioridade Alta → Média"), mostrada no histórico e no HTML.
- **Linha do tempo do item** (app desktop, GIANO-12): no detalhe do item, a seção
  "Linha do tempo" (recolhida por padrão; só consulta o banco quando aberta) lista os
  eventos do item, sem diff: número da revisão, data/hora, a origem ("pelo chat", "pelo
  PR"...) e o que mudou em poucas palavras ("Criado", cada passo "Status Aberto → Em
  desenvolvimento", "Arquivado", "Restaurado", "Editado" uma vez por revisão). Revisões
  antigas, sem eventos, continuam vindo das versões ("Excluído" também). Os PRs
  vinculados entram pela data da vinculação, sem revisão; a data de controle (sem data de
  alteração) fica de fora. Clicar no número abre a lista naquela revisão.
- **Por padrão a TUI mostra sempre a última revisão.** Posso escolher uma revisão
  anterior, que aparece em modo somente leitura, com indicação clara no cabeçalho
  (ex.: "Rev. 9 de 14 — somente leitura").
- Quero ver as diferenças entre duas revisões: itens adicionados, removidos e alterados,
  com os campos que mudaram.

### Anotações rápidas (para reuniões)
- Captura rápida acessível de qualquer tela com um atalho global, e também pelo
  terminal com `giano nota "Nome da reunião" [--projeto SIGLA]`.
- Cada anotação tem: **data** (padrão hoje, editável), **nome** para identificação,
  projeto opcional e corpo em Markdown livre.
- Salvamento automático enquanto digito: não posso perder nada no meio de uma reunião.
- Status: Pendente / Processada / Arquivada.
- A partir de uma anotação, posso criar um ou mais itens de melhoria. O item guarda o
  vínculo com a anotação de origem.
- As anotações não fazem parte da lista versionada, portanto não geram revisões.

### Exportação HTML
- `giano export html --projeto SIGLA [--rev N]` (padrão: última revisão), também
  disponível na TUI para a revisão que estiver sendo exibida.
- Um arquivo HTML **autocontido** (CSS inline, sem dependências externas), legível e
  adequado para impressão, pensado para enviar a outras pessoas.
- Conteúdo:
  - cabeçalho com nome do projeto, número e data da revisão
  - sumário com links internos para os itens
  - itens agrupados por tipo, com etiquetas de prioridade, dificuldade, status e tags
  - corpo renderizado do Markdown, com destaque de código
  - seção opcional "Alterações nesta revisão"
- Nome do arquivo: `giano_<SIGLA>_rev<N>_<AAAA-MM-DD>.html`, numa pasta de exportação
  configurável.
- Opção "marcar como Em desenvolvimento" (desmarcada por padrão; CLI
  `--em-desenvolvimento`): ao exportar a última revisão, os itens selecionados com status
  Aberto, Em análise ou Aprovado passam a "Em desenvolvimento" (uma revisão por item;
  concluídos, descartados e os que já estão em desenvolvimento ficam como estão). O
  arquivo mostra a lista como estava antes da mudança. Se o arquivo não puder ser
  gravado, nenhum status muda.
- Opção "gravar a data de controle" (marcada por padrão no app desktop e na CLI;
  `--sem-data-controle` desliga): os itens exportados recebem a data de hoje como data de
  controle, em qualquer revisão exportada, sem gerar revisão. Projeto arquivado não muda.
  Se o arquivo não puder ser gravado, nenhuma data muda.
- Itens selecionados na lista (app desktop): com itens marcados, "Exportar HTML" (X) abre
  com só eles selecionados, e "Gerar HTML" na barra da seleção (Shift+X) apenas gera o
  arquivo desses itens, sem abrir as opções: não muda status nem data de controle (a seção
  de alterações, como sempre, só fala dos itens do arquivo).

### Repositório do projeto e verificação com o Claude (app desktop)
Só no app desktop (a TUI está congelada). Tela "Repositório" de cada projeto, na barra lateral.

**Vínculo com o repositório**
- Um projeto pode ser vinculado a um repositório local. Como o banco pode ser compartilhado
  (Turso) e a pasta muda de computador para computador, o vínculo tem duas partes:
  - no banco (compartilhado): `projects.repo_remote`, a URL do remote git, opcional
    (migração V6 em `migrations.py` e `migrations.rs`). Serve para outro computador saber
    que o projeto tem repositório e pedir a pasta local;
  - no `config.json` (por computador): a pasta local de cada projeto, pela sigla
    (`"repo.MERC": "C:\\dev\\mercurio"`), como o `export_dir`. Mudar a sigla do projeto
    leva a chave junto (neste computador).
- Escolher uma subpasta vincula a raiz do repositório. O app detecta se a pasta é um
  repositório git (branch, upstream, remote, arquivos não commitados). O botão
  "Atualizar e verificar" só aparece quando é. Desvincular vale só para o computador.
- **Referência a arquivos**: no Markdown do item, `` `src/foo.rs:42` `` (só quando o arquivo
  existe no repositório) ou `[texto](repo:src/foo.rs#L42)` vira um link que abre o arquivo
  no editor, na linha. Editor: `editor` no `config.json` (Configurações), senão VS Code ou
  Zed se instalados, senão o programa padrão. Caminhos fora da pasta são recusados. As
  referências também ajudam a verificação: um item que cita `foo.rs` e um pull que mexe em
  `foo.rs` têm uma ligação forte. (A exportação HTML não transforma esses links.)

**Atualizar e verificar**
1. Anota o HEAD atual e roda `git pull --ff-only`. Se a pasta tem mudanças locais ou o pull
   não é fast-forward, mostra o erro do git e não força nada; posso verificar sem atualizar.
2. Intervalo analisado: **desde a última verificação** do projeto (último commit verificado),
   não só o último pull. Assim um pull feito pelo terminal também é analisado. Sem commits
   novos: "Nenhum commit novo desde a verificação de DD/MM/AAAA HH:MM". Se o último commit
   verificado não está no histórico (outro branch, histórico reescrito), vale o que o pull
   trouxe; sem nada disso (primeira verificação), os 20 commits mais recentes. No máximo
   50 commits por verificação (os mais recentes).
3. Antes do Claude, uma ligação determinística: commits que citam o código do item na
   mensagem (`MERC-33`, `MERC-33.1`) entram como "citado no commit".
4. O Claude recebe o intervalo de commits e a lista de itens (não arquivados e não
   descartados, inclusive os concluídos) e devolve um JSON:
   ```json
   {
     "resumo": "markdown do que foi feito",
     "itens": [
       { "codigo": "MERC-33.1", "relacao": "resolve | avanca | relacionado",
         "justificativa": "...", "commits": ["abc123"], "arquivos": ["src/foo.rs"] }
     ],
     "sem_item": ["mudanças que não correspondem a nenhum item"]
   }
   ```
5. **O Claude nunca altera itens.** Ele recebe a lista no prompt, não tem acesso ao `giano`
   e só lê o repositório (`Read`, `Grep`, `Glob`, `git log/diff/show`). Quem grava é sempre
   o app, quando eu clico.
- Chamada: **Claude Code CLI** em modo não interativo, rodando na pasta do repositório:
  `claude -p … --output-format json --json-schema … --permission-mode dontAsk
  --allowedTools Read,Grep,Glob,Bash(git log/show/diff *) --disallowedTools Edit,Write,…
  --max-turns 40`, com o pedido pela entrada padrão. Usa a minha assinatura e abre arquivos
  e diffs quando precisa. O executável vem de `claude_path` no `config.json`
  (Configurações), senão do PATH ou das pastas dos instaladores; se não houver, o app avisa.
  Leva de 30 s a alguns minutos (limite de 15): mostra o passo, pode ser cancelada e não
  prende o banco (dá para usar o Giano enquanto isso).
- Cada verificação fica guardada no banco (`repo_checks`: projeto, commit inicial e final,
  data, resumo e o JSON do resultado), visível nos outros computadores e consultável depois.

**Resultado na tela**
- Painel "Verificação" com o resumo em Markdown, os itens atingidos (código, relação,
  justificativa, commits, arquivos) e as mudanças sem item. A tela "Repositório" lista as
  verificações anteriores; cada uma reabre o painel.
- Todo código de item, na lista ou dentro do texto do resumo, é um link: clicar abre o
  mesmo menu de status da tecla `S` ("Mudar status de MERC-33.1"). Quando o Claude diz
  "resolve", "Concluído" aparece destacado como sugestão ("avanca": Em desenvolvimento),
  nunca aplicado sozinho.
- As mudanças de status feitas a partir de uma verificação entram na revisão aberta do
  projeto, com a origem "pela verificação do repositório" nos eventos.
- GitHub: não é necessário (o `git` local faz o pull com as minhas credenciais). A URL do
  remote (GitHub, GitLab ou Bitbucket) só serve para abrir os commits no site, sem API.
- CLI: sem comando novo por enquanto; a migração V6 vai para os dois lados para o CLI não
  quebrar no banco compartilhado.

### Chat do Claude por projeto (app desktop)
Só no app desktop. Hoje eu saio do Giano e vou para o Claude para criar e mexer em itens.
Com o chat dentro do Giano, faço isso dentro do projeto, citando os itens diretamente, e o
Claude trabalha no repositório vinculado ao projeto.

**O que é um chat**
- Um chat é uma **sessão do Claude Code**, identificada pelo `session_id`. O Claude Code
  guarda cada sessão em `~/.claude/projects/<pasta codificada>/<session_id>.jsonl`. Isso
  vale para o CLI e para a aba Code do app do Claude, e qualquer sessão pode ser retomada
  com `claude --resume <id>`. As conversas do claude.ai (web) não ficam no computador e
  não entram.
- O Giano não copia a conversa para o banco. O conteúdo é lido do `.jsonl`, só as
  mensagens de usuário e de assistente e as chamadas de ferramenta. O formato é interno
  do Claude Code: o resto é ignorado e uma linha que não se entende não derruba a tela.

**Chats do projeto**
- Cada projeto tem a sua lista de chats. Só entram os que eu digo: chats de outros
  projetos não aparecem.
- **Chat novo pelo Giano**: roda na pasta do repositório do projeto (`repo.<SIGLA>` do
  `config.json`) e já nasce vinculado. Sem repositório vinculado neste computador, o
  botão pede para vincular primeiro. O Claude recebe uma instrução extra
  (`--append-system-prompt`): o projeto (sigla e nome), que os itens são `SIGLA-n` /
  `SIGLA-n.m`, e que ele gerencia os itens pelo `giano` (skill `giano` / CLI).
- **Vincular um chat que já existe**: "Adicionar chat" lista como sugestão as sessões da
  pasta do repositório que ainda não estão em nenhum projeto (título, data da última
  mensagem, primeira mensagem). Eu marco as que entram. "Outras pastas…" mostra as
  sessões de todas as pastas, para casos fora do repositório (ex.: um worktree).
- Um chat pertence a um projeto só. Desvincular tira o chat da lista e não apaga a sessão
  do Claude Code. Renomear muda só o título no Giano.
- **Arquivar um chat** (GIANO-21): só visualização no Giano, a sessão do Claude Code (o
  `.jsonl`) e o processo não mudam. Pelo botão direito do chat na barra lateral ou pelo
  botão no cabeçalho do chat aberto; Ctrl/Shift+clique seleciona vários. Um chat ainda
  trabalhando (respondendo ou com tarefa em segundo plano) pede confirmação. A barra mostra
  os ativos e, no fim, "Arquivados (N)" recolhível, em cinza. Um arquivado abre
  normalmente; enviar uma mensagem nele o desarquiva (ou "Desarquivar"). A tela do grupo
  continua mostrando o chat do grupo arquivado. "Adicionar chats" mostra a sessão
  arquivada deste projeto com "Desarquivar". Coluna `project_chats.archived_at` (V13,
  NULL = ativo), não versionada; arquivar/desarquivar vários = um `UPDATE`.
- **Largura da barra de chats** (GIANO-20): arrastar a borda direita (180 px até metade da
  janela, no máximo 480 px), duplo clique volta a 256 px, setas ←/→ com a alça focada; fica
  guardada por computador (`localStorage`).
- **Onde fica o vínculo**: no banco (compartilhado), tabela `project_chats` (migração V7
  em `migrations.py` e `migrations.rs`): projeto, `session_id`, título, computador,
  pasta, criado em, última atividade. Num banco Turso, outro computador vê que o chat
  existe ("Chat de <computador>"), mas não pode abrir nem continuar: a conversa só existe
  no computador onde foi feita.

**A conversa**
- Tela "Chat" do projeto, na barra lateral, com a lista de chats (mais recente primeiro)
  e a conversa ao lado.
- Chamada: o Claude Code CLI em modo streaming, na pasta do chat:
  `claude -p --input-format stream-json --output-format stream-json --verbose
  [--resume <id>] --append-system-prompt …`. É o mesmo protocolo do Agent SDK. Usa a
  minha assinatura do Claude Code e as mesmas ferramentas, skills e configurações que eu
  uso fora do Giano. O processo fica aberto enquanto o chat está aberto, é encerrado ao
  fechar o chat ou o app, e é retomado com `--resume` na próxima mensagem. Fica num
  módulo próprio (`claude_session.rs`), separado do `claude_cli.rs` da verificação.
- A resposta aparece enquanto é escrita. O Markdown é desenhado pelo `render_markdown`.
  As chamadas de ferramenta ficam recolhidas (nome e resumo; abrir mostra entrada e
  resultado). Botão "Parar" interrompe a resposta. Mostra o custo e os tokens do turno
  quando o CLI informa.
- **Permissões**: quando o Claude pede para usar uma ferramenta, o Giano mostra um diálogo
  "Permitir / Negar / Sempre neste chat". Usa a mensagem de controle de permissão do
  protocolo (`--permission-prompt-tool stdio`). Seletor de modo por chat, como no Claude
  Code: **Auto** (padrão de um chat novo: o modo automático do Claude Code, que decide
  sozinho o que é seguro sem perguntar a cada ação), Perguntar, Aceitar edições ou
  Planejar. As opções do seletor mostram o nome e uma frase sobre o modo. As ferramentas do Giano
  (servidor MCP, abaixo), `giano item …` e `giano itens` (via Bash/PowerShell) são
  liberados sem perguntar.
- Detalhes da etapa 1: o processo de um chat fica aberto enquanto ele está na tela; abrir
  outro chat ou sair da tela o encerra (no fim da resposta, se estiver respondendo), e a
  próxima mensagem o retoma com `--resume`. Um chat novo nasce com `--session-id` (o
  vínculo é gravado antes da resposta). "Sempre neste chat" segue a sugestão do Claude Code (uma regra para o comando
  ou o modo Aceitar edições). Aprovar um plano volta o modo para Auto (o padrão).
- **Modelo do chat** (GIANO-29): ao lado do modo de permissão, um seletor mostra o modelo
  em uso (o que o Claude Code informa no início e a cada troca) e deixa trocá-lo a qualquer
  momento fora de uma resposta (durante a resposta fica desativado): com o processo aberto,
  vai como `set_model`, sem reiniciar; a escolha fica guardada no chat
  (`project_chats.model`, migração 0015) e o processo seguinte começa com `--model` (também
  com `--resume`). Um chat novo começa com o padrão ou com o modelo escolhido antes da
  primeira mensagem. A lista vem do Claude Code (resposta ao `initialize`), com "Padrão";
  sem processo aberto ainda, os apelidos Padrão, Opus, Sonnet e Haiku. Quando o modelo das
  respostas muda no meio da conversa, ela mostra uma linha discreta "Modelo: X" (ao vivo e
  no histórico). Fora: esforço de raciocínio e o modelo do `claude -p`.
- **Perguntas do Claude** (GIANO-28): o `AskUserQuestion` é liberado e chega como um
  pedido de permissão (`can_use_tool`, em qualquer modo). No lugar do cartão de permissão,
  o chat mostra as perguntas (cabeçalho, texto, opções com descrição), de escolha única
  (rádio) ou múltipla (caixas), sempre com "Outro" (texto livre, que se soma às escolhas
  da múltipla). "Responder" (Enter) fica ativo com todas respondidas; os números escolhem a
  opção da pergunta atual. A resposta vai como `allow` com o input original mais
  `answers` (pergunta → resposta; várias escolhas unidas por ", "). "Dispensar" nega com
  "O usuário preferiu não responder: continue sem essas respostas ou pergunte no texto."
  A pergunta continua pendente ao trocar de chat. Na conversa (ao vivo e no histórico)
  fica um bloco "Pergunta" com as perguntas e as respostas (ou "sem resposta"), fora do
  painel de comandos. O `claude -p` da verificação continua sem perguntas.
- **A mesma sessão em dois lugares** (no Giano e no app do Claude ao mesmo tempo) pode
  embaralhar a conversa. Se o `.jsonl` mudou por fora desde a última leitura, o Giano
  recarrega e avisa antes de enviar.
- Se o Claude Code não está instalado, mostra a mesma mensagem da verificação
  (`claude_path` em Configurações).

**Itens no chat**
- **Citar**: no campo da mensagem, `@` abre um autocomplete dos itens do projeto (código e
  título; aceita `@33`, `@MERC-33.1` ou parte do título). A lista traz só os itens em
  aberto (nem concluídos, nem descartados, nem arquivados); quando a busca também combina
  com outros, a última opção "Mostrar todos" (setas + Enter, ou o mouse) traz todos, os
  arquivados sinalizados, só até fechar aquele `@`; sem nenhum em aberto ela aparece como
  "Nenhum item em aberto — Mostrar todos". O item citado vira um chip. Ao
  enviar, o Giano coloca o conteúdo atual do item (código, tipo, status, prioridade, tags
  e texto) junto da mensagem, para o Claude não precisar buscar. Na barra de itens
  selecionados, "Citar no chat" leva os itens para o chat aberto do projeto. `@` também cita um grupo
  inteiro (veja "Grupos de itens").
- **Campo da mensagem**: Enter envia, Shift+Enter quebra a linha. Ctrl+Enter quebra a
  linha continuando listas (GIANO-11): numa linha `1. ` / `1) ` a nova começa com o próximo
  número (`2. `), numa `- ` / `* ` / `+ ` com o mesmo marcador, mantendo a indentação.
  Ctrl+Enter numa linha que só tem o marcador apaga o marcador (sai da lista).
- **Desenvolver em novo chat** (GIANO-3): no detalhe do item (e na barra de seleção, com
  um item só selecionado), abre um chat novo do projeto com o nome "<código> — <título>" e
  já envia o item citado com o pedido de desenvolvê-lo: criar antes uma branch nova a
  partir da `main` atualizada (nome do código e do título, ex.
  `giano-3-desenvolver-em-novo-chat`; nunca direto na `main` nem na branch atual; com
  alterações não commitadas, parar e perguntar), passar o item para "Em desenvolvimento",
  rodar os testes, commitar e, ao abrir o PR, vinculá-lo com `vincular_pr`. Só aparece em
  item editável (última revisão, não arquivado); sem pasta do repositório neste
  computador (ou sem Claude Code) mostra o aviso e não cria o chat. O texto que eu estava
  escrevendo no chat aberto continua no campo.
- **Links**: todo código de item na conversa (`MERC-33`, `MERC-33.1`) vira link que abre
  o item. Itens arquivados abrem também, marcados como arquivados.
- **Alterações**: o Claude lê e altera itens pelas ferramentas do Giano, um servidor MCP
  que só enxerga o projeto do chat: `listar_itens` (filtros por status, tipo, tag, texto
  e arquivados), `ver_item`, `criar_item`, `editar_item` (só os campos informados),
  `mudar_status` (vários itens), `criar_adendo`, `arquivar`, `restaurar` e `vincular_pr`
  (passa para Desenvolvido). Não há excluir. Valores em português (`em-analise`, `alta`,
  `ajuste`) ou os guardados; códigos `MERC-12`, `MERC-12.1` ou só `12`. Item de outro
  projeto é recusado.
- As alterações do chat entram na revisão aberta do projeto (como qualquer outra), com a
  origem "pelo chat" nos eventos dos itens.
- Na conversa, as chamadas aparecem como "Giano · criar item" com o resultado em uma
  linha ("MERC-12 criado.", "MERC-3 → Aprovado."); o rodapé da resposta diz em que
  revisão entraram, e a lista de itens recarrega só quando algo mudou.
- O `giano` (CLI e skill) continua liberado no chat, mas as instruções do chat mandam o
  Claude usar as ferramentas. Fora do Giano (Claude Code no terminal), registrar o
  servidor MCP globalmente fica para depois.

**Etapas**
1. **Feita.** Chat básico: tela, chat novo na pasta do repositório, retomar, streaming,
   parar, ferramentas recolhidas, permissões, tabela `project_chats` (V7). Vieram junto:
   renomear e desvincular, links nos códigos dos itens e recarregar a lista depois de uma
   resposta que usou o `giano`.
2. **Feita.** Vincular chats existentes: botão "Adicionar chats" na lista de chats (e no
   chat vazio). "Do repositório" lista as conversas da pasta do repositório e das pastas
   dentro dela (um worktree em `.claude/worktrees/...`); "Outras pastas…" lista as de todas
   as pastas (as 300 mais recentes), com filtro por título, mensagem ou pasta. Cada uma
   mostra o título que o Claude Code deu (ou o renomeado no app do Claude), a data da última
   mensagem, o começo da primeira mensagem e a pasta, quando não é a do repositório.
   Conversas já vinculadas aparecem desabilitadas ("no projeto X"). Ao adicionar, o chat
   guarda o título e a data da conversa e abre com o histórico. Sessões vazias e as das
   verificações antigas do "Atualizar e verificar" não aparecem; a verificação agora roda
   com `--no-session-persistence` (não cria sessão).
3. **Feita.** Itens no chat. `@` no campo da mensagem abre a lista dos itens do projeto
   (por número `@33` / `@33.1`, código ou parte do título, sem acentos; setas e Enter/Tab
   escolhem, Esc fecha). O `@...` vira o código no texto e o item vira um chip acima do
   campo (o ✕ tira). "Citar no chat" na barra de itens selecionados
   leva os itens como chips para o chat do projeto (o último aberto nele). Ao enviar, o
   conteúdo atual de cada item (o mesmo do "Copiar") vai no fim da mensagem, num bloco
   `<giano-itens>`; na conversa o bloco não aparece, só chips com os códigos (clicar abre o
   item). Dá para enviar só itens, sem texto. A tela de Chat volta ao último chat aberto
   do projeto.
4. **Feita.** Servidor MCP do Giano e revisão por resposta. O servidor é o próprio
   executável do app com `--mcp --project <id> --chat <id>` (sem janela, usando o
   giano-core); o chat o passa ao Claude Code com `--mcp-config` (um arquivo
   `giano-mcp/chat-<id>.json` na pasta temporária) e libera `mcp__giano`. O processo
   recebe pelo ambiente o banco que o app está usando (`GIANO_DB`, ou
   `GIANO_TURSO_URL`/`GIANO_TURSO_TOKEN` com Turso; o token nunca vai na linha de
   comando). Os resultados das ferramentas que alteram itens dizem a revisão
   (`revisao`, `revisao_do_chat`); o app lê isso da conversa e fecha a revisão do chat.
5. **Feita (GIANO-8).** Painel de comandos à direita da conversa, só do chat aberto.
   **Em execução** no topo, abertos: descrição (a `description` que o Claude dá ao
   comando, senão o comando), tempo decorrido, o comando inteiro e a saída quando há.
   **Finalizados** embaixo, uma linha cada (ícone de sucesso / erro / interrompido / sem
   aviso, duração, "2º plano"), que abre com um clique. Mais recentes primeiro. "Ver na
   conversa" rola até a chamada, abre e a destaca. Filtro "Shell" (Bash/PowerShell, padrão)
   ou "Todas" as ferramentas; o painel recolhe numa faixa (com o número de comandos
   rodando). Filtro e painel aberto/recolhido ficam salvos (`localStorage`).
   - **Segundo plano** (`run_in_background`): o resultado da ferramenta chega na hora
     ("Command running in background with ID: x. Output is being written to: ….output"),
     e o comando continua em "Em execução" até o Claude Code avisar o fim — no stream,
     `system/task_started` e `system/task_notification` (status, resumo, duração), mesmo
     depois do fim da resposta; no `.jsonl`, uma mensagem `<task-notification>` com
     `<tool-use-id>` e `<status>`. A saída vem do arquivo `.output` da tarefa (os últimos
     16 KB, relidos a cada 2 s enquanto roda; só arquivos `…\tasks\*.output`). Comandos
     normais não têm saída parcial no protocolo: a saída aparece quando terminam.
   - Depois do aviso, o Claude Code responde sozinho (um turno novo, sem mensagem minha):
     o chat fica "respondendo" a partir do `system/init` desse turno.
   - Sair do chat com um comando em segundo plano rodando não encerra o processo: ele fica
     até a resposta ao último aviso (o Claude Code também espera as tarefas antes de sair),
     e o chat reaberto continua a vê-los e pode ser continuado.
   - Chat reaberto: a lista vem do `.jsonl` (horários das linhas para as durações). Uma
     tarefa sem aviso de fim e sem processo aberto fica "sem aviso de término".

- CLI: sem comando novo. A migração V7 vai para os dois lados para o CLI não quebrar no
  banco compartilhado. A etapa 4 não muda o banco.

### Atualizar o Giano a partir do próprio código (app desktop, GIANO-6)

Para desenvolver o Giano pelo chat do Giano: compilar, fechar o app e abrir a versão nova,
de volta ao mesmo chat. Só aparece no projeto cujo repositório, neste computador, é o
código do Giano (`desktop/src-tauri/tauri.conf.json` com `app.giano.desktop`).

- **Build:** `npm run tauri build -- --no-bundle` em `desktop/` (só o executável, sem
  instaladores). Cada executável sabe qual build é: `giano-desktop --versao` imprime
  versão, commit (`+` com mudanças não commitadas) e data da compilação (vem do
  `build.rs`); Configurações mostra o do app aberto.
- **Troca do executável:** o app é um arquivo só. O Windows não deixa sobrescrever um exe
  em uso, mas deixa renomear: antes do build, o `target/release/giano-desktop.exe` em uso é
  renomeado (`giano-desktop.em-uso-N.exe`); para instalar, o exe aberto vira
  `giano-desktop.old-N.exe` e o build novo é copiado no lugar dele. Se falhar a cópia ou a
  abertura, o antigo volta. As sobras são apagadas depois.
- **Onde fica:** por cima do exe aberto; se o app roda da pasta do build (`target/`), vai
  para `%LOCALAPPDATA%\Programs\Giano\giano-desktop.exe` (e daí em diante o build não trava
  mais o app).
- **Reinício:** o app abre o exe novo com `--aguardar-pid <pid> --projeto <id> --chat <id>
  --modo <modo> [--mensagem <texto>] --atualizado` e fecha (os chats são encerrados). O
  novo espera o antigo sair, apaga as sobras, abre o projeto e o chat (com o mesmo modo de
  permissão), envia a mensagem, se houver, e avisa "Giano atualizado: <build>". Recusado
  com um chat respondendo, uma verificação do repositório ou um build em andamento.
- **A CLI junto (GIANO-27):** depois de instalar o exe e antes de reabrir, se a CLI `giano`
  deste computador foi instalada com `uv tool` (`uv tool list` tem `giano`), ela é
  reinstalada do mesmo código: `uv tool install <repositório> --python 3.12 --reinstall`
  (sem janela de console, com limite de tempo). Nunca bloqueia: sem uv ou com erro, o app
  atualiza assim mesmo e, ao reabrir, avisa o motivo e o comando para rodar à mão (com
  "Copiar comando"); deu certo, o aviso diz "Giano atualizado: <build>. CLI atualizada."
  O `npm run tauri dev` não reinstala nada.
- **Pelo chat (fluxo A):** o servidor MCP oferece `preparar_build_giano` (libera o exe em
  uso e diz o comando e a pasta) e `reiniciar_giano` (`mensagem_ao_voltar` opcional). O
  Claude roda o build; se falhar, o erro fica na conversa e nada fecha. `reiniciar_giano`
  não fecha nada: o resultado leva `reinicio_giano`, que o app lê e, quando a resposta
  termina, mostra no chat "Build novo do Giano pronto… [Reiniciar o Giano] [Agora não]".
- **Pela tela Repositório (fluxo B):** "Atualizar o Giano a partir deste código" mostra o
  build aberto e o da pasta; "Compilar e reiniciar" roda o build com a última linha da saída
  (cancelável), pede confirmação e reinicia; "Reiniciar com o build pronto" pula o build.
- Sempre há confirmação antes de fechar (no chat, o próprio botão; com o editor de item
  aberto, um diálogo avisa que o não salvo se perde).

### Versões e releases do GitHub (GIANO-19)

A release do GitHub (exe portátil + instaladores NSIS e MSI, `.github/workflows/release.yml`)
sai **só do push de uma tag de versão** `vX.Y.Z`, não de cada push na `main`.

- **Versão do app:** a mesma em `desktop/src-tauri/tauri.conf.json`, `desktop/package.json`
  (+ `package-lock.json`), `desktop/Cargo.toml` (`[workspace.package]`, + `Cargo.lock`) e
  `pyproject.toml` (+ `uv.lock`). `giano-desktop --versao` mostra versão e commit.
- **Workflow:** `on: push: tags: ['v*']` (e `workflow_dispatch` com a tag, para gerar de novo).
  Falha se a tag não for `v` + a versão de todos os arquivos (`release.py conferir`) ou se o
  `--versao` do build não tiver a versão e o commit da tag. Roda `cargo test -p giano-core`
  antes do build. Título "Giano desktop vX.Y.Z", notas geradas pelo GitHub a partir da tag
  `v*` anterior, `--latest`.
- **Configurações → Versão → "Gerar nova versão"** (só quando um projeto tem o repositório
  do Giano configurado neste computador): o diálogo faz `git fetch`, mostra a versão atual,
  a última tag `v*`, os commits desde ela e o tipo **Correção / Melhoria / Grande**
  (patch / minor / major) com a próxima versão (editável). Bloqueia, sem fazer nada, quando a
  branch não é `main`, há alterações não commitadas, a `main` está atrás ou à frente do
  `origin/main`, a versão nova não é maior que a atual ou a tag já existe (local ou remota).
  Confirmado: grava a versão nos arquivos, commit `Versão X.Y.Z`, tag anotada
  `vX.Y.Z` e `git push --atomic origin main vX.Y.Z` (ou vão os dois, ou nenhum). Se o push
  falhar (ex.: `main` protegida), o commit e a tag locais são desfeitos e o erro do git é
  mostrado. No fim: links para o workflow e para a release, e um toast.
- **Voltar para a main** (GIANO-33): em outra branch ou com a `main` atrás do `origin/main`, e
  **sem alterações locais**, o diálogo oferece "Voltar para a main e atualizar" (`git checkout
  main` + `git pull --ff-only`, comando `release_to_main`) e confere tudo de novo (o plano
  inteiro, com `git fetch`) antes de deixar gerar. Com alterações locais continua recusando e
  explica que é preciso commitar ou descartá-las. CLI: `giano versao nova --voltar-main`.
- **Acompanhar o CI** (GIANO-31, só no app): depois do push, o Giano acompanha o run do
  workflow de release do commit `Versão X.Y.Z` com o `gh` do computador (`gh run list
  --workflow release.yml --commit <sha>`, a cada 20 s, sem segurar o banco; comando
  `release_ci`), no diálogo e, fechado ele, em segundo plano (Configurações mostra que está
  acompanhando). **Sucesso:** oferece atualizar este Giano para a versão nova na hora (compila
  o repositório na tela Repositório e reinicia, com confirmação — é o build que muda a versão
  mostrada). **Falha:** mostra o que falhou ("job › etapa") e o final do log (`gh run view
  --log-failed`) e oferece "Corrigir no chat": um chat novo do projeto do repositório com o
  link do run, o que falhou e o final do log no prompt (branch nova, PR, sem mexer na tag).
- **CLI:** `giano versao ver`, `giano versao nova [correcao|melhoria|grande] [--versao X.Y.Z]
  [--sim] [--voltar-main] [--repo PASTA]` (mesmas regras) e `giano versao conferir vX.Y.Z`.
- As releases/tags antigas `desktop-<data>-<commit>` (GIANO-10) ficam como histórico; a
  primeira `vX.Y.Z` passa a ser a Latest.

## Interface (TUI)
- Barra lateral com os projetos; área principal com a tabela de itens (ordenável e
  filtrável por tipo, status, prioridade e tag); painel de pré-visualização Markdown
  do item selecionado.
- Editor de item: campos estruturados + TextArea com destaque de Markdown e alternância
  editar/visualizar.
- Tela de anotações rápidas com lista e editor.
- Busca textual nos itens e nas anotações (use SQLite FTS5).
- Atalhos sugeridos (todos visíveis no rodapé):
  - `n` novo item, `e` editar, `del` excluir (com confirmação)
  - `/` buscar, `f` filtros, `r` revisões, `x` exportar HTML
  - `a` anotações, `ctrl+n` anotação rápida em qualquer tela
  - `p` projetos, `q` sair

## Qualidade
- Testes pytest cobrindo sobretudo a lógica de revisões: reconstrução da lista em
  qualquer revisão, exclusão, edição sem mudança, diff entre revisões, além das
  exportações.
- Separe as camadas: banco/repositório, serviços (regras de revisão e exportação) e UI.
  A UI não acessa SQL diretamente.
- Crie um README curto e um CLAUDE.md com a estrutura do projeto e os comandos de
  desenvolvimento.
- Gere dados de exemplo com `giano demo` para eu testar rapidamente.
