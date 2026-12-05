import type { ActionStateParams, AgentPromptBefore, Command, CommandResult, CommandRunParams, GrantSetParams,
  InitializeParams, LogLevel, NotifyParams, Overview, ProjectGrants, ScheduleFireParams, TaskCreateBefore, TaskEvent,
  ToolCallParams, QuotaKind, QuotaEvent } from "./wire.mjs";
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
  secrets: {
    get(key: string): Promise<string | null>;
    set(key: string, value: string): Promise<void>;
    delete(key: string): Promise<void>;
  };
  grants: {
    get(project: string): Promise<ProjectGrants>;
    set(grant: GrantSetParams): Promise<void>;
    inherit(task: number, resource: string): Promise<void>;
  };
  commands: { register(id: string, handler: (p: CommandRunParams) => Awaitable<unknown>): void };
  /** Answers one of the manifest's `agent_tools`; what it returns goes to the agent, a thrown error's message too. */
  tools: { register(name: string, handler: (p: ToolCallParams) => Awaitable<unknown>): void };
  /** Answers one of the manifest's `bot_tools` with the params Duolo Bot passed; return one sentence on what was
   * done (or `{ note }`). A thrown error's message is shown as why it failed. */
  botTools: { register(name: string, handler: (params: Record<string, unknown>) => Awaitable<string | { note: string }>): void };
  events: { on<K extends TaskEvent["type"] | QuotaKind>(type: K, handler: (e: EventOf<K>, dropped: number) => Awaitable<void>): void };
  hooks: { on<K extends keyof HookPayload>(name: K, handler: (p: HookPayload[K]) => Awaitable<HookPayload[K] | void>): void };
  schedules: { on(id: string, handler: (p: ScheduleFireParams) => Awaitable<void>): void };
}

export interface Plugin {
  activate(duolo: Duolo): Awaitable<void>;
  deactivate?(): Awaitable<void>;
}
export function definePlugin(plugin: Plugin): Plugin;
