import { useCallback, useEffect, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { Check, Copy, FileText, FolderOpen, Link2, Pencil, Play, Plus, RefreshCw, RotateCcw, Server, Square, Trash2 } from "lucide-react";

import { errorMessage, useT } from "../i18n";
import { api, type LocalServerConfig, type LocalServerStatus, type RelayClientView, type RelayInvite } from "../lib/api";
import { forgetHost, refreshHosts, useHosts, type HostInfo, type HostStatus } from "../lib/hosts";
import { Confirm, type ConfirmSpec } from "./Confirm";

const ICON = { size: 14, strokeWidth: 1.75 } as const;
const RELAY_POLL_MS = 3000;

/**
 * Settings → Servers (docs/design/multi-user-server.md): manages connections to persistent remote Duolo servers
 * (via relay invite link or direct `ws://` / `wss://`), plus this computer's independent background server daemon.
 */
export function ServerSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const allHosts = useHosts();
  const servers = allHosts.filter((h) => h.kind === "remote" || h.kind === "relay" || h.id.startsWith("server:"));

  const [adding, setAdding] = useState(servers.length === 0);
  const [connectMode, setConnectMode] = useState<"link" | "direct">("link");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [token, setToken] = useState("");
  const [inviteInput, setInviteInput] = useState("");
  const [busyKeys, setBusyKeys] = useState<Record<string, number>>({});
  const [log, setLog] = useState<{ host: string; name: string; text: string } | null>(null);
  const [confirm, setConfirm] = useState<ConfirmSpec | null>(null);

  const [localStatus, setLocalStatus] = useState<LocalServerStatus | null>(null);
  const [localConfig, setLocalConfig] = useState<LocalServerConfig | null>(null);
  const [localOpen, setLocalOpen] = useState(false);
  const [localListen, setLocalListen] = useState("");
  const [localToken, setLocalToken] = useState("");
  const [localWorkspace, setLocalWorkspace] = useState("");
  const [localDataDir, setLocalDataDir] = useState("");
  const [localRelayOn, setLocalRelayOn] = useState(true);
  const [localRelayUrl, setLocalRelayUrl] = useState("");

  const [inviteOpen, setInviteOpen] = useState(false);
  const [inviteUser, setInviteUser] = useState("");
  const [inviteWorkspace, setInviteWorkspace] = useState("");
  const [invite, setInvite] = useState<RelayInvite | null>(null);
  const [copied, setCopied] = useState(false);
  const [relayClients, setRelayClients] = useState<RelayClientView[]>([]);

  const isBusy = (key: string) => (busyKeys[key] ?? 0) > 0;
  const editingServer = editingId ? servers.find((s) => s.id === editingId) ?? null : null;
  const showForm = adding || servers.length === 0;

  const pickFolder = (title: string, onPick: (dir: string) => void) => {
    void openDialog({ directory: true, title }).then((picked) => {
      if (typeof picked === "string" && picked.trim()) onPick(picked);
    }, onError);
  };

  const refreshLocalStatusAndClients = useCallback(async () => {
    const status = await api.localServerStatus();
    setLocalStatus(status);
    if (status?.relay) {
      setRelayClients(await api.localServerRelayClients().catch(() => []));
    } else {
      setRelayClients([]);
    }
  }, []);

  const loadLocal = useCallback(async () => {
    const [status, cfg] = await Promise.all([api.localServerStatus(), api.localServerConfig()]);
    setLocalStatus(status);
    setLocalConfig(cfg);
    setLocalDataDir(cfg.dataDir);
    if (status?.relay) {
      setRelayClients(await api.localServerRelayClients().catch(() => []));
    } else {
      setRelayClients([]);
    }
  }, []);

  useEffect(() => {
    let active = true;
    void Promise.all([api.localServerStatus(), api.localServerConfig()]).then(
      async ([status, cfg]) => {
        if (!active) return;
        setLocalStatus(status);
        setLocalConfig(cfg);
        setLocalDataDir(cfg.dataDir);
        if (status?.relay) {
          const clients = await api.localServerRelayClients().catch(() => []);
          if (active) setRelayClients(clients);
        }
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, []);

  const shouldPollLocal = Boolean(
    localStatus?.relay && (!localStatus.relay.connected || inviteOpen),
  );
  useEffect(() => {
    if (!shouldPollLocal) return;
    const timer = setInterval(() => {
      if (!document.hidden) {
        void refreshLocalStatusAndClients().catch(() => {});
      }
    }, RELAY_POLL_MS);
    return () => clearInterval(timer);
  }, [shouldPollLocal, refreshLocalStatusAndClients]);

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
    setInviteInput("");
    setAdding(false);
  };

  const startEdit = (server: HostInfo) => {
    setConnectMode(server.kind === "relay" ? "link" : "direct");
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

  const applyDataDirChange = (nextDir: string | null) => {
    run("local-data-dir", async () => {
      const cfg = await api.setLocalServerDataDir(nextDir);
      setLocalConfig(cfg);
      setLocalDataDir(cfg.dataDir);
      await refreshLocalStatusAndClients();
    });
  };

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (editingId && editingServer?.kind === "relay") {
      run("form", async () => {
        await api.hostRename(editingId, name.trim());
        await refreshHosts();
        resetForm();
      });
      return;
    }
    if (connectMode === "link" && !editingId) {
      if (!inviteInput.trim()) return;
      run("form", async () => {
        await api.hostAddRelayLink({
          link: inviteInput.trim(),
          name: name.trim() || null,
        });
        await refreshHosts();
        resetForm();
      });
      return;
    }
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

  const copyInvite = () => {
    if (!invite) return;
    void navigator.clipboard.writeText(invite.link).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    });
  };

  const performRemoveServer = async (server: HostInfo) => {
    await api.hostRemove(server.id);
    forgetHost(server.id);
    if (editingId === server.id) resetForm();
    if (log?.host === server.id) setLog(null);
  };

  const requestRemoveServer = (server: HostInfo) => {
    if (server.kind === "relay") {
      setConfirm({
        title: t("server.removeConfirmTitle", { name: server.name }),
        body: t("server.removeRelayBody"),
        action: t("server.remove"),
        danger: true,
        run: () => performRemoveServer(server),
      });
      return;
    }
    run(server.id, () => performRemoveServer(server));
  };

  const performStopLocal = async () => {
    await api.localServerStop();
    setLocalStatus(null);
    setInvite(null);
    setInviteOpen(false);
    setRelayClients([]);
  };

  const requestStopLocal = () => {
    if (localStatus && localStatus.liveAgents > 0) {
      setConfirm({
        title: t("server.localStopConfirmTitle"),
        body: t("server.localStopConfirmBody", { agents: localStatus.liveAgents }),
        action: t("server.localStop"),
        danger: true,
        run: performStopLocal,
      });
      return;
    }
    run("local-stop", performStopLocal);
  };

  const requestRevokeClient = (client: RelayClientView) => {
    setConfirm({
      title: t("server.revokeConfirmTitle", { name: client.name }),
      body: t("server.revokeConfirmBody"),
      action: t("server.relayRevoke"),
      danger: true,
      run: async () => {
        await api.localServerRelayRevoke(client.deviceId);
        await refreshLocalStatusAndClients();
      },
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
                {server.kind === "relay" ? (
                  <Link2 size={15} strokeWidth={1.75} className="dim" />
                ) : (
                  <Server size={15} strokeWidth={1.75} className="dim" />
                )}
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
                  onClick={() => requestRemoveServer(server)}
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
          {!editingId && (
            <div className="add-form-row" style={{ marginBottom: 4 }}>
              <button
                type="button"
                className={`btn small${connectMode === "link" ? " primary" : ""}`}
                onClick={() => setConnectMode("link")}
              >
                <Link2 {...ICON} />
                {t("server.modeLink")}
              </button>
              <button
                type="button"
                className={`btn small${connectMode === "direct" ? " primary" : ""}`}
                onClick={() => setConnectMode("direct")}
              >
                <Server {...ICON} />
                {t("server.modeDirect")}
              </button>
            </div>
          )}

          {editingId && editingServer?.kind === "relay" ? (
            <>
              {editingServer.url && <div className="settings-hint">{editingServer.url}</div>}
              <input
                autoFocus={adding}
                className="text-input"
                value={name}
                placeholder={t("server.name")}
                aria-label={t("server.name")}
                onChange={(e) => setName(e.target.value)}
              />
            </>
          ) : connectMode === "link" && !editingId ? (
            <>
              <input
                autoFocus={adding}
                className="text-input mono"
                value={inviteInput}
                placeholder={t("server.linkPlaceholder")}
                aria-label={t("server.linkPlaceholder")}
                spellCheck={false}
                onChange={(e) => setInviteInput(e.target.value)}
              />
              <input
                className="text-input"
                value={name}
                placeholder={t("server.name")}
                aria-label={t("server.name")}
                onChange={(e) => setName(e.target.value)}
              />
            </>
          ) : (
            <>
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
            </>
          )}

          <div className="add-form-row">
            <span className="grow" />
            {servers.length > 0 && (
              <button type="button" className="btn small" onClick={resetForm}>
                {t("common.cancel")}
              </button>
            )}
            <button
              type="submit"
              className="btn small primary"
              disabled={
                (editingId && editingServer?.kind === "relay"
                  ? false
                  : connectMode === "link" && !editingId
                    ? !inviteInput.trim()
                    : !url.trim()) || isBusy("form")
              }
            >
              {editingId
                ? editingServer?.kind === "relay"
                  ? t("projectSetup.save")
                  : t("server.save")
                : t("server.connect")}
            </button>
          </div>
        </form>
      ) : (
        <div className="settings-actions">
          <button
            className="btn small"
            onClick={() => {
              setEditingId(null);
              setConnectMode("link");
              setName("");
              setUrl("");
              setToken("");
              setInviteInput("");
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

      <div className="settings-group-title" style={{ marginTop: 18 }}>
        {t("server.localTitle")}
      </div>
      <p className="account-intro">{t("server.localIntro")}</p>
      <div className="settings-card">
        <div className="settings-row">
          <Server size={15} strokeWidth={1.75} className="dim" />
          <span className="grow">
            {localStatus ? localStatus.url : t("server.localStopped")}
            <span className="settings-hint">
              {(localStatus
                ? [
                    t("server.localRunning", {
                      pid: localStatus.pid,
                      users: localStatus.activeUsers.length,
                      agents: localStatus.liveAgents,
                    }),
                    ...(localStatus.dataDir ? [t("server.localDataDirShown", { path: localStatus.dataDir })] : []),
                    ...(localStatus.relay
                      ? localStatus.relay.connected
                        ? [t("server.relayOnline", { relay: localStatus.relay.relay })]
                        : [
                            t("server.relayConnecting", { relay: localStatus.relay.relay }),
                            ...(localStatus.relay.error ? [localStatus.relay.error] : []),
                          ]
                      : []),
                  ]
                : localConfig
                  ? [t("server.localDataDirShown", { path: localConfig.dataDir })]
                  : []
              ).join(" · ")}
            </span>
          </span>
          <button
            className="icon-btn"
            title={t("server.localRefresh")}
            aria-label={t("server.localRefresh")}
            disabled={isBusy("local-refresh")}
            onClick={() => run("local-refresh", loadLocal)}
          >
            <RefreshCw {...ICON} />
          </button>
          {localStatus ? (
            <>
              {localStatus.relay && (
                <button
                  className="btn small primary"
                  disabled={isBusy("local-invite")}
                  onClick={() => setInviteOpen((open) => !open)}
                >
                  <Link2 {...ICON} />
                  {t("server.relayInviteBtn")}
                </button>
              )}
              <button
                className="btn small"
                disabled={isBusy("local-stop")}
                onClick={requestStopLocal}
              >
                <Square {...ICON} />
                {t("server.localStop")}
              </button>
            </>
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
                  dataDir: localDataDir.trim() || null,
                  relay: localRelayOn ? localRelayUrl.trim() : null,
                });
                setLocalStatus(status);
                const cfg = await api.localServerConfig();
                setLocalConfig(cfg);
                setLocalDataDir(cfg.dataDir);
                if (status.relay) {
                  setRelayClients(await api.localServerRelayClients().catch(() => []));
                } else {
                  setRelayClients([]);
                }
                setLocalOpen(false);
              });
            }}
          >
            <label className="settings-row" style={{ padding: 0, cursor: "pointer" }}>
              <input
                type="checkbox"
                checked={localRelayOn}
                onChange={(e) => setLocalRelayOn(e.target.checked)}
              />
              <span className="grow">{t("server.relayEnable")}</span>
            </label>
            {localRelayOn && (
              <input
                className="text-input mono"
                value={localRelayUrl}
                placeholder={t("server.relayUrlPlaceholder")}
                aria-label={t("server.relayUrlPlaceholder")}
                spellCheck={false}
                onChange={(e) => setLocalRelayUrl(e.target.value)}
              />
            )}
            <div className="add-form-row">
              <input
                className="text-input mono grow"
                value={localDataDir}
                placeholder={t("server.localDataDir")}
                aria-label={t("server.localDataDir")}
                spellCheck={false}
                disabled={isBusy("local-data-dir")}
                onChange={(e) => setLocalDataDir(e.target.value)}
              />
              <button
                type="button"
                className="icon-btn"
                title={t("server.browseFolder")}
                aria-label={t("server.browseFolder")}
                disabled={isBusy("local-data-dir")}
                onClick={() =>
                  pickFolder(t("server.localDataDir"), (dir) => {
                    setLocalDataDir(dir);
                    applyDataDirChange(dir);
                  })
                }
              >
                <FolderOpen {...ICON} />
              </button>
              {localConfig?.configuredDataDir && (
                <button
                  type="button"
                  className="icon-btn"
                  title={t("server.resetDefault")}
                  aria-label={t("server.resetDefault")}
                  disabled={isBusy("local-data-dir")}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => applyDataDirChange(null)}
                >
                  <RotateCcw {...ICON} />
                </button>
              )}
            </div>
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
            <div className="add-form-row">
              <input
                className="text-input mono grow"
                value={localWorkspace}
                placeholder={t("server.localWorkspace")}
                aria-label={t("server.localWorkspace")}
                spellCheck={false}
                onChange={(e) => setLocalWorkspace(e.target.value)}
              />
              <button
                type="button"
                className="icon-btn"
                title={t("server.browseFolder")}
                aria-label={t("server.browseFolder")}
                onClick={() => pickFolder(t("server.localWorkspace"), setLocalWorkspace)}
              >
                <FolderOpen {...ICON} />
              </button>
            </div>
            <div className="add-form-row">
              <span className="grow" />
              <button type="button" className="btn small" onClick={() => setLocalOpen(false)}>
                {t("common.cancel")}
              </button>
              <button type="submit" className="btn small primary" disabled={isBusy("local-start") || isBusy("local-data-dir")}>
                {t("server.localStart")}
              </button>
            </div>
          </form>
        )}

        {localStatus?.relay && inviteOpen && (
          <div style={{ padding: "12px 14px", borderTop: "1px solid var(--border)" }}>
            <form
              className="add-form"
              onSubmit={(e) => {
                e.preventDefault();
                run("local-invite", async () => {
                  const res = await api.localServerRelayLink({
                    userId: inviteUser.trim() || null,
                    workspace: inviteWorkspace.trim() || null,
                  });
                  setInvite(res);
                  setCopied(false);
                });
              }}
            >
              <div className="add-form-row">
                <input
                  className="text-input mono grow"
                  value={inviteUser}
                  placeholder={t("server.relayUserPlaceholder")}
                  aria-label={t("server.relayUserPlaceholder")}
                  spellCheck={false}
                  onChange={(e) => setInviteUser(e.target.value)}
                />
                <input
                  className="text-input mono grow"
                  value={inviteWorkspace}
                  placeholder={t("server.localWorkspace")}
                  aria-label={t("server.localWorkspace")}
                  spellCheck={false}
                  onChange={(e) => setInviteWorkspace(e.target.value)}
                />
                <button
                  type="button"
                  className="icon-btn"
                  title={t("server.browseFolder")}
                  aria-label={t("server.browseFolder")}
                  onClick={() => pickFolder(t("server.localWorkspace"), setInviteWorkspace)}
                >
                  <FolderOpen {...ICON} />
                </button>
                <button type="submit" className="btn small primary" disabled={isBusy("local-invite") || !localStatus.relay.connected}>
                  {t("server.relayInviteBtn")}
                </button>
              </div>
            </form>

            {invite && (
              <div style={{ marginTop: 12, display: "flex", gap: 14, alignItems: "center", flexWrap: "wrap" }}>
                <img
                  src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(invite.svg)}`}
                  alt={t("server.relayInviteTitle")}
                  width={156}
                  height={156}
                  style={{ borderRadius: 8, background: "var(--surface)" }}
                />
                <div style={{ flex: 1, minWidth: 220, display: "flex", flexDirection: "column", gap: 8 }}>
                  <div className="settings-hint">{t("server.relayInviteHint")}</div>
                  <input
                    readOnly
                    className="text-input mono"
                    value={invite.link}
                    aria-label={t("server.relayInviteTitle")}
                    onFocus={(e) => e.currentTarget.select()}
                  />
                  <div className="add-form-row">
                    <button type="button" className="btn small primary" onClick={copyInvite}>
                      {copied ? <Check {...ICON} /> : <Copy {...ICON} />}
                      {copied ? t("server.relayCopied") : t("server.relayCopyLink")}
                    </button>
                  </div>
                </div>
              </div>
            )}
          </div>
        )}
      </div>

      {localStatus?.relay && (
        <>
          <div className="settings-group-title" style={{ marginTop: 14 }}>
            {t("server.relayClientsTitle")}
          </div>
          <div className="settings-card">
            {relayClients.length === 0 ? (
              <div className="settings-row">
                <span className="grow settings-hint">{t("server.relayNoClients")}</span>
              </div>
            ) : (
              relayClients.map((client) => (
                <div key={client.deviceId} className="settings-row">
                  <Link2 size={14} strokeWidth={1.75} className="dim" />
                  <span className="grow">
                    {client.name}
                    <span className="settings-hint">
                      {[
                        client.workspace
                          ? t("server.userWorkspace", { user: client.userId, workspace: client.workspace })
                          : t("server.userOnly", { user: client.userId }),
                        client.online ? t("host.connected") : t("server.clientOffline"),
                      ].join(" · ")}
                    </span>
                  </span>
                  <button
                    className="icon-btn"
                    title={t("server.relayRevoke")}
                    aria-label={t("server.relayRevoke")}
                    disabled={isBusy(client.deviceId)}
                    onClick={() => requestRevokeClient(client)}
                  >
                    <Trash2 {...ICON} />
                  </button>
                </div>
              ))
            )}
          </div>
        </>
      )}

      {confirm && <Confirm spec={confirm} onDone={() => setConfirm(null)} onError={onError} />}
    </>
  );
}
