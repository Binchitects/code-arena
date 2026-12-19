// The commands that open the page's feature panels (Settings, Skills, Memory, Hooks, Plugins, Providers and Accounts,
// MCP Servers, Permissions). The panels are drawn by the page; a command only brings the chat view forward and tells the
// page which section to show (`{t:"panel", section}`). One asked before the page has loaded is kept and told when it is ready.

/** The commands: id (after `codeArena.`), the section of the page it opens. Titles and icons are in package.json. */
export const PANEL_COMMANDS: { id: string; section: string }[] = [
  { id: "openSettings", section: "settings" },
  { id: "openSkills", section: "skills" },
  { id: "openMemory", section: "memory" },
  { id: "openHooks", section: "hooks" },
  { id: "openPlugins", section: "plugins" },
  { id: "openProviders", section: "providers" },
  { id: "openMcpServers", section: "servers" },
  { id: "openPermissions", section: "permissions" },
];

export const PANEL_COMMAND_IDS = PANEL_COMMANDS.map((c) => c.id);

export type PanelDeps = {
  /** Brings the chat view forward (it is where the panels are drawn). */
  focus(): void;
  /** Sends a message to the page. */
  post(m: unknown): void;
  /** Whether the page has loaded and said it is ready. */
  pageReady(): boolean;
};

export class PanelOpener {
  #waiting: string | null = null;
  constructor(private readonly d: PanelDeps) {}

  /** The command for a section (undefined for an id that is not one of them). */
  static sectionOf(id: string): string | undefined {
    return PANEL_COMMANDS.find((c) => c.id === id)?.section;
  }

  open(section: string): void {
    this.d.focus();
    if (this.d.pageReady()) this.d.post({ t: "panel", section });
    else this.#waiting = section;
  }

  /** The page said it is ready: the section asked for meanwhile (the last one) is shown. */
  flush(): void {
    const s = this.#waiting;
    this.#waiting = null;
    if (s) this.d.post({ t: "panel", section: s });
  }
}
