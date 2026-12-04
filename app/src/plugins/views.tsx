// The UI of built-in plugins compiled into the app: the views they draw (`native` panels in their manifests),
// their widgets and the issue menu. Duolo's own UI imports plugin code from here only (checked by
// crates/duolo-plugin-host/tests/boundary.rs), and shows a view only while the plugin offering it is on
// (`useViewPlugin`), calling it as that plugin.
import type { NativeView } from "../lib/api";
import { DatabaseDialog } from "./database/DatabaseDialog";

export { ChangesPanel } from "./changes/ChangesPanel";
export { ReviewPanel } from "./review/ReviewPanel";
export { ShellPanel, useShellPanel } from "./terminal/ShellPanel";
export { IssueMenu, looksLikeIssue } from "./github-issues/IssueMenu";
export { SidebarWidgets, WidgetLauncher } from "./widgets/Widgets";

/** Views that open as a window over the app for a project (with a task first, when opened from one). */
export const WINDOWS: Partial<Record<NativeView, typeof DatabaseDialog>> = { database: DatabaseDialog };
