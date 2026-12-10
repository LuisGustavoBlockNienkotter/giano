// Line break that continues Markdown lists in the chat's message field (GIANO-11).

/** A text edit: replace `text[start..end]` with `insert`, leaving the cursor after it. */
export type Edit = { start: number; end: number; insert: string };

// Indentation, then "1." / "1)" / "-" / "*" / "+", then at least one space.
const ITEM = /^([ \t]*)(?:(\d{1,9})([.)])|([-*+]))([ \t]+)/;

/**
 * The edit for a line break at the selection `start..end` of `text`:
 * - on a list line, the new line starts with the next marker (`2. ` after `1. `, same `-`),
 *   keeping the indentation and the spacing after the marker;
 * - on a line that is only a marker (nothing written after it), the marker is erased and
 *   the line is left empty (leaves the list);
 * - otherwise a plain line break.
 */
export function listBreak(text: string, start: number, end: number): Edit {
  const plain = { start, end, insert: "\n" };
  const lineStart = text.lastIndexOf("\n", start - 1) + 1;
  let lineEnd = text.indexOf("\n", end);
  if (lineEnd < 0) lineEnd = text.length;
  // A selection that spans lines: a plain break.
  if (text.slice(lineStart, start).includes("\n")) return plain;
  const line = text.slice(lineStart, lineEnd);
  const m = ITEM.exec(line);
  // Not a list line, or the cursor is inside the marker itself.
  if (!m || start - lineStart < m[0].length) return plain;
  const [prefix, indent, num, delim, bullet, space] = m;
  if (!line.slice(prefix.length).trim()) return { start: lineStart, end: lineEnd, insert: "" };
  const marker = num !== undefined ? `${Number(num) + 1}${delim}` : bullet;
  return { start, end, insert: `\n${indent}${marker}${space}` };
}
