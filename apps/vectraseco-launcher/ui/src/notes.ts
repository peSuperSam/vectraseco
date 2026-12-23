import { locale } from "./i18n";

/** The `<!-- lang:xx -->` block of the launcher's language, or the whole text when there are none. */
export function notesInLanguage(raw: string): string {
  const blocks = new Map<string, string>();
  const re = /<!--\s*lang:([a-zA-Z-]+)\s*-->([\s\S]*?)<!--\s*\/lang\s*-->/g;
  for (const m of raw.matchAll(re)) {
    blocks.set(m[1].toLowerCase(), m[2].trim());
  }
  if (blocks.size === 0) return raw;
  const active = locale.value.toLowerCase();
  const short = active.split("-")[0];
  return (
    blocks.get(active)
    ?? blocks.get(short)
    ?? blocks.get("en")
    ?? blocks.values().next().value
    ?? raw
  );
}

/** The first list items of the notes, which come before the known issues. */
export function highlights(raw: string, count = 3): string {
  const items = notesInLanguage(raw).split(/\r?\n/).filter((line) => /^[-*+]\s+\S/.test(line));
  return items.slice(0, count).join("\n");
}
