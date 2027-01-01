// An answer's Markdown as elements (never as HTML text: what the model writes is only ever words). The blocks are read
// by `markdown.ts`, which gives a block that did not change as the same object, and are drawn by their place: a word
// that streams in reaches the one text it belongs to, and the finished blocks above are passed over.
import { type Accessor, type JSX, Index, Show, createContext, createMemo, createRenderEffect, createSignal, untrack, useContext } from "solid-js";
import { Dynamic } from "solid-js/web";
import { type Block, type Definitions, type Group, type Inline, DEEPEST_QUOTE, Stream, definitions, grouped, inline, plainText, sameDefinitions, targetOf, wayOf } from "./markdown";
import { toHost } from "./host";
import { kindOf } from "./media";
import { DiagramBlock, SvgBlock, openRef } from "./media-views";
import { ask, session, vscode, workbenchMode } from "./stream";

/** Opens a file in the page's own editor, once Coding mode has loaded (the editor's build asks its host). */
const [opener, setOpener] = createSignal<((path: string, line?: number) => void) | undefined>();
export const filesOpenWith = (f: (path: string, line?: number) => void) => setOpener(() => f);

/** How a file named in an answer is opened here; none where the page has no editor to show it in. */
const openFile = () => (vscode ? (path: string, line?: number) => ask(toHost.open(path, line)) : workbenchMode() === "coding" ? opener() : undefined);

const Defined = createContext<Accessor<Definitions>>(() => ({ links: new Map(), notes: new Map() }));

/** Words that grow: what comes is put at the end of the text there is, so a selection in it stays. */
function Words(props: { text: string }) {
  const node = document.createTextNode("");
  createRenderEffect<string>((was) => {
    const now = props.text;
    if (now !== was) {
      if (now.startsWith(was)) node.appendData(now.slice(was.length));
      else node.data = now;
    }
    return now;
  }, "");
  return node;
}

/** What `kind` says is drawn by `views`, made again only when the kind changes. */
function byKind<K extends string>(kind: Accessor<K>, views: Record<K, () => JSX.Element>): JSX.Element {
  const k = createMemo(kind);
  return createMemo(() => {
    const view = views[k()];
    return untrack(view);
  }) as unknown as JSX.Element;
}

/** Words that lead somewhere, or only the words when their address is not one the page opens. The address is said on
 * hover: the words may say another. */
function Leads(props: { to: string; children: JSX.Element }) {
  const target = createMemo(() => targetOf(props.to, session.root || session.folder));
  const web = () => {
    const t = target();
    return t && "web" in t ? t.web : undefined;
  };
  const file = () => {
    const [t, open] = [target(), openFile()];
    return t && "file" in t && open ? () => open(t.file, t.line) : undefined;
  };
  // A picture, clip, sound, PDF or 3D file of the project's (or data written into the answer) opens in the viewer, in
  // any mode: the driver reads it, the page has no editor to show it in.
  const media = () => {
    const t = target();
    if (/^data:(?:image|video|audio)\/|^data:application\/pdf[;,]/i.test(props.to.trim())) return () => openRef({ how: "data", ref: props.to.trim(), name: "media", kind: kindOf("", /^data:([^;,]+)/i.exec(props.to.trim())?.[1]) });
    if (t && "file" in t && kindOf(t.file) !== "other") return () => openRef({ how: "path", ref: t.file, name: t.file, kind: kindOf(t.file) });
    return undefined;
  };
  return byKind(() => (media() ? "media" : web() ? "web" : file() ? "file" : "words"), {
    media: () => (
      <a
        class="md-file md-media"
        role="link"
        tabindex="0"
        title={`View ${props.to.startsWith("data:") ? "the picture" : props.to}`}
        onClick={() => media()?.()}
        onKeyDown={(e) => {
          if (e.key === "Enter") media()?.();
        }}
      >
        {props.children}
      </a>
    ),
    web: () => (
      <a href={web()} target="_blank" rel="noopener noreferrer" title={props.to}>
        {props.children}
      </a>
    ),
    // Not a button: a button's words cannot be selected and copied with the sentence around them.
    file: () => (
      <a
        class="md-file"
        role="link"
        tabindex="0"
        title={`Open ${props.to}`}
        onClick={() => file()?.()}
        onKeyDown={(e) => {
          if (e.key === "Enter") file()?.();
        }}
      >
        {props.children}
      </a>
    ),
    words: () => <>{props.children}</>,
  });
}

/** A text's words and marks. */
function Marked(props: { of: Inline[] }) {
  const defs = useContext(Defined);
  return (
    <Index each={props.of}>
      {(x) => {
        type Run<K> = Extract<Inline, { k: K }>;
        const of = () => (x() as { of: Inline[] }).of;
        return byKind(() => { const v = x(); return typeof v === "string" ? "words" : v.k; }, {
          words: () => <Words text={x() as string} />,
          bold: () => <strong><Marked of={of()} /></strong>,
          italic: () => <em><Marked of={of()} /></em>,
          strike: () => <del><Marked of={of()} /></del>,
          code: () => <code class="inline"><Words text={(x() as Run<"code">).text} /></code>,
          link: () => <Leads to={(x() as Run<"link">).to}><Marked of={of()} /></Leads>,
          ref: () => {
            const r = () => x() as Run<"ref">;
            const to = () => defs().links.get(r().label);
            return (
              <Show when={to()} fallback={<>{r().open}<Marked of={of()} />{r().close}</>}>
                {(address) => <Leads to={address()}><Marked of={of()} /></Leads>}
              </Show>
            );
          },
          note: () => {
            const n = () => defs().notes.get((x() as Run<"note">).label);
            return <Show when={n()} fallback={`[${(x() as Run<"note">).label}]`}><sup>[{n()}]</sup></Show>;
          },
        });
      }}
    </Index>
  );
}

const CALLOUTS = { note: "Note", tip: "Tip", important: "Important", warning: "Warning", caution: "Caution" };

function One(props: { block: Block; deep: number }) {
  type Of<K> = Extract<Block, { k: K }>;
  const b = <K extends Block["k"]>(_: K) => props.block as Of<K>;
  const defs = useContext(Defined);
  const text = () => (props.block as Of<"paragraph">).text;
  const under = () => ({ "--under": String((props.block as Of<"code">).under) });
  return byKind(() => props.block.k, {
    paragraph: () => <p dir="auto"><Marked of={text()} /></p>,
    heading: () => (
      // The page's own headings are above an answer's.
      <Dynamic component={`h${Math.min(6, b("heading").level + 2)}`} class="md-heading" data-level={b("heading").level} dir="auto">
        <Marked of={text()} />
      </Dynamic>
    ),
    item: () => {
      const i = () => b("item");
      const box = () => (i().task === undefined ? "" : i().task ? "\u2611\ufe0e " : "\u2610 ");
      const bullet = () => (i().marker === "•" && box() ? "" : i().marker && `${i().marker} `);
      return (
        <div class="md-item" role={i().marker ? "listitem" : undefined} aria-level={i().marker ? i().depth + 1 : undefined} style={{ "--depth": String(i().depth) }} dir="auto">
          <Show when={i().marker}>
            <span class="md-marker">
              {bullet()}
              <Show when={box()}>
                <span role="img" aria-label={i().task ? "Done:" : "To do:"}>{box()}</span>
              </Show>
            </span>
          </Show>
          <Marked of={text()} />
        </div>
      );
    },
    code: () => {
      const name = () => [b("code").lang, b("code").file].filter(Boolean).join(" · ");
      return (
        <div class="md-code" dir="ltr" style={under()}>
          <Show when={name()}>
            <div class="md-code-name">{name()}</div>
          </Show>
          <Show when={b("code").lang === "mermaid"}><DiagramBlock text={b("code").text} /></Show>
          <SvgBlock lang={b("code").lang} text={b("code").text} />
          <pre class="code"><Words text={b("code").text} /></pre>
        </div>
      );
    },
    table: () => {
      const cell = (i: number) => ({ "text-align": b("table").align[i] });
      return (
        <div class="md-table" style={under()} dir={wayOf(b("table").head.map(plainText).join(" "))}>
          <table>
            <thead>
              <tr>
                <Index each={b("table").head}>{(c, i) => <th scope="col" dir="auto" style={cell(i)}><Marked of={c()} /></th>}</Index>
              </tr>
            </thead>
            <tbody>
              <Index each={b("table").rows}>
                {(r) => <tr><Index each={r()}>{(c, i) => <td dir="auto" style={cell(i)}><Marked of={c()} /></td>}</Index></tr>}
              </Index>
            </tbody>
          </table>
        </div>
      );
    },
    quote: () => {
      const q = () => b("quote");
      return (
        <blockquote class="md-quote" data-callout={q().callout} dir={wayOf(q().body)}>
          <Show when={q().callout}>
            {(kind) => (
              <p class="md-callout" dir="auto">
                <Show when={q().title.length} fallback={CALLOUTS[kind()]}><Marked of={q().title} /></Show>
              </p>
            )}
          </Show>
          <Show when={props.deep < DEEPEST_QUOTE} fallback={<p dir="auto"><Marked of={inline(q().body)} /></p>}>
            <Blocks text={q().body} deep={props.deep + 1} />
          </Show>
        </blockquote>
      );
    },
    note: () => (
      <p class="md-note" dir="auto">
        [{defs().notes.get(b("note").label)}] <Marked of={text()} />
      </p>
    ),
    rule: () => <hr />,
    definition: () => null,
  });
}

function Blocks(props: { text: string; deep: number }) {
  const stream = new Stream();
  const blocks = createMemo(() => stream.read(props.text));
  const groups = createMemo<Group[]>((was) => grouped(blocks(), was), []);
  const own = createMemo(() => definitions(blocks()), undefined, { equals: (a, b) => !!a && sameDefinitions(a, b) });
  // A quote's references may lead to what the text around it defines.
  const around = useContext(Defined);
  const defs = createMemo<Definitions>(() => ({
    links: own().links.size ? new Map([...around().links, ...own().links]) : around().links,
    notes: own().notes.size ? own().notes : around().notes,
  }));
  return (
    <Defined.Provider value={defs}>
      <Index each={groups()}>
        {(g) => (
          <Show when={g().list} fallback={<One block={g().blocks[0]!} deep={props.deep} />}>
            <div class="md-list" role="list">
              <Index each={g().blocks}>{(b) => <One block={b()} deep={props.deep} />}</Index>
            </div>
          </Show>
        )}
      </Index>
    </Defined.Provider>
  );
}

/** An answer's text as it is read. */
export function Prose(props: { text: string }) {
  return (
    <div class="prose">
      <Blocks text={props.text} deep={0} />
    </div>
  );
}
