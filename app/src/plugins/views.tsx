// The UI of built-in plugins compiled into the app: the windows they draw (`native` panels in their manifests)
// and the issue menu. Duolo's own UI imports plugin code from here only (checked by
// crates/duolo-plugin-host/tests/boundary.rs), and shows a window only while the plugin offering it is on,
// calling it as that plugin.
import type { NativeView } from "../lib/api";
import { DatabaseDialog } from "./database/DatabaseDialog";
import { FeedbackDialog } from "./feedback/FeedbackDialog";

export { IssueMenu, looksLikeIssue } from "./github-issues/IssueMenu";

/** Views that open as a window over the app for a project (with a task first, when opened from one). */
export const WINDOWS: Partial<Record<NativeView, typeof DatabaseDialog>> = { database: DatabaseDialog };

/** Views that open as a window over the app for no project in particular, from a sidebar button. */
export const APP_WINDOWS: Partial<Record<NativeView, typeof FeedbackDialog>> = { feedback: FeedbackDialog };
