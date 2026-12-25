// Writes extension.vsixmanifest and [Content_Types].xml for a staged extension folder.
// Usage: node vsix-manifest.js <stage dir> [target platform]      (none: the universal package)
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const [stage, target] = process.argv.slice(2);
const pkg = JSON.parse(fs.readFileSync(path.join(stage, "extension", "package.json"), "utf8"));
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

const repo = (pkg.repository && pkg.repository.url ? pkg.repository.url : "").replace(/\.git$/, "");
const prop = (id, v) => (v ? `      <Property Id="${id}" Value="${esc(v)}" />\n` : "");
const links =
  prop("Microsoft.VisualStudio.Services.Links.Source", repo) +
  prop("Microsoft.VisualStudio.Services.Links.Getstarted", repo) +
  prop("Microsoft.VisualStudio.Services.Links.Support", pkg.bugs && pkg.bugs.url) +
  prop("Microsoft.VisualStudio.Services.Links.Learn", pkg.homepage) +
  (pkg.galleryBanner
    ? prop("Microsoft.VisualStudio.Services.Branding.Color", pkg.galleryBanner.color) +
      prop("Microsoft.VisualStudio.Services.Branding.Theme", pkg.galleryBanner.theme)
    : "");

const manifest = `<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Language="en-US" Id="${esc(pkg.name)}" Version="${esc(pkg.version)}" Publisher="${esc(pkg.publisher)}"${target ? ` TargetPlatform="${esc(target)}"` : ""} />
    <DisplayName>${esc(pkg.displayName)}</DisplayName>
    <Description xml:space="preserve">${esc(pkg.description)}</Description>
    <Tags>${esc((pkg.keywords || []).join(","))}</Tags>
    <Categories>${esc((pkg.categories || []).join(","))}</Categories>
    <GalleryFlags>Public${pkg.preview ? " Preview" : ""}</GalleryFlags>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="${esc(pkg.engines.vscode)}" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionDependencies" Value="" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionPack" Value="" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="workspace" />
      <Property Id="Microsoft.VisualStudio.Code.LocalizedLanguages" Value="" />
${links}    </Properties>
    <License>extension/LICENSE.txt</License>
${pkg.icon ? `    <Icon>extension/${esc(pkg.icon)}</Icon>\n` : ""}  </Metadata>
  <Installation>
    <InstallationTarget Id="Microsoft.VisualStudio.Code" />
  </Installation>
  <Dependencies />
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true" />
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true" />
    <Asset Type="Microsoft.VisualStudio.Services.Content.Changelog" Path="extension/CHANGELOG.md" Addressable="true" />
    <Asset Type="Microsoft.VisualStudio.Services.Content.License" Path="extension/LICENSE.txt" Addressable="true" />
${pkg.icon ? `    <Asset Type="Microsoft.VisualStudio.Services.Icons.Default" Path="extension/${esc(pkg.icon)}" Addressable="true" />\n` : ""}  </Assets>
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
