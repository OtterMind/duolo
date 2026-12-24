import { useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { FolderSearch } from "lucide-react";

import { useT } from "../i18n";
import { api } from "../lib/api";
import type { AgentOption } from "../lib/agents";
import { isWindows } from "../lib/platform";

/**
 * For an agent installed where Duolo doesn't look: the user picks its program. The backend runs it once and refuses
 * another program, saying which one is needed. An icon beside "Install" in a list; with its words where there is room.
 */
export function LocateAgent({
  agent,
  icon = false,
  onBusy,
  onLocated,
  onError,
}: {
  agent: AgentOption;
  icon?: boolean;
  /** Choosing or checking, until `onLocated` or `onError`. */
  onBusy?(busy: boolean): void;
  onLocated(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const title = t("agentLocate.title", { command: agent.command });
  const locate = async () => {
    setBusy(true);
    onBusy?.(true);
    try {
      const path = await openDialog({
        title,
        // npm leaves three files of one name on Windows; only these start.
        filters: isWindows ? [{ name: agent.command, extensions: ["exe", "cmd", "bat"] }] : undefined,
      });
      if (typeof path !== "string") return;
      await api.setAgentLocation(agent.id, path);
      onLocated();
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
      onBusy?.(false);
    }
  };
  return (
    <button
      className={icon ? "icon-btn" : "btn small"}
      title={title}
      aria-label={title}
      disabled={busy}
      onClick={() => void locate()}
    >
      <FolderSearch size={13} strokeWidth={1.75} />
      {!icon && t(busy ? "agentLocate.checking" : "agentLocate.choose")}
    </button>
  );
}
