import { useCallback, useEffect, useId, useState } from "react";
import { FileText, RefreshCw, Square, Trash2, X } from "lucide-react";

import { useT } from "../i18n";
import { api, type SshMode } from "../lib/api";
import { forgetHost, useHosts, type HostInfo } from "../lib/hosts";
import { isWindows } from "../lib/platform";
import { isSsh } from "../lib/remoteLinks";
import { Confirm } from "./Confirm";
import { HostLog, useStatusText, WslSettings } from "./WslSettings";

const ICON = { size: 14, strokeWidth: 1.75 } as const;

/** Settings → Remote hosts: servers over SSH, and on Windows the WSL distros. */
export function HostSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  return (
    <>
      <SshSettings onError={onError} />
      {isWindows && (
        <>
          <h3 className="settings-group-title">{t("settings.wsl")}</h3>
          <WslSettings onError={onError} />
        </>
      )}
    </>
  );
}

/** The servers Duolo runs agents on (docs/design/ssh-host.md): adding one, its connection, log and forwarded ports. */
export function SshSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const servers = useHosts().filter((h) => isSsh(h.id));
  const [names, setNames] = useState<string[]>([]);
  const [target, setTarget] = useState("");
  const [busy, setBusy] = useState(false);
  const list = useId();
  useEffect(() => void api.sshNames().then(setNames, () => {}), []);

  const add = () => {
    setBusy(true);
    api
      .hostAddSsh(target, null)
      .then(() => setTarget(""), onError)
      .finally(() => setBusy(false));
  };
  return (
    <>
      <h3 className="settings-group-title">{t("ssh.title")}</h3>
      <p className="account-intro">{t("ssh.intro")}</p>
      <form
        className="ssh-add"
        onSubmit={(e) => {
          e.preventDefault();
          if (target.trim()) add();
        }}
      >
        <input
          className="text-input"
          list={list}
          placeholder={t("ssh.placeholder")}
          aria-label={t("ssh.placeholder")}
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          value={target}
          onChange={(e) => setTarget(e.target.value)}
        />
        <datalist id={list}>
          {names.filter((name) => !servers.some((s) => s.id === `ssh:${name}`)).map((name) => <option key={name} value={name} />)}
        </datalist>
        <button type="submit" className="btn primary" disabled={busy || !target.trim()}>
          {t("ssh.add")}
        </button>
      </form>
      {servers.length > 0 && (
        <>
          <div className="settings-card">
            {servers.map((server) => <Server key={server.id} server={server} onError={onError} />)}
          </div>
          <p className="settings-hint">{t("ssh.modeHint")}</p>
        </>
      )}
    </>
  );
}

function Server({ server, onError }: { server: HostInfo; onError(err: unknown): void }) {
  const t = useT();
  const statusText = useStatusText();
  const [busy, setBusy] = useState(false);
  const [log, setLog] = useState<string | null>(null);
  const [stopping, setStopping] = useState(false);
  const { id, name, status } = server;
  const connected = status.state === "connected";
  const run = (job: () => Promise<unknown>) => {
    setBusy(true);
    job().catch(onError).finally(() => setBusy(false));
  };
  return (
    <div className="wsl-distro">
      <div className="settings-row ssh-server">
        <span className={status.state === "failed" ? "grow ssh-failed" : "grow"}>
          {name}
          <span className="settings-hint">{statusText(status)}</span>
        </span>
        {status.state === "failed" && status.error.code === "hostUpdateWaiting" && (
          <button className="btn small primary" disabled={busy} onClick={() => run(() => api.hostUpdate(id))}>
            {t("ssh.updateNow")}
          </button>
        )}
        {(status.state === "failed" || status.state === "stopped") && (
          <button className="btn small" disabled={busy} onClick={() => run(() => api.hostReconnect(id))}>
            <RefreshCw {...ICON} />
            {t("host.reconnect")}
          </button>
        )}
        <select
          value={server.mode ?? "auto"}
          title={t("ssh.modeHint")}
          aria-label={t("ssh.mode", { name })}
          disabled={busy}
          onChange={(e) => {
            const mode = e.target.value as SshMode;
            run(() => api.hostAddSsh(name, mode));
          }}
        >
          <option value="auto">{t("ssh.modeAuto")}</option>
          <option value="builtin">{t("ssh.modeBuiltin")}</option>
          <option value="system">{t("ssh.modeSystem")}</option>
        </select>
        <button
          className="icon-btn"
          title={t("host.viewLog")}
          aria-label={t("host.viewLog")}
          onClick={() => (log === null ? void api.hostLog(id).then(setLog, onError) : setLog(null))}
        >
          <FileText {...ICON} />
        </button>
        {connected && (
          <button
            className="icon-btn"
            title={t("ssh.stopAgents")}
            aria-label={t("ssh.stopAgents")}
            disabled={busy}
            onClick={() => setStopping(true)}
          >
            <Square {...ICON} />
          </button>
        )}
        <button
          className="icon-btn"
          title={t("wsl.stopUsing")}
          aria-label={t("wsl.stopUsing")}
          disabled={busy}
          onClick={() => run(() => api.hostRemove(id).then(() => forgetHost(id)))}
        >
          <Trash2 {...ICON} />
        </button>
      </div>
      {connected && <Ports host={id} onError={onError} />}
      {log !== null && <HostLog name={name} text={log} onClose={() => setLog(null)} />}
      {stopping && (
        <Confirm
          spec={{
            title: t("ssh.stopAgents"),
            body: t("ssh.stopConfirm", { name }),
            action: t("ssh.stop"),
            danger: true,
            run: () => api.hostStopAgents(id),
          }}
          onDone={() => setStopping(false)}
          onError={onError}
        />
      )}
    </div>
  );
}

/** The server's ports open on this computer. */
function Ports({ host, onError }: { host: string; onError(err: unknown): void }) {
  const t = useT();
  const [ports, setPorts] = useState<[number, number][]>([]);
  const [text, setText] = useState("");
  const load = useCallback(() => void api.hostForwards(host).then(setPorts, onError), [host, onError]);
  useEffect(load, [load]);
  const port = Number(text);
  const valid = Number.isInteger(port) && port > 0 && port < 65536;
  return (
    <form
      className="settings-row ssh-ports"
      title={t("ssh.portsHint")}
      onSubmit={(e) => {
        e.preventDefault();
        if (valid) void api.hostForward(host, port).then(() => { setText(""); load(); }, onError);
      }}
    >
      <span className="meta">{t("ssh.ports")}</span>
      <span className="grow ssh-port-list">
        {ports.map(([far, near]) => (
          <span key={far} className="ssh-port">
            <button type="button" className="link-btn" onClick={() => void api.openUrl(`http://localhost:${near}`).catch(onError)}>
              {far === near ? `localhost:${near}` : `${far} → localhost:${near}`}
            </button>
            <button
              type="button"
              className="icon-btn"
              title={t("ssh.stopForward", { port: far })}
              aria-label={t("ssh.stopForward", { port: far })}
              onClick={() => void api.hostEndForward(host, far).then(load, onError)}
            >
              <X size={12} strokeWidth={1.75} />
            </button>
          </span>
        ))}
      </span>
      <input
        className="text-input ssh-port-input"
        inputMode="numeric"
        placeholder={t("ssh.port")}
        aria-label={t("ssh.port")}
        value={text}
        onChange={(e) => setText(e.target.value.trim())}
      />
      <button type="submit" className="btn small" disabled={!valid}>
        {t("ssh.forward")}
      </button>
    </form>
  );
}
