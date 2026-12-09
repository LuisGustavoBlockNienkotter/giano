// "Desenvolver em novo chat" (GIANO-3): the message that starts a chat developing an item.
// The item's content goes along as a cited item (`<giano-itens>`), so the text only says
// what to do with it: a new branch first, the status, the tests, the pull request.

import type { ItemView } from "./types";

/** Branch for the item: `giano-3-desenvolver-em-novo-chat` (code + title, ASCII, short). */
export function branchName(item: ItemView): string {
  const slug = (s: string) =>
    s
      .normalize("NFD")
      .replace(/[̀-ͯ]/g, "")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "");
  const code = slug(item.code);
  let title = "";
  for (const word of slug(item.data.title).split("-").filter(Boolean)) {
    const next = title ? `${title}-${word}` : word;
    if (code.length + 1 + next.length > 50) break;
    title = next;
  }
  return title ? `${code}-${title}` : code;
}

/** Name of the chat: the item's code and title. */
export function developTitle(item: ItemView): string {
  return `${item.code} — ${item.data.title}`;
}

export function developPrompt(item: ItemView): string {
  const code = item.code;
  return [
    `Desenvolva o ${code} (conteúdo abaixo).`,
    "",
    `1. Antes de alterar qualquer arquivo, crie uma branch nova a partir da \`main\` atualizada (ou da branch principal do repositório, se não for \`main\`): \`git checkout main\`, \`git pull\` e \`git checkout -b ${branchName(item)}\`. Nunca desenvolva direto na \`main\` nem na branch em que o repositório estiver. Se houver alterações não commitadas, pare e me pergunte o que fazer.`,
    `2. Mude o status do ${code} para "Em desenvolvimento" com a ferramenta mudar_status do Giano.`,
    "3. Implemente seguindo as convenções do projeto (CLAUDE.md) e rode os testes.",
    `4. Faça o commit na branch. Ao abrir o pull request, vincule-o ao ${code} com vincular_pr.`,
  ].join("\n");
}
