// A file's text for the driver. A message of the page's may be 1 MiB at most (the socket is closed on a longer one, and
// a relay lets it fall), and a file that opens may be 5 MB: a long text goes in parts, which the driver puts together
// (`save_part`, crates/ca-cli/src/ide_look/parts.rs).

/** The characters in one part. Written as JSON one of them takes 6 bytes at most, so a part is under 1 MiB whatever is
 * in it. */
export const PART = 160_000;

/** The messages that send `text` as `save` or `backup` does: that message itself, or its parts in order. */
export function inParts(message: { type: "save" | "backup"; path: string }, text: string): Record<string, unknown>[] {
  if (text.length <= PART) return [{ ...message, text }];
  const { type: of, ...rest } = message;
  const out: Record<string, unknown>[] = [];
  for (let at = 0; at < text.length; ) {
    let end = Math.min(at + PART, text.length);
    // A letter of two units stays whole: half of one is not text.
    const unit = text.charCodeAt(end - 1);
    if (end < text.length && unit >= 0xd800 && unit <= 0xdbff) end--;
    out.push({ type: "save_part", of, ...rest, part: out.length, last: end === text.length, text: text.slice(at, end) });
    at = end;
  }
  return out;
}
