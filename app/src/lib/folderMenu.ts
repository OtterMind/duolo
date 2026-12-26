import type { useT } from "../i18n";
import { api } from "./api";
import { isMac } from "./platform";
import { isSsh } from "./remoteLinks";

/** The menu entry that shows a folder: in the file manager, or in VS Code when it is on a server. */
export function folderEntry(t: ReturnType<typeof useT>, path: string, host: string | undefined, onError: (err: unknown) => void) {
  if (isSsh(host)) return { label: t("task.openVscode"), run: () => void api.hostOpenVscode(host, path).catch(onError) };
  return { label: t(isMac ? "task.reveal" : "task.openFolder"), run: () => void api.reveal(path, host).catch(onError) };
}
