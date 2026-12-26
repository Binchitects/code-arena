// The small signs the chat writes as text (twisties, ticks, crosses), drawn as 16px line icons in the editor, where
// a font's glyph for them differs from one platform to the next (and some turn into emoji). No imports: a test reads it.

/** One stroke or fill of an icon, in a 16 by 16 box. */
export type Shape = { d: string; fill?: boolean };

const CIRCLE = "M8 2.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 1 0 0-11z";
const CHEVRON_RIGHT: Shape[] = [{ d: "M6 3.5 10.5 8 6 12.5" }];
const CLOSE: Shape[] = [{ d: "M4 4l8 8M12 4l-8 8" }];

/** The icon drawn for a glyph the chat writes in text; none for any other text. */
export const GLYPHS: Record<string, Shape[]> = {
  "▸": CHEVRON_RIGHT,
  "›": CHEVRON_RIGHT,
  "▾": [{ d: "M3.5 6 8 10.5 12.5 6" }],
  "↑": [{ d: "M3.5 10 8 5.5 12.5 10" }],
  "↓": [{ d: "M3.5 6 8 10.5 12.5 6" }],
  "▷": [{ d: "M5 3.2v9.6L12.8 8z" }],
  "✎": [{ d: "M3 13l.6-2.8 6.9-6.9a1.3 1.3 0 0 1 1.9 0l.6.6a1.3 1.3 0 0 1 0 1.9L6 12.7z" }],
  "✓": [{ d: "M3 8.5 6.5 12 13 4.5" }],
  "✗": CLOSE,
  "✕": CLOSE,
  "⊘": [{ d: CIRCLE }, { d: "M4.1 11.9 11.9 4.1" }],
  "?": [{ d: CIRCLE }, { d: "M6.4 6.4a1.7 1.7 0 1 1 2.5 1.5c-.6.4-.9.8-.9 1.4" }, { d: "M8 11.2h.01" }],
  "ℹ": [{ d: CIRCLE }, { d: "M8 7.2V11" }, { d: "M8 5.2h.01" }],
  "◐": [{ d: "M8 3a5 5 0 1 0 0 10 5 5 0 1 0 0-10z" }, { d: "M8 3a5 5 0 0 0 0 10z", fill: true }],
  "○": [{ d: "M8 3a5 5 0 1 0 0 10 5 5 0 1 0 0-10z" }],
  "●": [{ d: "M8 4.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 1 0 0-7z", fill: true }],
  "⎇": [
    { d: "M5 4.2v7.6" },
    { d: "M11 7.2c0 2.6-6 1.6-6 4.6" },
    { d: "M5 2.5a1.7 1.7 0 1 0 0 3.4 1.7 1.7 0 1 0 0-3.4z" },
    { d: "M5 10.1a1.7 1.7 0 1 0 0 3.4 1.7 1.7 0 1 0 0-3.4z" },
    { d: "M11 4a1.7 1.7 0 1 0 0 3.4A1.7 1.7 0 1 0 11 4z" },
  ],
};

export function glyphOf(text: string): Shape[] | undefined {
  return GLYPHS[text];
}

/** Icons the feature panels draw by name (VS Code's codicons are not shipped; these are the same signs in line form). */
export const ICONS: Record<string, Shape[]> = {
  gear: [
    { d: "M8 5.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 1 0 0-5z" },
    { d: "M8 1.8v1.6M8 12.6v1.6M1.8 8h1.6M12.6 8h1.6M3.6 3.6l1.1 1.1M11.3 11.3l1.1 1.1M3.6 12.4l1.1-1.1M11.3 4.7l1.1-1.1" },
  ],
  sparkle: [{ d: "M8 2l1.4 3.6L13 7l-3.6 1.4L8 12 6.6 8.4 3 7l3.6-1.4z" }, { d: "M12.5 11.5v2.5M11.3 12.8h2.4" }],
  book: [{ d: "M3 2.5h8.5a1.5 1.5 0 0 1 1.5 1.5v9.5H4.5A1.5 1.5 0 0 1 3 12z" }, { d: "M3 12a1.5 1.5 0 0 1 1.5-1.5H13" }],
  plug: [{ d: "M6 2v3.5M10 2v3.5" }, { d: "M4.5 5.5h7v2.5a3.5 3.5 0 0 1-7 0z" }, { d: "M8 11.5V14" }],
  extensions: [{ d: "M2.5 6.5h4v4h-4zM6.5 10.5h4v4h-4z" }, { d: "M6.5 2.5h4v4h-4zM10.5 6.5h3v4h-3z" }],
  account: [{ d: "M8 2.5a2.8 2.8 0 1 0 0 5.6 2.8 2.8 0 1 0 0-5.6z" }, { d: "M2.8 13.5a5.2 5.2 0 0 1 10.4 0" }],
  server: [{ d: "M2.5 3h11v4h-11zM2.5 9h11v4h-11z" }, { d: "M5 5h.01M5 11h.01" }],
  shield: [{ d: "M8 2l5 1.8v4.2c0 2.8-2 4.9-5 6-3-1.1-5-3.2-5-6V3.8z" }],
  more: [{ d: "M3.5 8h.01M8 8h.01M12.5 8h.01" }],
  back: [{ d: "M10 3.5 5.5 8 10 12.5" }],
  search: [{ d: "M7 2.8a4.2 4.2 0 1 0 0 8.4 4.2 4.2 0 1 0 0-8.4z" }, { d: "M10.2 10.2 13.5 13.5" }],
  trash: [{ d: "M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5" }],
  edit: [{ d: "M3 13l.6-2.8 6.9-6.9a1.3 1.3 0 0 1 1.9 0l.6.6a1.3 1.3 0 0 1 0 1.9L6 12.7z" }],
  add: [{ d: "M8 3v10M3 8h10" }],
  refresh: [{ d: "M12.8 8A4.8 4.8 0 1 1 11 4.3" }, { d: "M12.5 2.5v2.2h-2.2" }],
  warning: [{ d: "M8 2.5l5.8 10.5H2.2z" }, { d: "M8 6.5v3M8 11.2h.01" }],
  check: [{ d: "M3 8.5 6.5 12 13 4.5" }],
  close: [{ d: "M4 4l8 8M12 4l-8 8" }],
};
