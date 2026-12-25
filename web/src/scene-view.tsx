// A scene of the season in an empty page: behind the words of the empty editor and of the empty chat. Nothing is
// drawn yet.

/** Where a scene stands: the editor's place with no file open, or the chat's with nothing said yet. */
export type ScenePlace = "editor" | "chat";

/** The place's scene, drawn inside a box that fills the place, is under its words and is hidden from screen readers. */
export function Scene(_props: { place: ScenePlace }) {
  return null;
}
