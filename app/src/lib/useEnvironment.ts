// The environment check (which agents are installed, signed in…) and where it is, for the whole app.

import { useCallback, useRef, useState } from "react";

import { api, type Check } from "./api";
import type { EnvStatus } from "./agents";

export interface Environment {
  /** The last answer; null before the first one. A failed check keeps the one before. */
  env: Check[] | null;
  status: EnvStatus;
  /** Checks again, e.g. after installing an agent or turning on an agent plugin. */
  check(): void;
  /** An answer obtained elsewhere (the setup dialog checks on its own). */
  accept(checks: Check[]): void;
}

export function useEnvironment(): Environment {
  const [env, setEnv] = useState<Check[] | null>(null);
  const [status, setStatus] = useState<EnvStatus>("checking");
  // Only the latest check counts: an earlier one answering late must not undo it.
  const latest = useRef(0);
  const check = useCallback(() => {
    const run = ++latest.current;
    setStatus("checking");
    api.environment().then(
      (checks) => {
        if (run !== latest.current) return;
        setEnv(checks);
        setStatus("done");
      },
      () => {
        if (run !== latest.current) return;
        setEnv((old) => old ?? []);
        setStatus("failed");
      },
    );
  }, []);
  const accept = useCallback((checks: Check[]) => {
    latest.current++;
    setEnv(checks);
    setStatus("done");
  }, []);
  return { env, status, check, accept };
}
