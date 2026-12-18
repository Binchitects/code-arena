// Chats of the older .NET Code Arena, as the driver offers them: what the page says of them, from the driver's
// messages (`state.legacy_chats`, `legacy_found`, `legacy_done`).

export type Legacy = { offer: string | null; done: string | null };

/** What the page says after a driver message; the same object when the message is none of these. */
export function legacyAfter(now: Legacy, m: any): Legacy {
  switch (m?.type) {
    case "state":
      return typeof m.legacy_chats?.said === "string" ? { ...now, offer: m.legacy_chats.said } : now;
    case "legacy_found":
      return { ...now, offer: m.count > 0 && typeof m.said === "string" ? m.said : null };
    case "legacy_done":
      return { offer: null, done: typeof m.said === "string" ? m.said : null };
    default:
      return now;
  }
}
