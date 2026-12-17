// Writes extension.vsixmanifest and [Content_Types].xml for a staged extension folder.
// Usage: node vsix-manifest.js <stage dir> [target platform]
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const [stage, target] = process.argv.slice(2);
const pkg = JSON.parse(fs.readFileSync(path.join(stage, "extension", "package.json"), "utf8"));
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

const manifest = `<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Language="en-US" Id="${esc(pkg.name)}" Version="${esc(pkg.version)}" Publisher="${esc(pkg.publisher)}"${target ? ` TargetPlatform="${esc(target)}"` : ""} />
    <DisplayName>${esc(pkg.displayName)}</DisplayName>
    <Description xml:space="preserve">${esc(pkg.description)}</Description>
    <Categories>${esc((pkg.categories || []).join(","))}</Categories>
    <GalleryFlags>Public</GalleryFlags>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="${esc(pkg.engines.vscode)}" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionDependencies" Value="" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionPack" Value="" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="workspace" />
      <Property Id="Microsoft.VisualStudio.Code.LocalizedLanguages" Value="" />
    </Properties>
    <License>extension/LICENSE.txt</License>
  </Metadata>
  <Installation>
    <InstallationTarget Id="Microsoft.VisualStudio.Code" />
  </Installation>
  <Dependencies />
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true" />
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true" />
    <Asset Type="Microsoft.VisualStudio.Services.Content.License" Path="extension/LICENSE.txt" Addressable="true" />
  </Assets>
</PackageManifest>
`;
fs.writeFileSync(path.join(stage, "extension.vsixmanifest"), manifest);

const mime = {
  json: "application/json", js: "application/javascript", md: "text/markdown", txt: "text/plain",
  svg: "image/svg+xml", html: "text/html", css: "text/css", woff2: "font/woff2", woff: "font/woff",
  png: "image/png", map: "application/json", wasm: "application/wasm", vsixmanifest: "text/xml",
};
const exts = new Set();
const bare = [];
(function walk(dir, rel) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const r = rel ? `${rel}/${e.name}` : e.name;
    if (e.isDirectory()) walk(path.join(dir, e.name), r);
    else if (r !== "[Content_Types].xml") {
      const x = path.extname(e.name).slice(1).toLowerCase();
      if (x) exts.add(x); else bare.push(r);
    }
  }
})(stage, "");
const types =
  [...exts].sort().map((x) => `  <Default Extension="${esc(x)}" ContentType="${mime[x] || "application/octet-stream"}" />`).join("\n") +
  "\n" +
  bare.sort().map((p) => `  <Override PartName="/${esc(p)}" ContentType="${p.endsWith("LICENSE.txt") ? "text/plain" : "application/octet-stream"}" />`).join("\n");
fs.writeFileSync(
  path.join(stage, "[Content_Types].xml"),
  `<?xml version="1.0" encoding="utf-8"?>\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">\n${types}\n</Types>\n`,
);
