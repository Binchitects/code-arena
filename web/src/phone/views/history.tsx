// Every chat there is, by its day: the computer's of all folders, and Arena's.
import { Show, createMemo } from "solid-js";
import { list, more, moreRows } from "../phone";
import { days } from "../rows";
import { Long, Nothing, RowView, Scroll, Section, TitleBar, Waits, minute } from "./parts";
import { Kept } from "./work";
import { dayOf } from "../when";

/** A day's head stands among the rows' names under a name no row has. */
const DAY = " ";

export function History() {
  const today = createMemo(() => dayOf(minute()));
  const names = createMemo(() => (today(), days(list.rows, minute())).flatMap((d) => [DAY + d.day, ...d.rows.map((r) => r.row)]));
  const byName = createMemo(() => new Map(list.rows.map((r) => [r.row, r])));
  return (
    <>
      <TitleBar name="History" computers />
      <Scroll pulls>
        <Kept />
        <Show when={list.there} fallback={<Waits words="Looking for your chats" />}>
          <Show when={list.rows.length} fallback={<Nothing title="No chats yet">Chats of all your folders are listed here.</Nothing>}>
            <div class="ph-list" classList={{ "ph-grey": list.old }}>
              <Long
                of={names()}
                tall={66}
                end={moreRows}
                row={(name) =>
                  name.startsWith(DAY) ? <Section title={name.slice(1)} /> : <Show when={byName().get(name)}>{(r) => <RowView row={r()} time="clock" cost />}</Show>
                }
              />
            </div>
            <Show when={more()}><Waits words="Looking for older chats" /></Show>
          </Show>
        </Show>
      </Scroll>
    </>
  );
}
