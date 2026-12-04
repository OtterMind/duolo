import { api, type AccountUsage } from "./api";

/** Poll the local cache more often until the first provider request completes. */
export function pollAccountUsage(task: number, update: (usage: AccountUsage | null) => void) {
  let timer: ReturnType<typeof setTimeout>;
  let request = 0;
  let stopped = false;

  async function refresh(force = false) {
    if (stopped) return;
    const version = ++request;
    clearTimeout(timer);
    let usage: AccountUsage | null = null;
    try {
      usage = await api.accountUsage(task, force);
    } catch {
      // Retry IPC failures at the ordinary polling interval.
    }
    if (stopped || request !== version) return;
    update(usage);
    const pending = usage && usage.checkedAt === null && !usage.problem;
    timer = setTimeout(refresh, pending ? 500 : 60_000);
  }

  void refresh();
  return {
    refresh,
    stop() {
      stopped = true;
      clearTimeout(timer);
    },
  };
}
