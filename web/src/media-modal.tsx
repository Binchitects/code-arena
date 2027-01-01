import { For, type JSX, Match, Show, Switch, createEffect, createSignal, onCleanup, onMount } from "solid-js";
import { type Angles, type Item, type Mesh, type Pan, DRAWN, bounds, clampPan, fit, itemOf, opens, orbit, panAfterZoom, parseGltf, parseObj, parsePly, parseStl, stepIndex, zoomStep } from "./media";
import { loadPath } from "./media-load";

// One modal viewer for every picture, clip, sound, 3D file, PDF and diagram the page shows: a click on one opens it here.
const [shown, setShown] = createSignal<{ items: Item[]; at: number } | undefined>();

/** Opens the viewer on `items`, at the one numbered `at`. */
export function openMedia(items: Item[], at = 0) {
  if (items.length > 0) setShown({ items, at: Math.max(0, Math.min(at, items.length - 1)) });
}

/** Blob addresses the viewer made for what it opened; given back when it is closed. */
const owned = new Set<string>();
const giveBack = () => {
  for (const u of owned) URL.revokeObjectURL(u);
  owned.clear();
};

export const closeMedia = () => {
  setShown(undefined);
  giveBack();
};

/** Opens a file of the project's (read through the driver) in the viewer: at once, with words that it is being read,
 * then on the file, or on the words of why it could not be. */
export function openPath(path: string) {
  giveBack();
  const name = path.split("/").pop() || path;
  const waiting: Item = { src: "", name, kind: "other", note: "Reading the file…" };
  setShown({ items: [waiting], at: 0 });
  loadPath(path).then(
    (item) => {
      owned.add(item.src);
      const now = shown();
      if (now?.items[0] === waiting) setShown({ items: [item], at: 0 });
      else URL.revokeObjectURL(item.src);
    },
    (why) => {
      const now = shown();
      if (now?.items[0] === waiting) setShown({ items: [{ ...waiting, note: `${name} could not be opened: ${why}` }], at: 0 });
    },
  );
}

/** Opens what the viewer was given a blob of (an SVG, a data: file), which it gives back when closed. */
export function openMade(item: Item) {
  giveBack();
  if (item.src.startsWith("blob:")) owned.add(item.src);
  openMedia([item]);
}

/** Heard once by the page: a click on a picture, clip or sound opens the viewer on it (and on its neighbours in the same
 * message). What is marked `data-no-media`, or is inside the viewer, is left alone. */
export function hearMedia(): () => void {
  const on = (e: MouseEvent) => {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey) return;
    const el = e.target as HTMLElement | null;
    if (!el || !(el instanceof HTMLElement) || !opens(el as unknown as Parameters<typeof opens>[0])) return;
    const src = (el as HTMLImageElement).currentSrc || (el as HTMLImageElement).src;
    if (!src) return;
    const scope = el.closest("[data-media-group]") ?? el.closest(".msg, .turn, .call, li") ?? document.body;
    const near = [...scope.querySelectorAll<HTMLElement>("img, video, audio")].filter((n) => opens(n as unknown as Parameters<typeof opens>[0]));
    const items = near.map((n) => itemOf((n as HTMLImageElement).currentSrc || (n as HTMLImageElement).src, { name: n.getAttribute("alt") || n.getAttribute("title") || undefined, mime: n.tagName === "IMG" ? "image/*" : n.tagName === "VIDEO" ? "video/*" : "audio/*" }));
    e.preventDefault();
    openMedia(items, Math.max(0, near.indexOf(el)));
  };
  document.addEventListener("click", on);
  return () => document.removeEventListener("click", on);
}

const fetched = async (src: string) => (await fetch(src)).blob();

async function copy(item: Item): Promise<string> {
  try {
    if (item.kind !== "image") {
      await navigator.clipboard.writeText(new URL(item.src, location.href).href);
      return "Address copied";
    }
    const blob = await fetched(item.src);
    // The clipboard takes PNG only.
    const png = blob.type === "image/png" ? blob : await asPng(blob);
    await navigator.clipboard.write([new ClipboardItem({ "image/png": png })]);
    return "Picture copied";
  } catch {
    return "Could not copy";
  }
}

async function asPng(blob: Blob): Promise<Blob> {
  const bmp = await createImageBitmap(blob);
  const c = document.createElement("canvas");
  c.width = bmp.width;
  c.height = bmp.height;
  c.getContext("2d")!.drawImage(bmp, 0, 0);
  return await new Promise((ok, no) => c.toBlob((b) => (b ? ok(b) : no(new Error("png"))), "image/png"));
}

function download(item: Item) {
  const a = document.createElement("a");
  a.href = item.src;
  a.download = item.name;
  document.body.appendChild(a);
  a.click();
  a.remove();
}

function Picture(props: { item: Item; focus?: boolean }) {
  let box!: HTMLDivElement;
  const [natural, setNatural] = createSignal({ w: 0, h: 0 });
  const [scale, setScale] = createSignal(1);
  const [pan, setPan] = createSignal<Pan>({ x: 0, y: 0 });
  const boxSize = () => ({ w: box?.clientWidth ?? 0, h: box?.clientHeight ?? 0 });
  const reset = () => {
    setScale(fit(natural(), boxSize()));
    setPan({ x: 0, y: 0 });
  };
  const zoomTo = (to: number, at: Pan = { x: 0, y: 0 }) => {
    const p = clampPan(panAfterZoom(pan(), scale(), to, at), to, natural(), boxSize());
    setScale(to);
    setPan(p);
  };
  createEffect(() => {
    props.item.src;
    setNatural({ w: 0, h: 0 });
  });
  // The keys belong to the picture's own box (focused when it opens), not to the page: typing elsewhere is never taken.
  const key = (e: KeyboardEvent) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === "+" || e.key === "=") zoomTo(zoomStep(scale(), 1));
    else if (e.key === "-") zoomTo(zoomStep(scale(), -1));
    else if (e.key === "0") reset();
    else if (e.key === "1") zoomTo(1);
    else return;
    e.preventDefault();
  };
  onMount(() => props.focus && box.focus());
  let drag: { x: number; y: number; pan: Pan } | undefined;
  return (
    <div
      class="media-stage media-picture"
      ref={box}
      tabindex="0"
      onKeyDown={key}
      onWheel={(e) => {
        e.preventDefault();
        const r = box.getBoundingClientRect();
        zoomTo(zoomStep(scale(), e.deltaY < 0 ? 1 : -1), { x: e.clientX - r.left - r.width / 2, y: e.clientY - r.top - r.height / 2 });
      }}
      onPointerDown={(e) => {
        drag = { x: e.clientX, y: e.clientY, pan: pan() };
        box.setPointerCapture(e.pointerId);
      }}
      onPointerMove={(e) => {
        if (drag) setPan(clampPan({ x: drag.pan.x + e.clientX - drag.x, y: drag.pan.y + e.clientY - drag.y }, scale(), natural(), boxSize()));
      }}
      onPointerUp={() => (drag = undefined)}
      onDblClick={() => (Math.abs(scale() - 1) < 1e-6 ? reset() : zoomTo(1))}
    >
      <img
        src={props.item.src}
        alt={props.item.name}
        draggable={false}
        style={{ transform: `translate(${pan().x}px, ${pan().y}px) scale(${scale()})` }}
        onLoad={(e) => {
          setNatural({ w: e.currentTarget.naturalWidth, h: e.currentTarget.naturalHeight });
          reset();
        }}
      />
      <div class="media-zoom" data-no-media>
        <button type="button" aria-label="Zoom out" onClick={() => zoomTo(zoomStep(scale(), -1))}>−</button>
        <button type="button" aria-label="Fit" onClick={reset}>{Math.round(scale() * 100)}%</button>
        <button type="button" aria-label="Zoom in" onClick={() => zoomTo(zoomStep(scale(), 1))}>+</button>
      </div>
    </div>
  );
}

const VERT = `attribute vec3 p;attribute vec3 n;uniform mat4 m;varying float l;void main(){vec3 r=mat3(m)*n;l=abs(dot(normalize(r),normalize(vec3(.4,.6,.7))))*.75+.25;gl_Position=m*vec4(p,1.);}`;
const FRAG = `precision mediump float;varying float l;void main(){gl_FragColor=vec4(vec3(.62,.72,.9)*l,1.);}`;

/** What a model file reads to: its mesh, or the words of why not. */
async function meshOfFile(item: Item): Promise<Mesh | string> {
  const blob = await fetched(item.src);
  const none = "This file has no triangles the viewer can read, or too many of them.";
  switch (item.format) {
    case "stl": return parseStl(await blob.arrayBuffer()) ?? none;
    case "obj": return parseObj(await blob.text()) ?? none;
    case "glb": case "gltf": return parseGltf(await blob.arrayBuffer());
    case "ply": return parsePly(await blob.arrayBuffer());
    default: return `A .${item.format} file is not drawn here: download it to open it in a 3D program.`;
  }
}

function Model(props: { item: Item }) {
  let canvas!: HTMLCanvasElement;
  const [error, setError] = createSignal<string | undefined>();
  const [angles, setAngles] = createSignal<Angles>({ yaw: 0.6, pitch: 0.4 });
  const [dist, setDist] = createSignal(1);
  const [mesh, setMesh] = createSignal<Mesh | undefined>();
  const [ready, setReady] = createSignal<((a: Angles, d: number) => void) | undefined>();
  const drawn = () => DRAWN.includes(props.item.format ?? "");
  createEffect(async () => {
    const item = props.item;
    if (!drawn()) return setError(`A .${item.format} file is not drawn here: download it to open it in a 3D program.`);
    try {
      const m = await meshOfFile(item);
      if (typeof m === "string") return setError(m);
      setError(undefined);
      setMesh(m);
    } catch {
      setError("The file could not be read.");
    }
  });
  // The mesh goes to the card once; turning it afterwards only draws again.
  createEffect(() => {
    const m = mesh();
    if (!m || !canvas) return;
    const gl = canvas.getContext("webgl");
    if (!gl) return setError("This page has no WebGL to draw a 3D file with.");
    const { centre, radius } = bounds(m);
    const sh = (t: number, src: string) => {
      const o = gl.createShader(t)!;
      gl.shaderSource(o, src);
      gl.compileShader(o);
      return o;
    };
    const prog = gl.createProgram()!;
    gl.attachShader(prog, sh(gl.VERTEX_SHADER, VERT));
    gl.attachShader(prog, sh(gl.FRAGMENT_SHADER, FRAG));
    gl.linkProgram(prog);
    gl.useProgram(prog);
    for (const [name, data] of [["p", m.positions], ["n", m.normals]] as const) {
      const buf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, buf);
      gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
      const at = gl.getAttribLocation(prog, name);
      gl.enableVertexAttribArray(at);
      gl.vertexAttribPointer(at, 3, gl.FLOAT, false, 0, 0);
    }
    const loc = gl.getUniformLocation(prog, "m");
    const count = m.positions.length / 3;
    setReady(() => (a: Angles, d: number) => {
      const w = (canvas.width = Math.max(1, Math.round(canvas.clientWidth * devicePixelRatio)));
      const h = (canvas.height = Math.max(1, Math.round(canvas.clientHeight * devicePixelRatio)));
      gl.viewport(0, 0, w, h);
      gl.enable(gl.DEPTH_TEST);
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      // Centre, turn, stand back: an orthographic view of the model's sphere, its depth squeezed into the box.
      const [cy, sy, cp, sp] = [Math.cos(a.yaw), Math.sin(a.yaw), Math.cos(a.pitch), Math.sin(a.pitch)];
      const k = 1 / (radius * 1.2 * d);
      const asp = w / h;
      const rot = [cy, sy * sp, -sy * cp, 0, 0, cp, sp, 0, sy, -cy * sp, cy * cp, 0];
      const sx = k / Math.max(asp, 1);
      const sy2 = (k * Math.max(asp, 1)) / asp;
      const mat = new Float32Array([
        rot[0]! * sx, rot[1]! * sy2, rot[2]! * k * 0.5, 0,
        rot[4]! * sx, rot[5]! * sy2, rot[6]! * k * 0.5, 0,
        rot[8]! * sx, rot[9]! * sy2, rot[10]! * k * 0.5, 0,
        0, 0, 0, 1,
      ]);
      const t = [-centre[0], -centre[1], -centre[2]];
      for (let r = 0; r < 3; r++) mat[12 + r] = mat[r]! * t[0]! + mat[4 + r]! * t[1]! + mat[8 + r]! * t[2]!;
      gl.uniformMatrix4fv(loc, false, mat);
      gl.drawArrays(gl.TRIANGLES, 0, count);
    });
    onCleanup(() => {
      setReady(undefined);
      gl.getExtension("WEBGL_lose_context")?.loseContext();
    });
  });
  // Drawn at most once a frame, whatever the pointer sends.
  let frame = 0;
  createEffect(() => {
    const draw = ready();
    const a = angles();
    const d = dist();
    if (!draw) return;
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => draw(a, d));
  });
  onCleanup(() => cancelAnimationFrame(frame));
  let drag: { x: number; y: number } | undefined;
  return (
    <div
      class="media-stage media-model"
      onWheel={(e) => {
        e.preventDefault();
        setDist((d) => Math.max(0.2, Math.min(8, d * (e.deltaY < 0 ? 0.9 : 1.1))));
      }}
      onPointerDown={(e) => {
        drag = { x: e.clientX, y: e.clientY };
        e.currentTarget.setPointerCapture(e.pointerId);
      }}
      onPointerMove={(e) => {
        if (!drag) return;
        setAngles((a) => orbit(a, e.clientX - drag!.x, e.clientY - drag!.y));
        drag = { x: e.clientX, y: e.clientY };
      }}
      onPointerUp={() => (drag = undefined)}
    >
      <Show when={!error()} fallback={<p class="media-note">{error()}</p>}>
        <canvas ref={canvas} />
        <p class="media-hint" data-no-media>Drag to turn, scroll to zoom</p>
      </Show>
    </div>
  );
}

/** What an item is shown as: the same in the modal and in an editor tab. */
export function Stage(props: { item: Item; focus?: boolean }) {
  const it = () => props.item;
  return (
    <Switch fallback={<p class="media-note">{it().note ?? `${it().name} cannot be shown here: save it to open it.`}</p>}>
      <Match when={it().note}><p class="media-note">{it().note}</p></Match>
      <Match when={it().kind === "image"}><For each={[it().src]}>{() => <Picture item={it()} focus={props.focus} />}</For></Match>
      <Match when={it().kind === "video"}><div class="media-stage"><video src={it().src} controls autoplay={props.focus} data-no-media /></div></Match>
      <Match when={it().kind === "audio"}><div class="media-stage"><audio src={it().src} controls autoplay={props.focus} data-no-media /></div></Match>
      <Match when={it().kind === "pdf"}><div class="media-stage"><iframe src={it().src} title={it().name} /></div></Match>
      <Match when={it().kind === "model"}><For each={[it().src]}>{() => <Model item={it()} />}</For></Match>
    </Switch>
  );
}

/** The words above the stage: its name, and Copy and Save. */
function Bar(props: { item: Item; children?: JSX.Element }) {
  const [said, setSaid] = createSignal("");
  let timer: ReturnType<typeof setTimeout> | undefined;
  const tell = (w: string) => {
    setSaid(w);
    clearTimeout(timer);
    timer = setTimeout(() => setSaid(""), 2000);
  };
  onCleanup(() => clearTimeout(timer));
  return (
    <>
      <span class="media-name" title={props.item.name}>{props.item.name}</span>
      {props.children}
      <span class="media-said" role="status">{said()}</span>
      <Show when={props.item.src}>
        <button type="button" onClick={async () => tell(await copy(props.item))}>Copy</button>
        <button type="button" onClick={() => download(props.item)}>Save</button>
      </Show>
    </>
  );
}

export function MediaModal() {
  const item = () => shown()?.items[shown()!.at];
  const go = (dir: 1 | -1) => setShown((s) => s && { ...s, at: stepIndex(s.at, s.items.length, dir) });
  onMount(() => {
    const stop = hearMedia();
    const key = (e: KeyboardEvent) => {
      if (!shown()) return;
      if (e.key === "Escape") closeMedia();
      else if (e.key === "ArrowRight") go(1);
      else if (e.key === "ArrowLeft") go(-1);
      else return;
      e.preventDefault();
      e.stopPropagation();
    };
    document.addEventListener("keydown", key, true);
    onCleanup(() => {
      stop();
      document.removeEventListener("keydown", key, true);
    });
  });
  return (
    <Show when={item()}>
      {(it) => (
        <div class="media-modal" role="dialog" aria-modal="true" aria-label={it().name} onClick={(e) => e.target === e.currentTarget && closeMedia()}>
          <header>
            <Bar item={it()}>
              <Show when={(shown()?.items.length ?? 0) > 1}>
                <span class="media-count">{(shown()?.at ?? 0) + 1} / {shown()?.items.length}</span>
              </Show>
            </Bar>
            <button type="button" aria-label="Close" onClick={closeMedia}>×</button>
          </header>
          <Show when={(shown()?.items.length ?? 0) > 1}>
            <button type="button" class="media-prev" aria-label="Previous" onClick={() => go(-1)}>‹</button>
            <button type="button" class="media-next" aria-label="Next" onClick={() => go(1)}>›</button>
          </Show>
          <Stage item={it()} focus />
        </div>
      )}
    </Show>
  );
}

/** A file of the project's shown in an editor tab, by the same stage as the modal: read through the driver, and
 * read again when the tab is shown for another file. */
export function MediaTab(props: { path: string; onText?: () => void }) {
  const [item, setItem] = createSignal<Item>();
  const [problem, setProblem] = createSignal<string | undefined>();
  createEffect(() => {
    const path = props.path;
    let alive = true;
    let url = "";
    setItem(undefined);
    setProblem(undefined);
    loadPath(path).then(
      (it) => {
        if (!alive) return URL.revokeObjectURL(it.src);
        url = it.src;
        setItem(it);
      },
      (why) => alive && setProblem(String(why)),
    );
    onCleanup(() => {
      alive = false;
      if (url) URL.revokeObjectURL(url);
    });
  });
  return (
    <div class="media-modal media-tab">
      <Show when={item()} fallback={<p class="media-note">{problem() ? `${props.path} could not be opened: ${problem()}` : "Reading the file…"}</p>}>
        {(it) => (
          <>
            <header><Bar item={it()}>{props.onText && <button type="button" onClick={props.onText}>Edit as text</button>}</Bar></header>
            <Stage item={it()} />
          </>
        )}
      </Show>
    </div>
  );
}
