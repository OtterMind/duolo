// The client library a database's driver loads (Oracle Instant Client, IBM's driver for Db2, DuckDB): this card says
// whether it is there and installs it when it isn't (docs/plugin-database.md). Duolo downloads the maker's own package
// into its data folder.
import { createContext, useCallback, useContext, useEffect, useState } from "react";
import { Check, Copy, Download, FileArchive, FolderOpen, RotateCw } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { errorMessage, useT } from "../../i18n";
import { isMac } from "../../lib/platform";
import { Db } from "./DatabaseDialog";
import type { ClientSource, ClientStatus, DatabaseDriver } from "./api";

/** The agent a command can go to: the writer of the task the window was opened from. */
export const AgentOfTask = createContext<{ task: number; agent: number } | null>(null);

const mb = (bytes: number) => Math.round(bytes / 1_000_000);

/** `quiet`: nothing while the client is there (in a connection's query view); else a line saying which one. */
export function ClientLibrary({ driver, quiet = false }: { driver: DatabaseDriver; quiet?: boolean }) {
  const { kind } = driver;
  const client = driver.client ?? "";
  const db = useContext(Db);
  const agent = useContext(AgentOfTask);
  const t = useT();
  const [status, setStatus] = useState<ClientStatus | null>(null);
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const [asked, setAsked] = useState(false);
  const refresh = useCallback(() => {
    if (!db) return;
    db.client(kind).then(setStatus, (e) => setError(errorMessage(t, e)));
  }, [db, kind, t]);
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
        {t("db.client.ready", { client, version: status.version ?? "" })}
      </span>
    );
  }
  const install = (source: ClientSource) => {
    setError("");
    db.installClient(kind, source).then(setStatus, (e) => setError(errorMessage(t, e)));
  };
  const choose = async (directory: boolean) => {
    try {
      const path = await open({
        directory,
        multiple: false,
        filters: directory ? undefined : [{ name: client, extensions: isMac ? ["dmg", "zip", "gz"] : ["zip", "gz"] }],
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
        <span>{total ? t("db.client.downloading", { client, done: mb(done), total: mb(total) }) : t("db.client.unpacking", { client })}</span>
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
        <strong>{t("db.client.setupTitle", { client })}</strong>
        <p className="db-note">{command ? t("db.client.setup") : t("db.client.restart", { client })}</p>
        {command && (
          <div className="db-client-command">
            <code className="mono grow">{command}</code>
            <button
              type="button"
              className="icon-btn"
              title={t("db.client.copy")}
              aria-label={t("db.client.copy")}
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
                void db.askAgent(agent.task, agent.agent, t("db.client.agentPrompt", { client, command })).then(
                  () => setAsked(true),
                  (e) => setError(errorMessage(t, e)),
                )
              }
            >
              {t(asked ? "db.client.agentAsked" : "db.client.askAgent")}
            </button>
          )}
          <button type="button" className="btn small" onClick={refresh}>
            <RotateCw size={12} />
            {t("db.client.checkAgain")}
          </button>
        </div>
      </div>
    );
  }

  const names = { client, database: driver.name };
  return (
    <div className="db-client">
      <strong>{t("db.client.missingTitle", { client })}</strong>
      <p className="db-note">
        {status.package ? t("db.client.missing", { ...names, size: mb(status.package.size) }) : t("db.client.missingNoPackage", names)}{" "}
        <button type="button" className="link-btn" onClick={() => void db.openUrl(status.license).catch((e) => setError(errorMessage(t, e)))}>
          {t("db.client.license")}
        </button>
      </p>
      {failed && <span className="db-hint is-bad">{failed}</span>}
      <div className="db-client-actions">
        {status.package && (
          <button type="button" className="btn small primary" onClick={() => install({ from: "download" })}>
            <Download size={12} />
            {t("db.client.download")}
          </button>
        )}
        <button type="button" className="btn small" onClick={() => void choose(false)}>
          <FileArchive size={12} />
          {t("db.client.fromFile")}
        </button>
        <button type="button" className="btn small" onClick={() => void choose(true)}>
          <FolderOpen size={12} />
          {t("db.client.fromFolder")}
        </button>
      </div>
    </div>
  );
}
