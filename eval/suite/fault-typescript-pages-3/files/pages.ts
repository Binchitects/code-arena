// A list shown in pages.

export interface Page<T> {
  items: T[];
  page: number;
  pages: number;
  hasNext: boolean;
}

/** Page `page` (from 1) of `all`; a number past the ends is the nearest page there is. */
export function paged<T>(all: T[], page: number, size: number): Page<T> {
  if (size <= 0) throw new RangeError("a page holds something");
  const pages = Math.max(1, Math.ceil(all.length / size));
  const at = Math.min(Math.max(1, page), pages);
  const start = (at - 1) * size;
  return { items: all.slice(start, start + size), page: at, pages, hasNext: at < pages };
}

/** The page numbers to offer around `page`, with 0 where some are left out. */
export function offered(page: number, pages: number, around: number): number[] {
  const out: number[] = [];
  let last = 0;
  for (let n = 1; n <= pages; n++) {
    const near = n >= page - around && n <= page + around;
    if (near || n === 1 || n === pages) {
      if (n - last >= 1) out.push(0);
      out.push(n);
      last = n;
    }
  }
  return out;
}
