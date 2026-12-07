import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type AccountUsage, type AgentAccount } from "./api";
import { pollAgentUsage } from "./usagePolling";

/** The settings table and the task popover read the same account list on their respective hosts. */
export function useAccountUsage(agent: string, task: number | undefined, onError: (error: unknown) => void) {
  const [accounts, setAccounts] = useState<AgentAccount[] | null>(null);
  const [rows, setRows] = useState<AccountUsage[]>([]);
  const poll = useRef<ReturnType<typeof pollAgentUsage> | null>(null);
  const revision = useRef(0);

  const loadAccounts = useCallback(async () => {
    const version = ++revision.current;
    try {
      const list = await api.agentAccounts(agent, task);
      if (version === revision.current) setAccounts(list);
    } catch (error) {
      if (version === revision.current) onError(error);
    }
  }, [agent, task, onError]);

  useEffect(() => {
    const current = pollAgentUsage(agent, task, setRows, onError);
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
