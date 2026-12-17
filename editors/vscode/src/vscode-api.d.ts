// Only the VS Code API this extension uses (no @types/vscode on disk).
declare module "vscode" {
  export interface Disposable {
    dispose(): void;
  }
  export type Event<T> = (listener: (e: T) => unknown) => Disposable;
  export class Uri {
    static file(path: string): Uri;
    static joinPath(base: Uri, ...parts: string[]): Uri;
    readonly fsPath: string;
    toString(): string;
  }
  export interface WorkspaceFolder {
    readonly uri: Uri;
    readonly name: string;
  }
  export interface WebviewOptions {
    enableScripts?: boolean;
    localResourceRoots?: readonly Uri[];
  }
  export interface Webview {
    options: WebviewOptions;
    html: string;
    readonly cspSource: string;
    asWebviewUri(u: Uri): Uri;
    postMessage(m: unknown): PromiseLike<boolean>;
    onDidReceiveMessage: Event<unknown>;
  }
  export interface WebviewView {
    readonly webview: Webview;
    readonly visible: boolean;
    onDidDispose: Event<void>;
    onDidChangeVisibility: Event<void>;
  }
  export interface WebviewViewProvider {
    resolveWebviewView(view: WebviewView): void | PromiseLike<void>;
  }
  export interface OutputChannel {
    appendLine(s: string): void;
    show(preserveFocus?: boolean): void;
    dispose(): void;
  }
  export enum StatusBarAlignment {
    Left = 1,
    Right = 2,
  }
  export interface StatusBarItem {
    text: string;
    tooltip: string | undefined;
    command: string | undefined;
    show(): void;
    hide(): void;
    dispose(): void;
  }
  export interface WorkspaceConfiguration {
    get<T>(key: string): T | undefined;
  }
  export interface ConfigurationChangeEvent {
    affectsConfiguration(section: string): boolean;
  }
  export interface ExtensionContext {
    readonly extensionUri: Uri;
    readonly extensionPath: string;
    readonly subscriptions: { dispose(): unknown }[];
  }
  export namespace window {
    function registerWebviewViewProvider(
      id: string,
      p: WebviewViewProvider,
      o?: { webviewOptions?: { retainContextWhenHidden?: boolean } },
    ): Disposable;
    function createOutputChannel(name: string): OutputChannel;
    function createStatusBarItem(a?: StatusBarAlignment, priority?: number): StatusBarItem;
  }
  export namespace commands {
    function registerCommand(id: string, fn: (...a: unknown[]) => unknown): Disposable;
    function executeCommand(id: string, ...a: unknown[]): PromiseLike<unknown>;
  }
  export namespace workspace {
    const workspaceFolders: readonly WorkspaceFolder[] | undefined;
    function getConfiguration(section?: string): WorkspaceConfiguration;
    const onDidChangeConfiguration: Event<ConfigurationChangeEvent>;
    const onDidChangeWorkspaceFolders: Event<unknown>;
  }
}
