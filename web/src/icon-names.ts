// Which icon stands for each sign the chat writes as text, and for each icon the panels name (`glyphs.ts` has the same
// ones as lines, for the editor). A test checks that the font has every one.

export const SIGNS: Record<string, string> = {
  "▸": "chevron-right",
  "›": "chevron-right",
  "▾": "chevron-down",
  "↑": "chevron-up",
  "↓": "chevron-down",
  "▷": "play",
  "✎": "edit",
  "✓": "check",
  "✗": "close",
  "✕": "close",
  "⊘": "circle-slash",
  "?": "question",
  "ℹ": "info",
  "◐": "record",
  "○": "circle-large",
  "●": "circle-filled",
  "⎇": "source-control",
};

export const PANEL_ICONS: Record<string, string> = {
  gear: "settings-gear",
  sparkle: "sparkle",
  book: "book",
  plug: "plug",
  extensions: "extensions",
  account: "account",
  server: "server",
  shield: "shield",
  more: "ellipsis",
  back: "arrow-left",
  search: "search",
  trash: "trash",
  edit: "edit",
  add: "add",
  refresh: "refresh",
  warning: "warning",
  check: "check",
  close: "close",
};
