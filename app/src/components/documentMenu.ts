import type { Translate } from "../i18n";
import type { DocumentMenu } from "../lib/documentLinks";
import { isMac } from "../lib/platform";
import type { MenuEntry } from "./ContextMenu";

/** The right-click menu of a file path in a terminal, the chat or a document. */
export function documentEntries(t: Translate, menu: DocumentMenu): MenuEntry[] {
  return [
    ...(menu.aside ? [{ label: t("files.openAside"), run: menu.aside }] : []),
    { label: t("files.openDefault"), run: menu.outside },
    { label: t(isMac ? "task.reveal" : "task.openFolder"), run: menu.reveal },
    { sep: true },
    { label: t("files.copyPath"), run: menu.copy },
  ];
}
