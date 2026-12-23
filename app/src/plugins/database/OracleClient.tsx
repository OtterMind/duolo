// Oracle's client library (Instant Client): the Oracle driver loads it, and this card says whether it is there and
// installs it when it isn't (docs/plugin-database.md). Duolo downloads Oracle's own package into its data folder.
import { createContext, useCallback, useContext, useEffect, useState } from "react";
import { Check, Copy, Download, FileArchive, FolderOpen, RotateCw } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { errorMessage, useT } from "../../i18n";
import { isMac } from "../../lib/platform";
import { Db } from "./DatabaseDialog";
import type { OracleClientSource, OracleClientStatus } from "./api";

/** The agent a command can go to: the writer of the task the window was opened from. */
export const AgentOfTask = createContext<{ task: number; agent: number } | null>(null);

const LICENSE = "https://www.oracle.com/downloads/licenses/oracle-free-license.html";
const mb = (bytes: number) => Math.round(bytes / 1_000_000);

/** `quiet`: nothing while the client is there (in a connection's query view); else a line saying which one. */
export function OracleClient({ quiet = false }: { quiet?: boolean }) {
  const db = useContext(Db);
  const agent = useContext(AgentOfTask);
  const t = useT();
  const [status, setStatus] = useState<OracleClientStatus | null>(null);
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const [asked, setAsked] = useState(false);
  const refresh = useCallback(() => {
    if (!db) return;
    db.oracleClient().then(setStatus, (e) => setError(errorMessage(t, e)));
  }, [db, t]);
  useEffect(refresh, [refresh]);
  // Only while an install runs, and only while the card is shown.
  useEffect(() => {
    if (status?.state !== "installing") return;
    const timer = setTimeout(refresh, 700);
    return () => clearTimeout(timer);
  }, [status, refresh]);

  if (!db || !status) return null;
  if (status.state === "ready") {
    if (quiet) return null;
    return (
      <span className="db-hint db-client-ready">
        <Check size={12} strokeWidth={2} />
        {t("db.oracle.ready", { version: status.version ?? "" })}
      </span>
    );
  }
  const install = (source: OracleClientSource) => {
    setError("");
    db.installOracleClient(source).then(setStatus, (e) => setError(errorMessage(t, e)));
  };
  const choose = async (directory: boolean) => {
    try {
      const path = await open({
        directory,
        multiple: false,
        filters: directory ? undefined : [{ name: "Instant Client", extensions: isMac ? ["dmg", "zip"] : ["zip"] }],
      });
      if (path) install({ from: directory ? "folder" : "file", path });
    } catch (e) {
      setError(errorMessage(t, e));
    }
  };

  if (status.state === "installing") {
    const { done, total } = status.install;
    const percent = total ? Math.min(100, Math.round((done / total) * 100)) : 0;
    return (
      <div className="db-client" role="status" aria-live="polite">
        <span>{total ? t("db.oracle.downloading", { done: mb(done), total: mb(total) }) : t("db.oracle.unpacking")}</span>
        <div className={`clone-bar${total ? "" : " is-waiting"}`} role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}>
          <span style={{ width: `${percent}%` }} />
        </div>
      </div>
    );
  }

  const failed = status.install.error ?? error;
  if (status.setup) {
    const command = status.setup.join("\n");
    return (
      <div className="db-client">
        <strong>{t("db.oracle.setupTitle")}</strong>
        <p className="db-note">{t(command ? "db.oracle.setup" : "db.oracle.restart")}</p>
        {command && (
          <div className="db-client-command">
            <code className="mono grow">{command}</code>
            <button
              type="button"
              className="icon-btn"
              title={t("db.oracle.copy")}
              aria-label={t("db.oracle.copy")}
              onClick={() => void navigator.clipboard.writeText(command).then(() => setCopied(true))}
            >
              {copied ? <Check size={13} /> : <Copy size={13} />}
            </button>
          </div>
        )}
        {failed && <span className="db-hint is-bad">{failed}</span>}
        <div className="db-client-actions">
          {agent && command && (
            <button
              type="button"
              className="btn small primary"
              disabled={asked}
              onClick={() =>
                void db.askAgent(agent.task, agent.agent, t("db.oracle.agentPrompt", { command })).then(
                  () => setAsked(true),
                  (e) => setError(errorMessage(t, e)),
                )
              }
            >
              {t(asked ? "db.oracle.agentAsked" : "db.oracle.askAgent")}
            </button>
          )}
          <button type="button" className="btn small" onClick={refresh}>
            <RotateCw size={12} />
            {t("db.oracle.checkAgain")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="db-client">
      <strong>{t("db.oracle.missingTitle")}</strong>
      <p className="db-note">
        {status.package ? t("db.oracle.missing", { size: mb(status.package.size) }) : t("db.oracle.missingNoPackage")}{" "}
        <button type="button" className="link-btn" onClick={() => void db.openUrl(LICENSE).catch((e) => setError(errorMessage(t, e)))}>
          {t("db.oracle.license")}
        </button>
      </p>
      {failed && <span className="db-hint is-bad">{failed}</span>}
      <div className="db-client-actions">
        {status.package && (
          <button type="button" className="btn small primary" onClick={() => install({ from: "download" })}>
            <Download size={12} />
            {t("db.oracle.download")}
          </button>
        )}
        <button type="button" className="btn small" onClick={() => void choose(false)}>
          <FileArchive size={12} />
          {t("db.oracle.fromFile")}
        </button>
        <button type="button" className="btn small" onClick={() => void choose(true)}>
          <FolderOpen size={12} />
          {t("db.oracle.fromFolder")}
        </button>
      </div>
    </div>
  );
}
