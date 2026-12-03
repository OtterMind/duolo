import type { ActionStateParams, AgentPromptBefore, Command, CommandResult, CommandRunParams, InitializeParams,
  LogLevel, NotifyParams, Overview, ScheduleFireParams, TaskCreateBefore, TaskEvent, QuotaKind, QuotaEvent } from "./wire.mjs";
export type * from "./wire.mjs";

type EventOf<K> = Extract<TaskEvent, { type: K }> | (K extends QuotaKind ? QuotaEvent & { type: K } : never);
type Awaitable<T> = T | Promise<T>;
type HookPayload = { "task.create.before": TaskCreateBefore; "agent.prompt.before": AgentPromptBefore };

export interface Duolo extends InitializeParams {
  overview(): Promise<Overview>;
  eventsSince(task: number, after: number): Promise<TaskEvent[]>;
  execute(command: Command, id?: string): Promise<CommandResult>;
  notify(options: NotifyParams): Promise<void>;
  log(level: LogLevel, message: string): void;
  terminal: {
    open(task: number): Promise<number>;
    write(task: number, terminal: number, text: string): Promise<void>;
  };
  taskActions: { setState(options: ActionStateParams): Promise<void> };
  storage: {
    get(key: string): Promise<unknown>;
    set(key: string, value: unknown): Promise<void>;
    delete(key: string): Promise<void>;
    keys(): Promise<string[]>;
  };
  commands: { register(id: string, handler: (p: CommandRunParams) => Awaitable<unknown>): void };
  events: { on<K extends TaskEvent["type"] | QuotaKind>(type: K, handler: (e: EventOf<K>, dropped: number) => Awaitable<void>): void };
  hooks: { on<K extends keyof HookPayload>(name: K, handler: (p: HookPayload[K]) => Awaitable<HookPayload[K] | void>): void };
  schedules: { on(id: string, handler: (p: ScheduleFireParams) => Awaitable<void>): void };
}

export interface Plugin {
  activate(duolo: Duolo): Awaitable<void>;
  deactivate?(): Awaitable<void>;
}
export function definePlugin(plugin: Plugin): Plugin;
