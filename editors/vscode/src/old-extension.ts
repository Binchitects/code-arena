// The extension under its first name, binchitects.code-arena, beside this one. To VS Code they are two extensions, and
// both name the same views and commands: whichever starts first gets them, and each would start a program of its own.
// So this one stands back while the old one is there (which goes on working as it did), says so, and starts once the
// old one is out. It is taken out only by the person's button.
import type * as VS from "vscode";
import { oneLine } from "./errors";

export const OLD_ID = "binchitects.code-arena";
export const REMOVE_COMMAND = "codeArena.removeOldExtension";
const REMOVE = "Remove the Old Extension";
const RELOAD = "Reload Window";
const VIEW = "Show Extensions";

/** Starts by `start`, at once or when the old extension is out; `started` is given what it made. */
export function besideOld<T>(vs: typeof VS, ctx: VS.ExtensionContext, start: () => T, started: (x: T) => void): void {
  const old = (): VS.Extension<unknown> | undefined => vs.extensions.getExtension(OLD_ID);
  let running = false;
  let told = false;
  /** The old one is taken out, and runs on in this window until it is loaded anew. */
  let removed = false;
  let bar: VS.StatusBarItem | null = null;
  const go = (): void => {
    if (running) return;
    running = true;
    started(start());
  };
  const reload = (): void => {
    void vs.window.showInformationMessage("The old Code Arena extension is removed. Reload the window to go on with the new one.", RELOAD).then((c) => {
      if (c === RELOAD) void vs.commands.executeCommand("workbench.action.reloadWindow");
    });
  };
  const remove = async (): Promise<void> => {
    // Asked a second time, VS Code would say that it is not installed: what is left to do is to load the window anew.
    if (removed) return reload();
    try {
      if (old()) await vs.commands.executeCommand("workbench.extensions.uninstallExtension", OLD_ID);
    } catch (e) {
      // Taken out in another window it is not installed any more, and still runs in this one: VS Code refuses then too.
      const why = oneLine(String((e as Error)?.message ?? e)) || "no reason given";
      const c = await vs.window.showErrorMessage(
        `VS Code did not remove the old Code Arena extension (${why}). If it was removed in another window, reload this one. If not, uninstall it in the Extensions view: it is the one with the identifier ${OLD_ID}.`,
        RELOAD,
        VIEW,
      );
      if (c === RELOAD) void vs.commands.executeCommand("workbench.action.reloadWindow");
      else if (c === VIEW) void vs.commands.executeCommand("workbench.extensions.search", `@installed ${OLD_ID}`);
      return;
    }
    // One that has run stays until the window is loaded anew; one that has not is gone at once, and `look` was told.
    if (!old() && running) return;
    if (old()) {
      removed = true;
      if (bar) {
        bar.text = "$(warning) Code Arena: reload the window";
        bar.tooltip = "The old Code Arena extension is removed. Click to reload the window and go on with the new one.";
      }
    }
    reload();
  };
  const look = (): void => {
    const o = old();
    if (!o) {
      bar?.dispose();
      bar = null;
      go();
      return;
    }
    if (!bar) {
      bar = vs.window.createStatusBarItem(vs.StatusBarAlignment.Left, -99);
      bar.name = "Code Arena: the old extension";
      bar.text = "$(warning) Code Arena: two extensions";
      bar.tooltip = `The old Code Arena extension (${OLD_ID}) is still installed. Click to remove it.`;
      bar.command = REMOVE_COMMAND;
      bar.show();
    }
    if (told) return;
    told = true;
    const version = String((o.packageJSON as { version?: unknown } | undefined)?.version ?? "");
    const which = `The old Code Arena extension (${OLD_ID}${version ? ` ${version}` : ""}) is still installed.`;
    const what = running ? "Only one of the two can work in a window." : "Only one of the two can work in a window, so the new one waits and the old one goes on.";
    void vs.window.showWarningMessage(`${which} ${what} Remove the old one: your sessions and settings stay.`, REMOVE).then((c) => (c === REMOVE ? remove() : undefined));
  };
  let alone: boolean;
  try {
    // Under the old name itself nothing is in its way, and the command below is not its to have.
    alone = ctx.extension.id.toLowerCase() === OLD_ID;
    old();
  } catch {
    alone = true; // an editor that does not answer about its extensions: this one starts, and says itself what fails
  }
  if (alone) return go();
  ctx.subscriptions.push(vs.commands.registerCommand(REMOVE_COMMAND, remove), vs.extensions.onDidChange(look), { dispose: () => bar?.dispose() });
  look();
}
