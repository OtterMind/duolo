import { Smartphone } from "lucide-react";

import { useT } from "../i18n";
import type { Agent } from "../lib/api";

/**
 * Shown while a paired phone shows this agent's terminal: what is typed there arrives here, as if typed here. At the
 * phone's size, it says why the terminal is narrower here and how to get this window's size back.
 */
export function PhoneWatchingBar({ agent }: { agent: Agent }) {
  const t = useT();
  if (!agent.phoneWatching || agent.surface === "chat") return null;
  return (
    <div className="fresh-session" role="status">
      <Smartphone size={14} strokeWidth={1.75} className="dim" />
      <span className="grow">{t(agent.phoneFitted ? "terminal.phoneFitted" : "terminal.phoneWatching")}</span>
    </div>
  );
}
