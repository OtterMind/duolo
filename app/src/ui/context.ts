// What a built-in plugin's panel gets from Duolo: the calls its capabilities allow (they go through the plugin
// host's capability check, like a plugin program's requests) and the components that need the backend.
import type { ComponentType } from "react";

import type { Agent, Changes, FileDiff, LineComment, Task } from "../lib/api";

export interface PanelContext {
  /** The plugin this panel belongs to. */
  plugin: string;
  /** Any plugin method by name (see `duolo_plugin_api::protocol::method`). */
  call<T = unknown>(method: string, params: unknown): Promise<T>;
  /** One of the plugin's own commands (`command/run`), its arguments as one JSON object. */
  command<T = unknown>(name: string, args?: unknown): Promise<T>;
  /** One of the plugin's own commands with its arguments as they are, for commands that take plain strings. */
  run<T = unknown>(name: string, args: string[]): Promise<T>;
  changes(task: number): Promise<Changes>;
  fileDiff(task: number, from: string, to: string, path: string, oldPath: string | null): Promise<FileDiff>;
  sendComments(task: number, comments: LineComment[]): Promise<void>;
  startReview(task: number, reviewer?: string): Promise<void>;
  cancelReview(task: number): Promise<void>;
  decideFinding(task: number, item: number, decision: "accepted" | "must_fix"): Promise<void>;
  /** Text to an agent of the task, as if the user typed it. */
  sendText(task: number, agent: number, text: string): Promise<void>;
  openShell(task: number): Promise<number>;
  closeShell(task: number, agent: number): Promise<void>;
  components: {
    Terminal: ComponentType<{ task: Task; agent: Agent; onError(err: unknown): void }>;
    MergeDialog: ComponentType<{ task: Task; uncommitted: boolean; onDone(): void; onCloseTask(): void }>;
    PrDialog: ComponentType<{ task: Task; uncommitted: boolean; onDone(): void }>;
    Markdown: ComponentType<{ text: string }>;
  };
}
