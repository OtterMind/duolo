// What a built-in plugin's panel gets from Duolo: calls made as the plugin, which go through the plugin host's
// capability check like a plugin program's requests.
import type { Project } from "../lib/api";

export interface PanelContext {
  /** The plugin this panel belongs to. */
  plugin: string;
  /** Any plugin method by name (see `duolo_plugin_api::protocol::method`). */
  call<T = unknown>(method: string, params: unknown): Promise<T>;
  /** One of the plugin's own commands (`command/run`), its arguments as one JSON object. */
  command<T = unknown>(name: string, args?: unknown): Promise<T>;
  /** One of the plugin's own commands with its arguments as they are, for commands that take plain strings. */
  run<T = unknown>(name: string, args: string[]): Promise<T>;
}

/** What a built-in plugin's window gets (`views` in `plugins/<folder>/index.tsx`): its context, and the project
 *  (and task) when opened for one, from a project's menu or a task's toolbar; none from the bottom of the sidebar. */
export interface PluginWindowProps {
  ctx: PanelContext;
  project?: Project;
  task?: number | null;
  /** The user's projects, in the sidebar's order. */
  projects?: Project[];
  /** Lets the user look through Duolo's logs and send them to its developers; the number they got, or null. */
  sendLogs?(): Promise<string | null>;
  onDone(): void;
}

/** User-selected context is always reviewed in the composer. A provider cannot submit it. */
export interface Reference {
  label: string;
  /** Stable within a provider. Version is the opaque resource identity, never its address. */
  id?: string;
  source?: string;
  kind?: string;
  summary?: string;
  createdAt?: number;
  version?: string;
  presentation?: "text" | "table" | "code";
  /** A short, display-only hint for terminal references. */
  alias?: string;
  data: Record<string, unknown>;
}
export type ContextChoice = Reference | { label: string; load(): Promise<ContextChoice[]>; search?(term:string):Promise<ContextChoice[]>; more?:boolean };

export interface TaskSource {
  /** Omit this for panels that only publish activity, so they stay out of the picker. */
  choices?(): Promise<ContextChoice[]>;
  /** Already known items for inline search, without opening any resources. */
  suggestions?: ContextChoice[];
  /** A short, task-local activity link beside the composer. */
  activity?: string;
  /** Temporary failure. Preserve drafts but suspend use of these resources until recovery. */
  unavailable?: string;
  /** Active resource versions. Retired references are removed from unsent and recent selections. */
  source?: string;
  versions?: string[];
  attention?: boolean;
}

export interface PluginTaskProps {
  ctx: PanelContext;
  project: string;
  task: number;
  open: boolean;
  /** Changes only when this task's plugin produced new activity or the window resumed. */
  activityRevision: number;
  onSource(source: TaskSource | null): void;
  onReference(ref: Reference): void;
  exportCsv(data: string): Promise<void>;
  onManage(): void;
  onClose(): void;
}
