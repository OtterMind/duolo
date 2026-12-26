import { useCallback, useEffect, useState } from "react";
import { Copy, FileText, RefreshCw, Trash2 } from "lucide-react";

import { errorMessage, useT } from "../i18n";
import { api, type WslDetected } from "../lib/api";
import { forgetHost, useHosts, type HostStatus } from "../lib/hosts";

const ICON = { size: 14, strokeWidth: 1.75 } as const;

/** A command to run in PowerShell, with a button that copies it. */
function CommandLine({ command }: { command: string }) {
  const t = useT();
  return (
    <div className="wsl-command">
      <code className="grow">{command}</code>
      <button
        className="icon-btn"
        title={t("wsl.copyCommand")}
        aria-label={t("wsl.copyCommand")}
        onClick={() => void navigator.clipboard.writeText(command)}
      >
        <Copy {...ICON} />
      </button>
    </div>
  );
}

/** Where a host's connection stands, in words. */
export function useStatusText(): (status: HostStatus) => string {
  const t = useT();
  return (status) =>
    status.state === "connected"
      ? t("host.connected")
      : status.state === "connecting"
        ? t("host.connecting")
        : status.state === "installing"
          ? t("host.installing")
          : status.state === "stopped"
            ? t("host.stopped")
            : errorMessage(t, status.error);
}

/** The end of a host's log. */
export function HostLog({ name, text, onClose }: { name: string; text: string; onClose(): void }) {
  const t = useT();
  return (
    <>
      <div className="settings-row">
        <span className="grow">{t("host.logOf", { name })}</span>
        <button className="btn small" onClick={onClose}>
          {t("host.hideLog")}
        </button>
      </div>
      <pre className="host-log">{text || t("host.logEmpty")}</pre>
    </>
  );
}

/**
 * Settings → Remote hosts → WSL (Windows only, docs/design/wsl-host.md): the distros from the registry, which of them Duolo runs
 * projects in, their connections and logs, and the commands to run when WSL or a distro is missing.
 */
export function WslSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const hosts = useHosts();
  const [detected, setDetected] = useState<WslDetected | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [log, setLog] = useState<{ host: string; text: string } | null>(null);

  const detect = useCallback(() => void api.wslDetect().then(setDetected, onError), [onError]);
  useEffect(detect, [detect]);

  const statusText = useStatusText();

  const run = (key: string, job: () => Promise<unknown>) => {
    setBusy(key);
    job()
      .catch(onError)
      .finally(() => setBusy(null));
  };

  if (!detected) return null;
  return (
    <>
      <p className="account-intro">{t("wsl.intro")}</p>
      {!detected.installed ? (
        <div className="settings-card">
          <div className="settings-row">
            <span className="grow">
              {t("wsl.notInstalled")}
              <span className="settings-hint">{t("wsl.installHint")}</span>
            </span>
          </div>
          <CommandLine command="wsl --install" />
        </div>
      ) : detected.distros.length === 0 ? (
        <div className="settings-card">
          <div className="settings-row">
            <span className="grow">
              {t("wsl.noDistros")}
              <span className="settings-hint">{t("wsl.noDistrosHint")}</span>
            </span>
          </div>
          <CommandLine command="wsl --install -d Ubuntu" />
        </div>
      ) : (
        <div className="settings-card">
          {detected.distros.map((distro) => {
            const id = `wsl:${distro.name}`;
            const host = hosts.find((h) => h.id === id);
            const tags = [`WSL ${distro.version}`, ...(distro.default ? [t("wsl.default")] : [])];
            return (
              <div key={distro.name} className="wsl-distro">
                <div className="settings-row">
                  <span className="grow">
                    {distro.name}
                    <span className="settings-hint">
                      {[...tags, ...(host ? [statusText(host.status)] : [])].join(" · ")}
                    </span>
                  </span>
                  {host ? (
                    <>
                      {(host.status.state === "failed" || host.status.state === "stopped") && (
                        <button className="btn small" disabled={busy === id} onClick={() => run(id, () => api.hostReconnect(id))}>
                          <RefreshCw {...ICON} />
                          {t("host.reconnect")}
                        </button>
                      )}
                      <button
                        className="icon-btn"
                        title={t("host.viewLog")}
                        aria-label={t("host.viewLog")}
                        onClick={() => void api.hostLog(id).then((text) => setLog({ host: id, text }), onError)}
                      >
                        <FileText {...ICON} />
                      </button>
                      <button
                        className="icon-btn"
                        title={t("wsl.stopUsing")}
                        aria-label={t("wsl.stopUsing")}
                        disabled={busy === id}
                        onClick={() => run(id, () => api.hostRemove(id).then(() => forgetHost(id)))}
                      >
                        <Trash2 {...ICON} />
                      </button>
                    </>
                  ) : (
                    <button
                      className="btn small primary"
                      disabled={busy === id}
                      onClick={() => run(id, () => api.hostAddWsl(distro.name))}
                    >
                      {distro.version === 1 ? t("wsl.useAnyway") : t("wsl.use")}
                    </button>
                  )}
                </div>
                {distro.version === 1 && (
                  <div className="settings-row wsl-notice">
                    <span className="grow settings-hint">{t("wsl.version1", { distro: distro.name })}</span>
                  </div>
                )}
                {distro.version === 1 && <CommandLine command={`wsl --set-version ${distro.name} 2`} />}
              </div>
            );
          })}
        </div>
      )}
      <div className="settings-actions">
        <button className="btn small" onClick={detect}>
          <RefreshCw {...ICON} />
          {t("wsl.refresh")}
        </button>
      </div>
      {log && (
        <div className="settings-card">
          <HostLog name={log.host.replace(/^wsl:/, "")} text={log.text} onClose={() => setLog(null)} />
        </div>
      )}
    </>
  );
}
