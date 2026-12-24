// The backlog as a board: To do, Doing and Done, a card for each task. A card is moved by dragging it, with its Move menu,
// or with Alt and an arrow key; opened, it is changed or removed. The driver makes each change by the tool's own rules and
// says the list again, so the board shows only what is kept. `backlog.ts` has the logic. VS Code shows this same page.
import { For, Show, createSignal, onCleanup, onMount } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import "./backlog.css";
import { type Board, COLUMNS, type Change, type Status, type Task, aboutLine, addMessage, askMessage, beside, boardOf, inColumn, isAdded, isKept, isShown, movedLine, removeMessage, updateMessage, waitsFor } from "./backlog";
import { Frame } from "./frame";
import { listen, send } from "./stream";

export function BacklogPanel() {
  const [heard, setHeard] = createSignal(false);
  const [board, setBoard] = createStore<Board>(boardOf(null));
  /** The list picked; none: the session's own. */
  const [picked, setPicked] = createSignal<string | null>(null);
  const [said, setSaid] = createSignal("");
  const [title, setTitle] = createSignal("");
  const [opened, setOpened] = createSignal<number | null>(null);
  const [dragged, setDragged] = createSignal<number | null>(null);
  const [over, setOver] = createSignal<Status | null>(null);
  let root!: HTMLDivElement;
  /** The card to have the focus again once the list is said: it was moved with the keyboard, and is drawn anew. */
  let moved: { id: number; to: Status; updated: number | null } | null = null;
  /** What a screen reader is told of a move: the card is drawn in another column, which is only seen. */
  const [told, setTold] = createSignal("");
  /** What was typed and sent, until the list has it: a change that was refused leaves it to be sent again. */
  let added: string | null = null;
  let saved: { id: number; change: Change } | null = null;

  const ask = () => send(askMessage(picked()));
  /** Whether it was sent. */
  const put = (m: Record<string, unknown> | null): boolean => {
    if (!m) return false;
    setSaid("");
    if (send(m)) return true;
    setSaid("Not connected to Code Arena now: nothing was changed.");
    return false;
  };
  const move = (t: Task, to: Status | null) => {
    if (!to || !board.canChange) return;
    setTold("");
    moved = put(updateMessage(picked(), t, { status: to })) ? { id: t.id, to, updated: t.updated } : null;
  };
  const save = (t: Task, change: Change) => {
    const m = updateMessage(picked(), t, change);
    if (!m) setOpened(null);
    else if (put(m)) saved = { id: t.id, change };
  };
  const pick = (name: string) => {
    added = saved = moved = null;
    setPicked(board.lists.find((l) => l.name === name)?.mine ? null : name);
    setOpened(null);
    setSaid("");
    ask();
  };

  onMount(ask);
  onCleanup(
    listen((m) => {
      if (m.type === "backlog") {
        const b = boardOf(m);
        if (!isShown(b, picked())) return;
        if (saved && isKept(saved.id, saved.change, b.tasks)) {
          if (opened() === saved.id) setOpened(null);
          saved = null;
        }
        if (added !== null && isAdded(added, b.tasks)) added = null;
        setBoard(reconcile(b, { key: "id" }));
        setHeard(true);
        const line = moved ? movedLine(moved.id, moved.to, b.tasks) : "";
        if (moved && line) {
          const { id } = moved;
          moved = null;
          setTold(line);
          queueMicrotask(() => root.querySelector<HTMLElement>(`[data-task="${id}"]`)?.focus());
        } else if (moved && b.tasks.find((t) => t.id === moved?.id)?.updated !== moved.updated) {
          // Changed by another, or gone: the move is over, and takes no focus later.
          moved = null;
        }
      } else if (m.type === "backlog_add" || m.type === "backlog_update" || m.type === "backlog_remove") {
        if (!m.error || m.list !== board.list) return;
        setSaid(String(m.error));
        if (m.type === "backlog_add") {
          if (added !== null && !title()) setTitle(added);
          added = null;
        }
        if (moved?.id === m.id) moved = null;
        if (saved?.id === m.id) saved = null;
      } else if ((m.type === "tool_end" && m.name === "backlog") || m.type === "turn_end") {
        // The agent changed it, or its sub-agents did meanwhile.
        ask();
      } else if (m.type === "state") {
        // Another session, or the connection came back.
        ask();
      }
    }),
  );

  return (
    <Frame
      title="Backlog"
      actions={
        <Show when={board.lists.length > 1}>
          <label class="bl-pick">
            <span class="sr">List</span>
            <select value={picked() ?? board.lists.find((l) => l.mine)?.name} onChange={(e) => pick(e.currentTarget.value)}>
              <For each={board.lists}>
                {(l) => (
                  <option value={l.name}>
                    {l.mine ? "This session's" : l.name}
                    {l.open === null ? "" : ` (${l.open} open)`}
                  </option>
                )}
              </For>
            </select>
          </label>
        </Show>
      }
    >
      <div ref={root} class="bl-root">
        <p class="sr" aria-live="polite">{told()}</p>
        <Show when={said()}>
          <p class="problem bl-said" role="alert">{said()}</p>
        </Show>
        <Show when={board.error}>
          <p class="problem" role="status">{board.error}</p>
        </Show>
        <Show when={heard() && !board.error} fallback={<Show when={!heard()}><p class="muted">Reading the backlog…</p></Show>}>
          <p class="muted">{aboutLine(board)}</p>
          <Show when={board.canChange}>
            <form
              class="view-form row"
              onSubmit={(e) => {
                e.preventDefault();
                if (put(addMessage(picked(), title()))) {
                  added = title();
                  setTitle("");
                }
              }}
            >
              <input type="text" maxlength={200} aria-label="New task" placeholder="New task" value={title()} onInput={(e) => setTitle(e.currentTarget.value)} />
              <button type="submit" class="small" disabled={!title().trim()}>Add</button>
            </form>
          </Show>
          <div class="bl-board">
            <For each={COLUMNS}>
              {(c) => {
                const own = () => inColumn(board.tasks, c.status);
                return (
                  <section
                    class="bl-column"
                    classList={{ over: over() === c.status }}
                    aria-label={`${c.title}, ${own().length}`}
                    onDragOver={(e) => {
                      if (dragged() === null) return;
                      e.preventDefault();
                      setOver(c.status);
                    }}
                    onDragLeave={(e) => {
                      if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(null);
                    }}
                    onDrop={(e) => {
                      const t = board.tasks.find((x) => x.id === dragged());
                      setOver(null);
                      setDragged(null);
                      if (!t) return;
                      e.preventDefault();
                      if (t.status !== c.status) move(t, c.status);
                    }}
                  >
                    <h3>
                      {c.title} <span class="muted">{own().length}</span>
                    </h3>
                    <ul class="plain">
                      <For each={own()}>
                        {(t) => (
                          <Card
                            task={t}
                            tasks={board.tasks}
                            canChange={board.canChange}
                            open={opened() === t.id}
                            toggle={() => setOpened(opened() === t.id ? null : t.id)}
                            move={(to) => move(t, to)}
                            save={(change) => save(t, change)}
                            remove={() => {
                              setOpened(null);
                              put(removeMessage(picked(), t));
                            }}
                            drag={(on) => setDragged(on ? t.id : null)}
                          />
                        )}
                      </For>
                    </ul>
                    <Show when={c.status === "completed" && own().length}>
                      <p class="muted">Done tasks leave the list after 7 days.</p>
                    </Show>
                  </section>
                );
              }}
            </For>
          </div>
        </Show>
      </div>
    </Frame>
  );
}

type CardProps = {
  task: Task;
  tasks: Task[];
  canChange: boolean;
  open: boolean;
  toggle: () => void;
  move: (to: Status | null) => void;
  save: (change: Change) => void;
  remove: () => void;
  drag: (on: boolean) => void;
};

function Card(props: CardProps) {
  const waits = () => waitsFor(props.task, props.tasks);
  return (
    <li
      class="bl-card"
      draggable={props.canChange && !props.open}
      onDragStart={(e) => {
        e.dataTransfer?.setData("text/plain", `#${props.task.id} ${props.task.subject}`);
        props.drag(true);
      }}
      onDragEnd={() => props.drag(false)}
    >
      <button
        type="button"
        class="bl-subject quiet"
        data-task={props.task.id}
        aria-expanded={props.open}
        aria-keyshortcuts={props.canChange ? "Alt+ArrowLeft Alt+ArrowRight" : undefined}
        onClick={props.toggle}
        onKeyDown={(e) => {
          if (!e.altKey || (e.key !== "ArrowLeft" && e.key !== "ArrowRight")) return;
          e.preventDefault();
          props.move(beside(props.task.status, e.key === "ArrowLeft" ? -1 : 1));
        }}
      >
        <span class="muted">#{props.task.id}</span> {props.task.subject}
      </button>
      <Show when={props.task.owner || waits().length}>
        <p class="muted bl-facts">
          {props.task.owner ? `Owner ${props.task.owner}` : ""}
          {props.task.owner && waits().length ? " · " : ""}
          {waits().length ? `waits for ${waits().map((w) => `#${w.id}`).join(", ")}` : ""}
        </p>
      </Show>
      <Show when={props.canChange}>
        <label>
          <span class="sr">Move task {props.task.id} to</span>
          <select value={props.task.status} onChange={(e) => {
            const to = e.currentTarget.value as Status;
            // Only a change that was kept moves the card: the choice stands as the list says until then.
            e.currentTarget.value = props.task.status;
            if (to !== props.task.status) props.move(to);
          }}>
            <For each={COLUMNS}>{(c) => <option value={c.status}>{c.title}</option>}</For>
          </select>
        </label>
      </Show>
      <Show when={props.open}>
        <Details {...props} />
      </Show>
    </li>
  );
}

/** A card opened: what it says whole, and the form that changes it. */
function Details(props: CardProps) {
  // What is typed stays when the list is said again meanwhile.
  const [subject, setSubject] = createSignal(props.task.subject);
  const [description, setDescription] = createSignal(props.task.description);
  const [owner, setOwner] = createSignal(props.task.owner ?? "");
  const [sure, setSure] = createSignal(false);
  // The stamp says which text the person read: with a newer one under their hands, what they wrote would go over it.
  const readAt = props.task.updated;
  const stale = () => props.task.updated !== readAt;
  return (
    <div class="bl-details">
      <Show when={props.task.notes}>
        <p class="bl-text">{props.task.notes}</p>
      </Show>
      <Show when={props.task.cut}>
        <p class="muted">Its description is too long to be shown with this many tasks.</p>
      </Show>
      <Show when={props.canChange} fallback={<p class="bl-text">{props.task.description}</p>}>
        <form
          class="view-form"
          onSubmit={(e) => {
            e.preventDefault();
            const more = props.task.cut ? {} : { description: description() };
            if (subject().trim() && !stale()) props.save({ subject: subject(), owner: owner(), ...more });
          }}
        >
          <label>
            <span>Task</span>
            <input type="text" maxlength={200} value={subject()} onInput={(e) => setSubject(e.currentTarget.value)} />
          </label>
          <Show when={!props.task.cut}>
            <label>
              <span>Description</span>
              <textarea rows={3} maxlength={1000} value={description()} onInput={(e) => setDescription(e.currentTarget.value)} />
            </label>
          </Show>
          <label>
            <span>Owner</span>
            <input type="text" maxlength={60} value={owner()} onInput={(e) => setOwner(e.currentTarget.value)} />
          </label>
          <Show when={stale()}>
            <p class="warn" role="status">This task was changed meanwhile. Close it and open it again to see how it stands.</p>
          </Show>
          <div class="view-actions">
            <button type="submit" class="primary small" disabled={!subject().trim() || stale()}>Save</button>
            <button type="button" class="small" onClick={() => (sure() ? props.remove() : setSure(true))}>{sure() ? "Remove it for good" : "Remove"}</button>
          </div>
        </form>
      </Show>
    </div>
  );
}
