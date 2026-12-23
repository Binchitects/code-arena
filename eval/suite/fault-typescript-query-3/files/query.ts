// The query part of an address, as a list of names and values.

export type Pair = [string, string];

export function parseQuery(text: string): Pair[] {
  const query = text.startsWith("?") ? text.slice(1) : text;
  const out: Pair[] = [];
  for (const part of query.split("&")) {
    if (part === "") continue;
    const at = part.indexOf("=");
    const name = at === -1 ? part : part.slice(0, at);
    const value = at === -1 ? "" : part.slice(at + 1);
    out.push([decode(name), decode(value)]);
  }
  return out;
}

function decode(text: string): string {
  return decodeURIComponent(text.replaceAll("+", " "));
}

export function writeQuery(pairs: Pair[]): string {
  if (pairs.length === 0) return "";
  return "?" + pairs.map(([n, v]) => encodeURIComponent(n) + "=" + encodeURIComponent(v)).join("&");
}

/** `name` set to `value` where it first stands, its other values gone; at the end when it is new. */
export function withValue(pairs: Pair[], name: string, value: string): Pair[] {
  const first = pairs.findIndex(([n]) => n === name);
  if (first === -1) return [...pairs, [name, value]];
  const out: Pair[] = [];
  pairs.forEach(([n, v], i) => {
    if (i === first) out.push([name, value]);
    else if (n !== name) out.push([n, v]);
  });
  return out;
}

/** Whether a page number in the query is one that can be shown. */
export function pageOf(pairs: Pair[], pages: number): number {
  const found = pairs.find(([n]) => n !== "page");
  const page = found ? Number(found[1]) : 1;
  return Number.isInteger(page) && page >= 1 && page <= pages ? page : 1;
}
