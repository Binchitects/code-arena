// The VS Code side of the Farzan tool servers: a provider for `vscode.lm`, built on the broker. The definitions
// listed carry no headers; the key arrives in resolve, goes into the returned definition and is kept nowhere.
import type * as VS from "vscode";
import { McpBroker } from "./mcp";

export const MCP_PROVIDER_ID = "codeArena.farzan";

export const MCP_MISSING =
  "This VS Code has no MCP server provider API (added in VS Code 1.101), so Farzan's tools are not offered.";

/** Whether this VS Code has what the provider needs. */
export function hasMcpApi(vs: typeof VS): boolean {
  const v = vs as unknown as { lm?: { registerMcpServerDefinitionProvider?: unknown }; McpHttpServerDefinition?: unknown; EventEmitter?: unknown };
  return typeof v.lm?.registerMcpServerDefinitionProvider === "function" && typeof v.McpHttpServerDefinition === "function";
}

export interface McpProvider {
  /** Tells VS Code the list may have changed. */
  changed(): void;
  dispose(): void;
}

export function registerMcpProvider(vs: typeof VS, broker: McpBroker, log: (t: string) => void): McpProvider {
  const emitter = new vs.EventEmitter<void>();
  const ids = new Map<string, string>();
  const provider: VS.McpServerDefinitionProvider = {
    onDidChangeMcpServerDefinitions: emitter.event,
    async provideMcpServerDefinitions() {
      let items;
      try {
        items = await broker.items();
      } catch (e) {
        log(`Farzan tools: ${String((e as Error)?.message ?? e)}`);
        return [];
      }
      ids.clear();
      return items.map((it) => {
        const uri = vs.Uri.parse(it.url);
        ids.set(uri.toString(), it.id);
        return new vs.McpHttpServerDefinition(it.label, uri, {}, `${it.url}|${it.scope ?? ""}`);
      });
    },
    async resolveMcpServerDefinition(server) {
      const id = ids.get(server.uri.toString());
      if (!id) throw new Error("Code Arena does not know this server; refresh the list");
      // A failure here is shown to the person by VS Code: the message is short and never holds a key.
      const headers = await broker.resolve(id);
      return new vs.McpHttpServerDefinition(server.label, server.uri, headers, server.version);
    },
  };
  const reg = vs.lm.registerMcpServerDefinitionProvider(MCP_PROVIDER_ID, provider);
  return {
    changed: () => emitter.fire(),
    dispose: () => {
      reg.dispose();
      emitter.dispose();
    },
  };
}
