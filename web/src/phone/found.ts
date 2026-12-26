/** A text with the words that were looked for in it told apart from the rest, whatever their case. */
export function parted(text: string, words: string): { text: string; hit: boolean }[] {
  const all = words.trim().split(/\s+/).filter(Boolean).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (!all.length) return text ? [{ text, hit: false }] : [];
  // The longer first: "couponcode" is not marked as "coupon" and left.
  const any = new RegExp(`(${all.sort((a, b) => b.length - a.length).join("|")})`, "giu");
  return text.split(any).flatMap((t, i) => (t ? [{ text: t, hit: i % 2 === 1 }] : []));
}

export type Hit = { row: string; title: string; folder?: string; before?: string; text: string; at?: number };
/** What a search came to. `none`: it was answered, and found nothing; one that was not answered says why instead. */
export type Found = { words: string; hits: Hit[]; after?: string; way?: string; error?: string; none: boolean };

/** What the engine said to a search, after the hits that were there before (`Show more`). */
export function foundOf(m: Record<string, unknown>, words: string, before: Hit[]): Found {
  const hits = [...before, ...(Array.isArray(m.hits) ? (m.hits as Hit[]) : [])];
  const str = (v: unknown) => (typeof v === "string" && v ? v : undefined);
  const answered = m.type === "phone_find";
  return { words, hits, after: str(m.after), way: str(m.way), error: str(m.error) ?? (answered ? undefined : str(m.text)), none: answered && hits.length === 0 };
}
