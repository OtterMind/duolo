import { Component, useState, type ErrorInfo, type ReactNode } from "react";
import { RotateCw, TriangleAlert } from "lucide-react";

import { useT } from "../i18n";
import { reportError } from "../lib/errorReport";
import { LogsDialog } from "./ErrorReports";

interface Props {
  /** `window`: the whole window failed, the way on is reloading it; `pane`: one task's page, the rest keeps working;
   *  `plugin`: one built-in plugin's window. */
  scope: "window" | "pane" | "plugin";
  /** Closes the plugin's window. A plugin's component without one shows nothing when it fails. */
  onClose?(): void;
  children: ReactNode;
}

/**
 * Catches an error thrown while rendering what it wraps. Without one React unmounts the whole tree and the window
 * stays an empty background, also after a restart when the same task opens again. Shows what failed instead and writes
 * it to the log with the component stack.
 */
export class ErrorBoundary extends Component<Props, { error: Error | null }> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: unknown) {
    return { error: error instanceof Error ? error : new Error(String(error)) };
  }

  componentDidCatch(error: unknown, info: ErrorInfo) {
    reportError(this.props.scope, error, `render (${this.props.scope}): ${String(error)}`, info.componentStack ?? "");
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    const { scope, onClose } = this.props;
    if (scope === "plugin" && !onClose) return null;
    return <Crashed scope={scope} error={error} onRetry={() => this.setState({ error: null })} onClose={onClose} />;
  }
}

const TITLES = { window: "crash.window", pane: "crash.pane", plugin: "crash.plugin" } as const;

function Crashed({ scope, error, onRetry, onClose }: Omit<Props, "children"> & { error: Error; onRetry(): void }) {
  const t = useT();
  const [logs, setLogs] = useState(false);
  return (
    <div className={`crashed is-${scope}`} role="alert">
      <TriangleAlert size={20} strokeWidth={1.75} className="dim" />
      <div className="crashed-title">{t(TITLES[scope])}</div>
      <code className="crashed-detail">{error.message || String(error)}</code>
      <button className="btn" onClick={scope === "window" ? () => location.reload() : onRetry}>
        <RotateCw size={12} strokeWidth={1.75} />
        {t(scope === "window" ? "crash.reload" : "crash.retry")}
      </button>
      <button className="btn small" onClick={() => setLogs(true)}>{t("logs.send")}</button>
      {logs && <LogsDialog onClose={() => setLogs(false)} />}
      {onClose && (
        <button className="btn" onClick={onClose}>
          {t("common.collapse")}
        </button>
      )}
    </div>
  );
}
