// Only the VS Code API this extension uses (no @types/vscode on disk).
declare module "vscode" {
  export interface Disposable {
    dispose(): void;
  }
  export type Event<T> = (listener: (e: T) => unknown) => Disposable;
  export class Uri {
    static parse(value: string): Uri;
    static file(path: string): Uri;
    static joinPath(base: Uri, ...parts: string[]): Uri;
    static from(c: { scheme: string; path: string }): Uri;
    readonly scheme: string;
    readonly path: string;
    readonly fsPath: string;
    toString(): string;
  }
  export class Position {
    constructor(line: number, character: number);
    readonly line: number;
    readonly character: number;
  }
  export class Range {
    constructor(start: Position, end: Position);
    readonly start: Position;
    readonly end: Position;
    readonly isEmpty: boolean;
  }
  export interface TextDocument {
    readonly uri: Uri;
    readonly languageId: string;
    readonly isDirty: boolean;
    readonly lineCount: number;
    save(): PromiseLike<boolean>;
    getText(range?: Range): string;
    offsetAt(p: Position): number;
    positionAt(offset: number): Position;
  }
  export interface TextEditor {
    readonly document: TextDocument;
    readonly selection: Range;
    readonly selections: readonly Range[];
  }
  export class WorkspaceEdit {
    replace(uri: Uri, range: Range, newText: string): void;
  }
  export interface TextDocumentContentProvider {
    provideTextDocumentContent(uri: Uri): string;
  }
  export interface Tab {
    readonly input: unknown;
  }
  export interface TabGroup {
    readonly tabs: readonly Tab[];
  }
  export enum DiagnosticSeverity {
    Error = 0,
    Warning = 1,
    Information = 2,
    Hint = 3,
  }
  export class Diagnostic {
    constructor(range: Range, message: string, severity?: DiagnosticSeverity);
    range: Range;
    message: string;
    severity: DiagnosticSeverity;
    source?: string;
    code?: string | number | { value: string | number; target: Uri };
  }
  export interface DiagnosticCollection extends Disposable {
    set(uri: Uri, diagnostics: readonly Diagnostic[] | undefined): void;
    clear(): void;
  }
  export class CodeActionKind {
    static readonly QuickFix: CodeActionKind;
    readonly value: string;
  }
  export class CodeAction {
    constructor(title: string, kind?: CodeActionKind);
    title: string;
    diagnostics?: Diagnostic[];
    command?: Command;
  }
  export interface CodeActionContext {
    readonly diagnostics: readonly Diagnostic[];
  }
  export interface CodeActionProvider {
    provideCodeActions(document: TextDocument, range: Range, context: CodeActionContext, token: CancellationToken): CodeAction[];
  }
  export enum ProgressLocation {
    SourceControl = 1,
    Window = 10,
    Notification = 15,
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
  export interface ViewBadge {
    readonly tooltip: string;
    readonly value: number;
  }
  export interface WebviewView {
    description?: string;
    badge?: ViewBadge;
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
  export class ThemeColor {
    constructor(id: string);
  }
  export enum ConfigurationTarget {
    Global = 1,
    Workspace = 2,
    WorkspaceFolder = 3,
  }
  export enum TreeItemCollapsibleState {
    None = 0,
    Collapsed = 1,
    Expanded = 2,
  }
  export class ThemeIcon {
    constructor(id: string, color?: ThemeColor);
    readonly id: string;
  }
  export interface Command {
    command: string;
    title: string;
    arguments?: unknown[];
  }
  export class TreeItem {
    constructor(label: string, collapsibleState?: TreeItemCollapsibleState);
    label?: string;
    id?: string;
    description?: string | boolean;
    tooltip?: string;
    iconPath?: ThemeIcon;
    contextValue?: string;
    command?: Command;
    collapsibleState?: TreeItemCollapsibleState;
  }
  export interface TreeDataProvider<T> {
    onDidChangeTreeData?: Event<T | undefined | null | void>;
    getTreeItem(e: T): unknown;
    getChildren(e?: T): T[] | PromiseLike<T[]>;
  }
  export interface TreeView<T> extends Disposable {
    description?: string;
    title?: string;
    /** Words over the tree; none: undefined. */
    message?: string;
  }
  export interface QuickPickItem {
    label: string;
    description?: string;
    detail?: string;
  }
  export interface StatusBarItem {
    text: string;
    tooltip: string | undefined;
    command: string | undefined;
    backgroundColor: ThemeColor | undefined;
    name: string | undefined;
    show(): void;
    hide(): void;
    dispose(): void;
  }
  export interface WorkspaceConfiguration {
    get<T>(key: string): T | undefined;
    update(key: string, value: unknown, target?: ConfigurationTarget | boolean): PromiseLike<void>;
  }
  export interface ConfigurationChangeEvent {
    affectsConfiguration(section: string): boolean;
  }
  export interface Extension<T> {
    readonly id: string;
    readonly packageJSON: unknown;
  }
  export interface ExtensionContext {
    readonly extension: Extension<unknown>;
    readonly extensionUri: Uri;
    readonly extensionPath: string;
    readonly subscriptions: { dispose(): unknown }[];
  }
  export interface WindowState {
    readonly focused: boolean;
    /** Whether the window was used lately. */
    readonly active?: boolean;
  }
  export namespace window {
    const state: WindowState | undefined;
    const onDidChangeWindowState: Event<WindowState> | undefined;
    function registerWebviewViewProvider(
      id: string,
      p: WebviewViewProvider,
      o?: { webviewOptions?: { retainContextWhenHidden?: boolean } },
    ): Disposable;
    function createTreeView<T>(id: string, o: { treeDataProvider: TreeDataProvider<T>; showCollapseAll?: boolean }): TreeView<T>;
    function showQuickPick<T extends QuickPickItem>(
      items: readonly T[] | PromiseLike<readonly T[]>,
      o?: { placeHolder?: string; title?: string; matchOnDescription?: boolean; matchOnDetail?: boolean },
    ): PromiseLike<T | undefined>;
    function showInputBox(o?: { title?: string; prompt?: string; placeHolder?: string; value?: string }): PromiseLike<string | undefined>;
    function withProgress<R>(
      o: { location: ProgressLocation | { viewId: string }; title?: string; cancellable?: boolean },
      task: (progress: { report(v: { message?: string }): void }, token: CancellationToken) => PromiseLike<R>,
    ): PromiseLike<R>;
    function showErrorMessage(message: string, ...items: string[]): PromiseLike<string | undefined>;
    function showOpenDialog(o: {
      canSelectFiles?: boolean;
      canSelectFolders?: boolean;
      canSelectMany?: boolean;
      title?: string;
      openLabel?: string;
    }): PromiseLike<Uri[] | undefined>;
    function createOutputChannel(name: string): OutputChannel;
    function createTerminal(o: { name?: string; shellPath?: string }): Terminal;
    function createStatusBarItem(a?: StatusBarAlignment, priority?: number): StatusBarItem;
    const activeTextEditor: TextEditor | undefined;
    const onDidChangeActiveTextEditor: Event<unknown>;
    const onDidChangeTextEditorSelection: Event<unknown>;
    const tabGroups: { readonly all: readonly TabGroup[]; readonly onDidChangeTabs: Event<unknown>; close(tab: Tab): PromiseLike<boolean> };
    function showTextDocument(d: TextDocument, o?: { selection?: Range; preview?: boolean }): PromiseLike<TextEditor>;
    function showWarningMessage(message: string, ...items: (string | { modal?: boolean; detail?: string })[]): PromiseLike<string | undefined>;
    function showInformationMessage(message: string, ...items: (string | { modal?: boolean })[]): PromiseLike<string | undefined>;
  }
  export interface Terminal {
    sendText(text: string, addNewLine?: boolean): void;
    show(preserveFocus?: boolean): void;
  }
  export namespace env {
    function openExternal(u: Uri): PromiseLike<boolean>;
    /** `ssh-remote`, `wsl`, `dev-container` ... when the extension runs on another machine; undefined on this computer. */
    const remoteName: string | undefined;
    const clipboard: { writeText(text: string): PromiseLike<void> };
  }
  export namespace extensions {
    function getExtension(id: string): Extension<unknown> | undefined;
    const onDidChange: Event<void>;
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
    const isTrusted: boolean;
    const textDocuments: readonly TextDocument[];
    const onDidChangeTextDocument: Event<{ readonly document: TextDocument }>;
    const onDidSaveTextDocument: Event<TextDocument>;
    const onDidCloseTextDocument: Event<TextDocument>;
    function registerTextDocumentContentProvider(scheme: string, p: TextDocumentContentProvider): Disposable;
    function openTextDocument(u: Uri): PromiseLike<TextDocument>;
    function applyEdit(e: WorkspaceEdit): PromiseLike<boolean>;
  }
  export namespace languages {
    function getDiagnostics(u: Uri): Diagnostic[];
    function createDiagnosticCollection(name?: string): DiagnosticCollection;
    function registerCodeActionsProvider(selector: { scheme: string }, p: CodeActionProvider, meta?: { providedCodeActionKinds?: readonly CodeActionKind[] }): Disposable;
    const onDidChangeDiagnostics: Event<{ readonly uris: readonly Uri[] }>;
  }
  export interface CancellationToken {
    readonly isCancellationRequested: boolean;
    readonly onCancellationRequested: Event<unknown>;
  }
  export class EventEmitter<T> {
    readonly event: Event<T>;
    fire(data: T): void;
    dispose(): void;
  }
  export class McpHttpServerDefinition {
    constructor(label: string, uri: Uri, headers?: Record<string, string>, version?: string);
    readonly label: string;
    readonly uri: Uri;
    headers: Record<string, string>;
    version?: string;
  }
  export interface McpServerDefinitionProvider {
    onDidChangeMcpServerDefinitions?: Event<void>;
    provideMcpServerDefinitions(token: CancellationToken): PromiseLike<McpHttpServerDefinition[]>;
    resolveMcpServerDefinition?(server: McpHttpServerDefinition, token: CancellationToken): PromiseLike<McpHttpServerDefinition | undefined>;
  }
  export namespace lm {
    function registerMcpServerDefinitionProvider(id: string, provider: McpServerDefinitionProvider): Disposable;
  }
}
