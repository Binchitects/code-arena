// The keyboard rules of the panel's dialog and its More menu, as plain functions (the view only applies what they say).

/** Where Tab goes in a dialog that holds focus: the item after (or before, with Shift), wrapping at the ends. -1: no item. */
export function trapStep(index: number, count: number, back: boolean): number {
  if (count <= 0) return -1;
  // Focus outside the items (the dialog itself): forward enters at the first, backward at the last.
  if (index < 0 || index >= count) return back ? count - 1 : 0;
  return back ? (index + count - 1) % count : (index + 1) % count;
}

/** The menu item a key moves to (arrows wrap, Home and End go to the ends); null when the key is not the menu's. */
export function menuStep(key: string, index: number, count: number): number | null {
  if (count <= 0) return null;
  switch (key) {
    case "ArrowDown":
      return index < 0 || index >= count - 1 ? 0 : index + 1;
    case "ArrowUp":
      return index <= 0 ? count - 1 : index - 1;
    case "Home":
      return 0;
    case "End":
      return count - 1;
    default:
      return null;
  }
}

/** The selector of what the keyboard can reach inside the dialog. */
export const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
