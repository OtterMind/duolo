/**
 * Duolo Bot asks you to pick one of a few options with a last line `> option | option` (mobile/contract/behavior.json,
 * `botAsk`). The computer parses it into the snapshot's `botAsk`; the chat only drops that line.
 */
export function botAskShown(text: string): string {
  const trimmed = text.trimEnd();
  const start = trimmed.lastIndexOf("\n") + 1;
  const line = trimmed.slice(start).trim();
  if (!line.startsWith(">")) return text;
  const options = line.slice(1).split("|").map((o) => o.trim());
  const fits = options.length >= 2 && options.length <= 4 && options.every((o) => o.length > 0 && [...o].length <= 40);
  return fits ? trimmed.slice(0, start).trimEnd() : text;
}
