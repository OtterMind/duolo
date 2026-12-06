import { api, type AccountUsage } from "./api";
import { taskOn } from "./hosts";

const POLL_MS = 60_000;

interface Reader {
  host?: string;
  agent?: string;
  rows: AccountUsage[];
  reload(): Promise<unknown>;
}
const readers = new Set<Reader>();

/** Each view re-reads its own account selection when a sibling sees a new provider result. */
function needsUpdate(reader: Reader, source: Reader, force: boolean) {
  if (reader === source || reader.host !== source.host) return false;
  if (force) return !reader.agent || !source.agent || reader.agent === source.agent;
  return source.rows.some(fresh => reader.rows.some(old =>
    fresh.agent === old.agent && fresh.account === old.account &&
    (fresh.checkedAt !== old.checkedAt || fresh.problem !== old.problem)));
}

function pollUsage<T>(
  task: number | undefined,
  agent: string | undefined,
  read: (force: boolean) => Promise<T>,
  rowsOf: (value: T) => AccountUsage[],
  update: (value: T) => void,
  onError: (error: unknown) => void,
) {
  let timer: ReturnType<typeof setTimeout>;
  let revision = 0;
  let stopped = false;
  let manual: Promise<T | undefined> | undefined;
  const reader: Reader = {
    host: task === undefined ? undefined : taskOn(task)?.host,
    agent, rows: [], reload: () => refresh(false, false),
  };

  async function load(force: boolean, version: number) {
    let next = POLL_MS;
    try {
      const value = await read(force);
      if (stopped || version !== revision) return;
      reader.rows = rowsOf(value);
      update(value);
      if (reader.rows.some(row => row.checkedAt === null && !row.problem)) next = 500;
      return value;
    } catch (error) {
      if (!stopped && version === revision) onError(error);
    } finally {
      if (!stopped && version === revision) timer = setTimeout(() => void refresh(), next);
    }
  }

  async function refresh(force = false, notify = true): Promise<T | undefined> {
    if (stopped) return;
    // A focus or timer read must not supersede a manual request with an older cached value.
    if (manual) return manual;
    clearTimeout(timer);
    const version = ++revision;
    const result = load(force, version);
    if (force) manual = result.finally(() => { manual = undefined; });
    const value = await (manual ?? result);
    if (notify && value !== undefined && !stopped && version === revision) {
      const related = [...readers].filter(other => needsUpdate(other, reader, force));
      await Promise.all(related.map(other => other.reload()));
    }
    return value;
  }

  readers.add(reader);
  void refresh();
  return {
    refresh,
    stop() {
      stopped = true;
      clearTimeout(timer);
      readers.delete(reader);
    },
  };
}

export function pollAccountUsage(task: number, update: (usage: AccountUsage | null) => void) {
  return pollUsage(task, undefined, force => api.accountUsage(task, force),
    usage => usage ? [usage] : [], update, () => update(null));
}

export function pollAgentUsage(
  agent: string, task: number | undefined, update: (rows: AccountUsage[]) => void, onError: (error: unknown) => void,
) {
  return pollUsage(task, agent, force => api.agentUsage(agent, force, task), rows => rows, update, onError);
}
