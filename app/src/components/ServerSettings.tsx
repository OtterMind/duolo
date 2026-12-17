import { useEffect, useState } from "react";
import { FileText, Pencil, Play, Plus, RefreshCw, Server, Square, Trash2 } from "lucide-react";

import { errorMessage, useT } from "../i18n";
import { api, type LocalServerStatus } from "../lib/api";
import { forgetHost, refreshHosts, useHosts, type HostInfo, type HostStatus } from "../lib/hosts";

const ICON = { size: 14, strokeWidth: 1.75 } as const;

/**
 * Settings → Servers (docs/design/multi-user-server.md): manages connections to persistent remote Duolo servers
 * (`ws://` or `wss://`), showing each server's connection state, authenticated user and default workspace.
 */
export function ServerSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const allHosts = useHosts();
  const servers = allHosts.filter((h) => h.kind === "remote" || h.id.startsWith("server:"));

  const [adding, setAdding] = useState(servers.length === 0);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [token, setToken] = useState("");
  const [busyKeys, setBusyKeys] = useState<Record<string, number>>({});
  const [log, setLog] = useState<{ host: string; name: string; text: string } | null>(null);
  const [localStatus, setLocalStatus] = useState<LocalServerStatus | null>(null);
  const [localOpen, setLocalOpen] = useState(false);
  const [localListen, setLocalListen] = useState("127.0.0.1:7500");
  const [localToken, setLocalToken] = useState("");
  const [localWorkspace, setLocalWorkspace] = useState("");

  const isBusy = (key: string) => (busyKeys[key] ?? 0) > 0;
  const editingServer = editingId ? servers.find((s) => s.id === editingId) ?? null : null;
  const showForm = adding || servers.length === 0;

  useEffect(() => {
    let active = true;
    void api.localServerStatus().then(
      (status) => {
        if (active) setLocalStatus(status);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, []);

  const statusText = (host: HostInfo) => {
    const s: HostStatus = host.status;
    if (s.state === "connected") {
      const detail =
        s.user && s.workspace
          ? t("server.userWorkspace", { user: s.user, workspace: s.workspace })
          : s.user
            ? t("server.userOnly", { user: s.user })
            : null;
      return [t("host.connected"), ...(detail ? [detail] : [])].join(" · ");
    }
    if (s.state === "connecting") return t("host.connecting");
    if (s.state === "installing") return t("host.installing");
    if (s.state === "stopped") return t("host.stopped");
    return errorMessage(t, s.error);
  };

  const resetForm = () => {
    setEditingId(null);
    setName("");
    setUrl("");
    setToken("");
    setAdding(false);
  };

  const startEdit = (server: HostInfo) => {
    setEditingId(server.id);
    setName(server.name);
    setUrl(server.url ?? "");
    setToken("");
    setAdding(true);
  };

  const run = (key: string, job: () => Promise<unknown>) => {
    setBusyKeys((prev) => ({ ...prev, [key]: (prev[key] ?? 0) + 1 }));
    job()
      .catch(onError)
      .finally(() =>
        setBusyKeys((prev) => {
          const next = (prev[key] ?? 1) - 1;
          if (next <= 0) {
            const copy = { ...prev };
            delete copy[key];
            return copy;
          }
          return { ...prev, [key]: next };
        }),
      );
  };

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!url.trim()) return;
    run("form", async () => {
      await api.hostAddRemote({
        id: editingId,
        name: name.trim() || null,
        url: url.trim(),
        token: token.trim() || null,
      });
      await refreshHosts();
      resetForm();
    });
  };

  return (
    <>
      <p className="account-intro">{t("server.intro")}</p>

      {servers.length > 0 && (
        <div className="settings-card">
          {servers.map((server) => (
            <div key={server.id} className="wsl-distro">
              <div className="settings-row">
                <Server size={15} strokeWidth={1.75} className="dim" />
                <span className="grow">
                  {server.name}
                  <span className="settings-hint">
                    {[...(server.url ? [server.url] : []), statusText(server)].join(" · ")}
                  </span>
                </span>
                {(server.status.state === "failed" || server.status.state === "stopped") && (
                  <button
                    className="btn small"
                    disabled={isBusy(server.id)}
                    onClick={() => run(server.id, () => api.hostReconnect(server.id))}
                  >
                    <RefreshCw {...ICON} />
                    {t("host.reconnect")}
                  </button>
                )}
                <button
                  className="icon-btn"
                  title={t("server.edit")}
                  aria-label={t("server.edit")}
                  onClick={() => startEdit(server)}
                >
                  <Pencil {...ICON} />
                </button>
                <button
                  className="icon-btn"
                  title={t("host.viewLog")}
                  aria-label={t("host.viewLog")}
                  onClick={() =>
                    void api.hostLog(server.id).then((text) => setLog({ host: server.id, name: server.name, text }), onError)
                  }
                >
                  <FileText {...ICON} />
                </button>
                <button
                  className="icon-btn"
                  title={t("server.remove")}
                  aria-label={t("server.remove")}
                  disabled={isBusy(server.id)}
                  onClick={() =>
                    run(server.id, async () => {
                      await api.hostRemove(server.id);
                      forgetHost(server.id);
                      if (editingId === server.id) resetForm();
                      if (log?.host === server.id) setLog(null);
                    })
                  }
                >
                  <Trash2 {...ICON} />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {showForm ? (
        <form className="settings-card add-form" style={{ padding: 14 }} onSubmit={submit}>
          {servers.length === 0 && <div className="settings-hint">{t("server.empty")}</div>}
          <input
            autoFocus={adding}
            className="text-input mono"
            value={url}
            placeholder={t("server.url")}
            aria-label={t("server.url")}
            spellCheck={false}
            onChange={(e) => setUrl(e.target.value)}
          />
          <input
            className="text-input"
            value={name}
            placeholder={t("server.name")}
            aria-label={t("server.name")}
            onChange={(e) => setName(e.target.value)}
          />
          <input
            type="password"
            className="text-input mono"
            value={token}
            placeholder={editingServer?.hasToken ? t("server.tokenKeep") : t("server.token")}
            aria-label={t("server.token")}
            autoComplete="off"
            onChange={(e) => setToken(e.target.value)}
          />
          <div className="add-form-row">
            <span className="grow" />
            {servers.length > 0 && (
              <button type="button" className="btn small" onClick={resetForm}>
                {t("common.cancel")}
              </button>
            )}
            <button type="submit" className="btn small primary" disabled={!url.trim() || isBusy("form")}>
              {editingId ? t("server.save") : t("server.connect")}
            </button>
          </div>
        </form>
      ) : (
        <div className="settings-actions">
          <button
            className="btn small"
            onClick={() => {
              setEditingId(null);
              setName("");
              setUrl("");
              setToken("");
              setAdding(true);
            }}
          >
            <Plus {...ICON} />
            {t("server.add")}
          </button>
        </div>
      )}

      {log && (
        <div className="settings-card">
          <div className="settings-row">
            <span className="grow">{t("host.logOf", { name: log.name })}</span>
            <button className="btn small" onClick={() => setLog(null)}>
              {t("host.hideLog")}
            </button>
          </div>
          <pre className="host-log">{log.text || t("host.logEmpty")}</pre>
        </div>
      )}

      <div className="settings-section-title" style={{ marginTop: 18 }}>
        {t("server.localTitle")}
      </div>
      <p className="account-intro">{t("server.localIntro")}</p>
      <div className="settings-card">
        <div className="settings-row">
          <Server size={15} strokeWidth={1.75} className="dim" />
          <span className="grow">
            {localStatus ? localStatus.url : t("server.localStopped")}
            {localStatus && (
              <span className="settings-hint">
                {t("server.localRunning", {
                  pid: localStatus.pid,
                  users: localStatus.activeUsers.length,
                  agents: localStatus.liveAgents,
                })}
              </span>
            )}
          </span>
          <button
            className="icon-btn"
            title={t("server.localRefresh")}
            aria-label={t("server.localRefresh")}
            disabled={isBusy("local-refresh")}
            onClick={() =>
              run("local-refresh", async () => {
                setLocalStatus(await api.localServerStatus());
              })
            }
          >
            <RefreshCw {...ICON} />
          </button>
          {localStatus ? (
            <button
              className="btn small"
              disabled={isBusy("local-stop")}
              onClick={() =>
                run("local-stop", async () => {
                  await api.localServerStop();
                  setLocalStatus(null);
                })
              }
            >
              <Square {...ICON} />
              {t("server.localStop")}
            </button>
          ) : (
            <button
              className="btn small primary"
              disabled={isBusy("local-start")}
              onClick={() => setLocalOpen((open) => !open)}
            >
              <Play {...ICON} />
              {t("server.localStart")}
            </button>
          )}
        </div>
        {!localStatus && localOpen && (
          <form
            className="add-form"
            style={{ padding: "10px 14px 14px", borderTop: "1px solid var(--border)" }}
            onSubmit={(e) => {
              e.preventDefault();
              run("local-start", async () => {
                const status = await api.localServerStart({
                  listen: localListen.trim() || null,
                  token: localToken.trim() || null,
                  workspace: localWorkspace.trim() || null,
                });
                setLocalStatus(status);
                setLocalOpen(false);
              });
            }}
          >
            <input
              className="text-input mono"
              value={localListen}
              placeholder={t("server.localListen")}
              aria-label={t("server.localListen")}
              spellCheck={false}
              onChange={(e) => setLocalListen(e.target.value)}
            />
            <input
              type="password"
              className="text-input mono"
              value={localToken}
              placeholder={t("server.token")}
              aria-label={t("server.token")}
              autoComplete="off"
              onChange={(e) => setLocalToken(e.target.value)}
            />
            <input
              className="text-input mono"
              value={localWorkspace}
              placeholder={t("server.localWorkspace")}
              aria-label={t("server.localWorkspace")}
              spellCheck={false}
              onChange={(e) => setLocalWorkspace(e.target.value)}
            />
            <div className="add-form-row">
              <span className="grow" />
              <button type="button" className="btn small" onClick={() => setLocalOpen(false)}>
                {t("common.cancel")}
              </button>
              <button type="submit" className="btn small primary" disabled={isBusy("local-start")}>
                {t("server.localStart")}
              </button>
            </div>
          </form>
        )}
      </div>
    </>
  );
}
