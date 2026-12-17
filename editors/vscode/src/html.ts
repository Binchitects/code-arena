// Turns the built page's index.html into the webview's document: strict CSP, asset URLs through the webview.

export function csp(cspSource: string): string {
  return [
    "default-src 'none'",
    `script-src ${cspSource}`,
    `style-src ${cspSource} 'unsafe-inline'`,
    `font-src ${cspSource}`,
    `img-src ${cspSource} data:`,
    "worker-src blob:",
  ].join("; ");
}

export function pageHtml(src: string, cspSource: string, toUri: (rel: string) => string): string {
  const meta = `<meta http-equiv="Content-Security-Policy" content="${csp(cspSource)}">`;
  let h = src.replace(/<meta[^>]+http-equiv=["']?Content-Security-Policy["']?[^>]*>/gi, "");
  h = h.replace(
    /\b(src|href)=(["'])(?![a-z][a-z0-9+.-]*:|#|\/\/)([^"']+)\2/gi,
    (_m, attr: string, q: string, rel: string) => `${attr}=${q}${toUri(rel.replace(/^\.?\//, ""))}${q}`,
  );
  return /<head[^>]*>/i.test(h) ? h.replace(/<head[^>]*>/i, (m) => m + meta) : meta + h;
}

export function noPageHtml(cspSource: string, text: string): string {
  const esc = text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
  return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${csp(cspSource)}"></head><body style="font-family:var(--vscode-font-family);color:var(--vscode-foreground);padding:12px"><p>${esc}</p></body></html>`;
}
