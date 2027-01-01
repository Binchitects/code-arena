// What the viewer is given, fetched: a file of the project's through the driver's `media` message (its bytes in
// base64, made a blob here, typed by its name), a diagram through `diagram` (its SVG), and the blob of a picture made
// from text. The page never fetches a web address for the viewer: its policy loads nothing of another site.
import { type Item, blobType, fromBase64, itemOf, svgPicture } from "./media";
import { listen, send } from "./stream";

type Waiter = { ok: (r: any) => void; no: (why: string) => void };
const waiting = new Map<string, Waiter[]>();
const drawing = new Map<string, Waiter>();

listen((m) => {
  if (m.type === "media" && typeof m.path === "string") {
    const all = waiting.get(m.path);
    waiting.delete(m.path);
    for (const w of all ?? []) (m.error ? w.no(String(m.error)) : w.ok(m));
  } else if (m.type === "diagram" && m.id !== undefined) {
    const w = drawing.get(String(m.id));
    drawing.delete(String(m.id));
    if (w) m.error ? w.no(String(m.error)) : w.ok(m);
  }
});

/** Bytes as a blob address, typed by the file's name. */
export function blobUrl(bytes: BlobPart, name: string, mime?: string): string {
  return URL.createObjectURL(new Blob([bytes], { type: blobType(name, mime) }));
}

/** A file of the project's, as an item whose address is a blob: the caller revokes it (`URL.revokeObjectURL`) when
 * it is done. Rejects with the words the driver (or the wait) gave. */
export function loadPath(path: string): Promise<Item> {
  return new Promise<Item>((ok, no) => {
    const waiter: Waiter = {
      ok: (m) => {
        const bytes = fromBase64(String(m.data ?? ""));
        if (!bytes) return no("The file could not be read.");
        const name = path.split("/").pop() || path;
        // An SVG file is shown as a picture made safe (a file without its namespace would not load as one).
        const clean = /\.svg$/i.test(name) ? svgPicture(new TextDecoder().decode(bytes)) : undefined;
        ok({ ...itemOf(blobUrl((clean ?? bytes) as BlobPart, name, m.mime), { name, mime: m.mime }) });
      },
      no: (why) => no(why),
    };
    const list = waiting.get(path) ?? [];
    list.push(waiter);
    waiting.set(path, list);
    if (list.length > 1) return;
    if (!send({ type: "media", path })) {
      waiting.delete(path);
      return no("Not connected to Code Arena.");
    }
    setTimeout(() => {
      const still = waiting.get(path);
      if (still?.includes(waiter)) {
        waiting.delete(path);
        for (const w of still) w.no("The file did not come in time.");
      }
    }, 90_000);
  });
}

/** An item from a `data:` address: the bytes made a blob (a frame cannot show a data: PDF), else the address itself. */
export function dataItem(address: string, name?: string): Item {
  const comma = address.indexOf(",");
  const mime = /^data:([^;,]+)/i.exec(address)?.[1] ?? "";
  const bytes = comma > 0 && /;base64$/i.test(address.slice(0, comma)) ? fromBase64(address.slice(comma + 1)) : undefined;
  const given = name && name !== "media" ? name : `media.${mime.split("/")[1]?.split("+")[0] ?? "bin"}`;
  return itemOf(bytes ? blobUrl(bytes as BlobPart, given, mime) : address, { name: given, mime });
}

/** A picture's blob address from SVG text made safe; none when the text is not one `<svg>`. */
export function svgUrl(text: string): string | undefined {
  const clean = svgPicture(text);
  return clean === undefined ? undefined : blobUrl(clean, "drawing.svg");
}

export type Drawn = { svg: string } | { error: string };
const done = new Map<string, Promise<Drawn>>();
let ids = 0;

/** A Mermaid diagram drawn by the driver (mermaid-cli, a headless browser, or the program itself), as SVG text; asked
 * once for a source and a theme, the answer kept. */
export function drawDiagram(source: string, dark: boolean): Promise<Drawn> {
  const key = `${dark ? "d" : "l"}\u0000${source}`;
  const had = done.get(key);
  if (had) return had;
  const fresh = new Promise<Drawn>((ok) => {
    const id = `d${++ids}`;
    drawing.set(id, {
      ok: (m) => {
        const svg = typeof m.svg === "string" ? svgPicture(m.svg) : undefined;
        ok(svg ? { svg } : { error: "The diagram came back empty." });
      },
      no: (why) => {
        done.delete(key);
        ok({ error: why });
      },
    });
    if (!send({ type: "diagram", id, kind: "mermaid", source, dark })) {
      drawing.delete(id);
      done.delete(key);
      return ok({ error: "Not connected to Code Arena." });
    }
    setTimeout(() => {
      if (drawing.delete(id)) {
        done.delete(key);
        ok({ error: "The diagram took too long to draw." });
      }
    }, 60_000);
  });
  done.set(key, fresh);
  if (done.size > 60) done.delete(done.keys().next().value!);
  return fresh;
}
