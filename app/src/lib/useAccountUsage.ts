import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type AccountUsage, type AgentAccount } from "./api";
import { pollAgentUsage } from "./usagePolling";

/**
 * The settings table and the task popover read the same account list on their respective hosts. The list and the
 * usage are the ones read for this agent and task: null and empty while another agent's or host's are still the last
 * read, so none of its accounts can be picked for this one and its usage isn't shown next to this one's accounts (the
 * default accounts of two agents have the same id).
 */
export function useAccountUsage(agent: string, task: number | undefined, onError: (error: unknown) => void) {
  const key = `${agent}\n${task ?? ""}`;
  const [loaded, setLoaded] = useState<{ key: string; list: AgentAccount[] } | null>(null);
  const accounts = loaded?.key === key ? loaded.list : null;
  const setAccounts = useCallback(
    (update: (list: AgentAccount[]) => AgentAccount[]) =>
      setLoaded((l) => (l && l.key === key ? { key, list: update(l.list) } : l)),
    [key],
  );
  const [usage, setUsage] = useState<{ key: string; rows: AccountUsage[] } | null>(null);
  const rows = useMemo(() => (usage?.key === key ? usage.rows : []), [usage, key]);
  const poll = useRef<ReturnType<typeof pollAgentUsage> | null>(null);
  const revision = useRef(0);

  const loadAccounts = useCallback(async () => {
    const version = ++revision.current;
    try {
      const list = await api.agentAccounts(agent, task);
      if (version === revision.current) setLoaded({ key: `${agent}\n${task ?? ""}`, list });
    } catch (error) {
      if (version === revision.current) onError(error);
    }
  }, [agent, task, onError]);

  useEffect(() => {
    const read = `${agent}\n${task ?? ""}`;
    const current = pollAgentUsage(agent, task, (rows) => setUsage({ key: read, rows }), onError);
    poll.current = current;
    void loadAccounts();
    // A phone or an agent running out switched accounts.
    const switched = listen("accounts-switched", () => void loadAccounts());
    return () => {
      revision.current++;
      current.stop();
      poll.current = null;
      void switched.then((stop) => stop()).catch(console.error);
    };
  }, [agent, task, onError, loadAccounts]);

  const refresh = useCallback(async (force = false) => {
    const current = poll.current;
    const [list] = await Promise.all([current?.refresh(force), loadAccounts()]);
    return current === poll.current ? list : undefined;
  }, [loadAccounts]);

  return { accounts, setAccounts, rows, refresh };
}
