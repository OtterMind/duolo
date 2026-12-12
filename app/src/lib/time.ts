import { useEffect, useState } from "react";
import { pollVisible } from "./visibility";

/** The time in seconds, updated every second while `active`. */
export function useNow(active: boolean) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    if (!active) return;
    return pollVisible(() => setNow(Date.now() / 1000), 1000);
  }, [active]);
  return now;
}
