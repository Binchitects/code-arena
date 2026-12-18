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
