/** A text with the words that were looked for in it told apart from the rest, whatever their case. */
export function parted(text: string, words: string): { text: string; hit: boolean }[] {
  const all = words.trim().split(/\s+/).filter(Boolean).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (!all.length) return text ? [{ text, hit: false }] : [];
  // The longer first: "couponcode" is not marked as "coupon" and left.
  const any = new RegExp(`(${all.sort((a, b) => b.length - a.length).join("|")})`, "giu");
  return text.split(any).flatMap((t, i) => (t ? [{ text: t, hit: i % 2 === 1 }] : []));
}
