// Which way a line of somebody's words reads, said to its element in so many words. `dir="auto"` would do, but the web
// view does not look again when the words change in an element that was made before it stood on the screen: a title
// that came a moment later kept the way of the words before it, and was cut at its beginning.
import { wayOf } from "../markdown.ts";

export const way = (words: string | null | undefined): "rtl" | "ltr" => wayOf(words ?? "");
