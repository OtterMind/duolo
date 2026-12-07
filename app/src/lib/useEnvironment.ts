// The environment check (which agents are installed, signed in…) and where it is, for the whole app.

import { useCallback, useRef, useState } from "react";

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
