import { useEffect, useState } from "react";
import { QrCode, Smartphone, Trash2 } from "lucide-react";

import { errorMessage, useI18n } from "../i18n";
import { api, type OfflineSummary, type PhoneView } from "../lib/api";
import { useInstallCode, usePairing, usePhones } from "../lib/phones";
import { day } from "../lib/usage";
import { Confirm, type ConfirmSpec } from "./Confirm";

/** 看一眼连接和手机的间隔：等手机扫码时要快一点。 */
const POLL_MS = 2000;

/** 设置里的"手机"：连接状态、配对二维码、配好对的手机。 */
export function PhoneSettings({ onError }: { onError(err: unknown): void }) {
  const { t, locale } = useI18n();
  const { status, phones: listed, pending, refresh } = usePhones(POLL_MS);
  const phones = listed ?? [];
  const { pairing, making, pair } = usePairing(listed, pending, onError);
  const install = useInstallCode();
  const [confirm, setConfirm] = useState<ConfirmSpec | null>(null);
  const [hidden, setHidden] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [localhost, setLocalhost] = useState<boolean | null>(null);
  const [terminal, setTerminal] = useState<boolean | null>(null);
  const [offline, setOffline] = useState<OfflineSummary | null>(null);
  const [keepAwake, setKeepAwake] = useState(true);
  const [configFile, setConfigFile] = useState("");

  useEffect(() => {
    api.linkHidePreviews().then(setHidden, () => setHidden(null));
    api.linkLocalhost().then(setLocalhost, onError);
    api.linkTerminal().then(setTerminal, onError);
    api.offlineSummary().then(setOffline, () => {});
    api.backgroundSettings().then((s) => setKeepAwake(s.keepAwake), () => {});
    api.appInfo().then((info) => setConfigFile(info.configFile), () => {});
  }, [onError]);

  const remove = (phone: PhoneView) =>
    setConfirm({
      title: t("phone.removeTitle", { name: phone.name }),
      body: t("phone.removeBody"),
      action: t("phone.remove"),
      danger: true,
      run: async () => {
        await api.linkUnpair(phone.id);
        refresh();
      },
    });

  const off = status?.state === "off";
  const offlineParts = offline
    ? [
        offline.sleep > 0 && t("phone.offlineSleep", { count: offline.sleep }),
        offline.update > 0 && t("phone.offlineUpdate", { count: offline.update }),
        offline.quit > 0 && t("phone.offlineQuit", { count: offline.quit }),
        offline.crash > 0 && t("phone.offlineCrash", { count: offline.crash }),
      ].filter((part): part is string => !!part)
    : [];
  return (
    <>
      <p className="account-intro">{t("phone.intro")}</p>
      <div className="settings-card">
        <div className="settings-row">
          <span className="grow">
            {t("phone.connection")}
            <span className="settings-hint">
              {status === null
                ? t("phone.connecting")
                : status.state === "online"
                  ? t("phone.online")
                  : status.state === "paused"
                    ? t("phone.paused")
                  : status.state === "connecting"
                    ? t("phone.connecting")
                    : status.state === "off"
                      ? t("error.linkNotConfigured", { config: configFile })
                      : errorMessage(t, { code: status.error })}
            </span>
          </span>
          {status?.state === "paused" ? (
            <button className="btn small" onClick={() => api.setLinkPaused(false).then(refresh, onError)}>
              {t("phone.resume")}
            </button>
          ) : (
            <span className={`link-dot is-${status?.state ?? "connecting"}`} />
          )}
        </div>
        {offlineParts.length > 0 && (
          <div className="settings-row">
            <span className="grow">
              {t("phone.offlineTitle")}
              <span className="settings-hint">{offlineParts.join(" · ")}</span>
              {offline!.sleep > 0 && !keepAwake && <span className="settings-hint">{t("phone.offlineSleepHint")}</span>}
            </span>
          </div>
        )}
      </div>

      <div className="settings-card">
        {install && (
          <div className="settings-row">
            <span className="grow">
              {t("onboard.phoneInstall")}
              <span className="settings-hint">{t("onboard.phoneInstallHint")}</span>
            </span>
            <img
              className="install-qr"
              src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(install.svg)}`}
              alt={t("onboard.phoneInstall")}
              title={install.url}
              width={72}
              height={72}
            />
          </div>
        )}
        <div className="settings-row">
          <span className="grow">
            {t("phone.pair")}
            <span className="settings-hint">{t("phone.pairHint")}</span>
          </span>
          <button className="btn small primary" disabled={off || making} onClick={() => void pair()}>
            <QrCode size={14} strokeWidth={1.75} />
            {pairing ? t("phone.newCode") : t("phone.showCode")}
          </button>
        </div>
        {pairing && (
          <div className="pair-code">
            <img src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(pairing.svg)}`} alt={t("phone.pair")} width={220} height={220} />
            <p className="settings-hint">{t("phone.scanHint")}</p>
          </div>
        )}
      </div>

      <label className="settings-card settings-row">
        <span className="grow">
          {t("phone.localhost")}
          <span className="settings-hint">{t("phone.localhostHint")}</span>
        </span>
        <input
          type="checkbox"
          className="switch"
          checked={localhost ?? false}
          disabled={localhost === null}
          onChange={(e) => {
            setLocalhost(e.target.checked);
            api.setLinkLocalhost(e.target.checked).catch(onError);
          }}
        />
      </label>

      <label className="settings-card settings-row">
        <span className="grow">
          {t("phone.terminal")}
          <span className="settings-hint">{t("phone.terminalHint")}</span>
        </span>
        <input
          type="checkbox"
          className="switch"
          checked={terminal ?? false}
          disabled={terminal === null}
          onChange={(e) => {
            setTerminal(e.target.checked);
            api.setLinkTerminal(e.target.checked).catch(onError);
          }}
        />
      </label>

      <label className="settings-card settings-row">
        <span className="grow">{t("phone.hidePreviews")}</span>
        <input
          type="checkbox"
          className="switch"
          checked={hidden ?? false}
          disabled={hidden === null || saving}
          onChange={(e) => {
            setSaving(true);
            api.linkHidePreviews(e.target.checked).then(setHidden, onError).finally(() => setSaving(false));
          }}
        />
      </label>

      <div className="settings-group-title">{t("phone.paired")}</div>
      <div className="settings-card">
        {phones.length === 0 ? (
          <div className="settings-row">
            <span className="grow settings-hint">{t("phone.none")}</span>
          </div>
        ) : (
          phones.map((phone) => (
            <div key={phone.id} className="settings-row">
              <Smartphone size={15} strokeWidth={1.75} className="phone-icon" />
              <span className="grow">
                {phone.name}
                <span className="settings-hint">
                  {phone.online ? t("phone.onlineNow") : t("phone.offlineNow")}
                  {!phone.online && !!phone.lastSeen && " · " + t("phone.lastSeen", {
                    date: new Date(phone.lastSeen).toLocaleString(locale, { dateStyle: "short", timeStyle: "short" }),
                  })}
                  {/* Two phones may have the same name: when each was paired tells an old one apart. */}
                  {phone.pairedAt > 0 && ` · ${t("phone.pairedOn", { date: day(phone.pairedAt / 1000, locale) })}`}
                </span>
              </span>
              <button className="icon-btn" title={t("phone.remove")} aria-label={t("phone.remove")} onClick={() => remove(phone)}>
                <Trash2 size={14} strokeWidth={1.75} />
              </button>
            </div>
          ))
        )}
      </div>
      {confirm && <Confirm spec={confirm} onDone={() => setConfirm(null)} onError={onError} />}
    </>
  );
}
