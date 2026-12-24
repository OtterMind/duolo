// The environment check (which agents are installed, signed in…) and where it is, for the whole app.

import { useCallback, useEffect, useRef, useState } from "react";

import { loadPlugins } from "./plugins";
import { api, type Check } from "./api";
import type { EnvStatus } from "./agents";

export interface Environment {
  /** The last answer; null before the first one. A failed check keeps the one before. */
  env: Check[] | null;
  status: EnvStatus;
  /**
   * Checks again, e.g. after installing an agent or turning on an agent plugin, and gives this check's answer (null
   * when it failed) to the caller. The shared answer only takes it if no check was started after it.
   */
  check(): Promise<Check[] | null>;
}

export function useEnvironment(): Environment {
  const [env, setEnv] = useState<Check[] | null>(null);
  const [status, setStatus] = useState<EnvStatus>("checking");
  // Only the latest check started counts: an earlier one answering late must not undo it.
  const latest = useRef(0);
  const check = useCallback(() => {
    const run = ++latest.current;
    setStatus("checking");
    return api.environment().then(
      (checks) => {
        if (run === latest.current) {
          setEnv(checks);
          setStatus("done");
          // The check reads each agent's version: what depends on it (a model picked in the terminal) is known now.
          void loadPlugins().catch(() => {});
        }
        return checks;
      },
      () => {
        if (run === latest.current) {
          setEnv((old) => old ?? []);
          setStatus("failed");
        }
        return null;
      },
    );
  }, []);
  return { env, status, check };
}

/** While something showing the agents' versions is open, coming back to the window checks at most this often. */
const FRESH_MIN_MS = 15 * 1000;

/**
 * For what shows which agents are installed and their versions: checks the environment as it opens, and again when the
 * user comes back to the window with it open (they may have updated an agent in a terminal). Nothing runs once closed.
 */
export function useFreshEnv(refresh: () => void) {
  const run = useRef(refresh);
  run.current = refresh;
  useEffect(() => {
    let last = Date.now();
    run.current();
    const onFocus = () => {
      if (Date.now() - last < FRESH_MIN_MS) return;
      last = Date.now();
      run.current();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, []);
}
