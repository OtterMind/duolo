import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { QrCode, Smartphone, X } from "lucide-react";

import { useT } from "../i18n";
import { api, type LinkStatus, type Pairing, type PhoneView } from "../lib/api";
import { rememberSettingsTab } from "./SettingsDialog";

/** How often the sidebar looks at the phones: often while the panel is open (waiting for a scan), rarely otherwise. */
const POLL_OPEN_MS = 2000;
const POLL_IDLE_MS = 15000;
const DISMISS_KEY = "duolo.phoneCardDismissed";

/** The connection and the paired phones, polled; `fast` while someone may be scanning a code. */
function usePhones(fast: boolean) {
  const [status, setStatus] = useState<LinkStatus | null>(null);
  const [phones, setPhones] = useState<PhoneView[] | null>(null);
  const refresh = useCallback(() => {
    api.linkStatus().then(setStatus, () => {});
    api.linkPhones().then(setPhones, () => {});
  }, []);
  useEffect(() => {
    refresh();
    const timer = window.setInterval(refresh, fast ? POLL_OPEN_MS : POLL_IDLE_MS);
    return () => window.clearInterval(timer);
  }, [refresh, fast]);
  return { status, phones };
}

/**
 * The phone entry at the bottom of the sidebar (docs/design/bot-roles/Sidebar*.html): a button by Settings with a green
 * dot while a phone is online, its panel (how to install and pair, or the paired phones), and, until a phone is paired,
 * a card above the footer that can be dismissed. Returns the card and the button for the sidebar to place.
 */
export function usePhoneEntry({ onOpenSettings, onError }: { onOpenSettings(): void; onError(err: unknown): void }): {
  card: ReactNode;
  button: ReactNode;
} {
  const t = useT();
  const [open, setOpen] = useState(false);
  const anchor = useRef<HTMLButtonElement>(null);
  const { status, phones } = usePhones(open);
  const [dismissed, setDismissed] = useState(() => {
    try {
      return localStorage.getItem(DISMISS_KEY) === "1";
    } catch {
      return false;
    }
  });
  const online = phones?.some((p) => p.online) ?? false;
  const off = status?.state === "off";
  const showCard = !dismissed && !off && phones !== null && phones.length === 0 && !open;
  const dismiss = () => {
    setDismissed(true);
    try {
      localStorage.setItem(DISMISS_KEY, "1");
    } catch {
      // Shows again next time.
    }
  };
  const close = useCallback(() => setOpen(false), []);
  const label = online ? t("phone.entryOnline") : t("settings.phone");
  const card = showCard && (
    <div className="phone-card">
      <Smartphone size={15} strokeWidth={1.75} className="phone-card-icon" />
      <div className="grow">
        <div className="phone-card-title">{t("phone.cardTitle")}</div>
        <div className="phone-card-body">{t("phone.cardBody")}</div>
        <button className="phone-card-go" onClick={() => setOpen(true)}>
          {t("phone.cardAction")} →
        </button>
      </div>
      <button className="icon-btn phone-card-x" title={t("phone.cardDismiss")} aria-label={t("phone.cardDismiss")} onClick={dismiss}>
        <X size={13} strokeWidth={2} />
      </button>
    </div>
  );
  const button = (
    <>
      <button
        ref={anchor}
        className={`icon-btn phone-btn ${open ? "is-open" : ""}`}
        title={label}
        aria-label={label}
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
      >
        <Smartphone size={15} strokeWidth={1.75} />
        {online && <span className="phone-btn-dot" />}
      </button>
      {open && (
        <PhonePanel
          anchor={anchor.current}
          status={status}
          phones={phones ?? []}
          onClose={close}
          onOpenSettings={() => {
            setOpen(false);
            rememberSettingsTab("phone");
            onOpenSettings();
          }}
          onError={onError}
        />
      )}
    </>
  );
  return { card, button };
}

function PhonePanel({
  anchor,
  status,
  phones,
  onClose,
  onOpenSettings,
  onError,
}: {
  anchor: HTMLElement | null;
  status: LinkStatus | null;
  phones: PhoneView[];
  onClose(): void;
  onOpenSettings(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const panel = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ left: number; bottom: number } | null>(null);
  const [pairing, setPairing] = useState<Pairing | null>(null);
  const [making, setMaking] = useState(false);
  const known = useRef<Set<string> | null>(null);

  // Beside the sidebar, its bottom level with the button's.
  useLayoutEffect(() => {
    if (!anchor) return;
    const update = () => {
      const rect = anchor.getBoundingClientRect();
      const side = anchor.closest(".sidebar")?.getBoundingClientRect();
      setPlace({ left: (side?.right ?? rect.right) + 8, bottom: Math.max(8, window.innerHeight - rect.bottom) });
    };
    update();
    window.addEventListener("resize", update);
    return () => window.removeEventListener("resize", update);
  }, [anchor]);

  useEffect(() => {
    const close = (e: MouseEvent) => {
      const target = e.target as Node;
      if (!panel.current?.contains(target) && !anchor?.contains(target)) onClose();
    };
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("mousedown", close, true);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("mousedown", close, true);
      window.removeEventListener("keydown", key);
    };
  }, [anchor, onClose]);

  // A phone that just paired used the code up.
  useEffect(() => {
    const ids = new Set(phones.map((p) => p.id));
    if (known.current && phones.some((p) => !known.current!.has(p.id))) setPairing(null);
    known.current = ids;
  }, [phones]);
  useEffect(() => {
    if (!pairing) return;
    const timer = window.setTimeout(() => setPairing(null), Math.max(0, pairing.expiresAt - Date.now()));
    return () => window.clearTimeout(timer);
  }, [pairing]);

  const pair = async () => {
    setMaking(true);
    try {
      setPairing(await api.linkPair());
    } catch (err) {
      onError(err);
    } finally {
      setMaking(false);
    }
  };
  const off = status?.state === "off";
  const paired = phones.length > 0;
  const state = off
    ? { text: t("onboard.phoneOff"), cls: "" }
    : status?.state === "online"
      ? paired
        ? { text: t("phone.connected"), cls: "is-ok" }
        : { text: t("phone.notPaired"), cls: "" }
      : status?.state === "paused"
        ? { text: t("phone.paused"), cls: "" }
        : status?.state === "offline"
          ? { text: t("phone.linkProblem"), cls: "is-bad" }
          : { text: t("phone.connecting"), cls: "" };

  return createPortal(
    <div
      ref={panel}
      className="phone-panel"
      role="dialog"
      aria-label={t("settings.phone")}
      style={place ? { left: place.left, bottom: place.bottom } : { visibility: "hidden" }}
    >
      <div className="phone-panel-head">
        <span className="grow">{t("settings.phone")}</span>
        <span className={`phone-panel-state ${state.cls}`}>
          {state.cls === "is-ok" && <span className="phone-btn-dot is-inline" />}
          {state.text}
        </span>
      </div>

      {paired ? (
        <div className="phone-panel-list">
          {phones.map((p) => (
            <div key={p.id} className="phone-panel-row">
              <Smartphone size={14} strokeWidth={1.75} className="dim" />
              <span className="grow ellipsis">{p.name}</span>
              <span className={p.online ? "phone-online" : "dim"}>{p.online ? t("phone.onlineNow") : t("phone.offlineNow")}</span>
            </div>
          ))}
        </div>
      ) : (
        !off && (
          <div className="phone-panel-steps">
            <div className="phone-panel-step">
              <span className="phone-panel-num">1</span>
              <span className="grow">
                <span className="phone-panel-step-title">{t("onboard.phoneInstall")}</span>
                <span className="phone-panel-step-body">{t("onboard.phoneInstallHint")}</span>
              </span>
            </div>
            <div className="phone-panel-step">
              <span className="phone-panel-num">2</span>
              <span className="grow">
                <span className="phone-panel-step-title">{t("onboard.phoneScan")}</span>
                <span className="phone-panel-step-body">{t("phone.panelScanHint", { button: t("mobile.pair.scan") })}</span>
              </span>
            </div>
          </div>
        )
      )}

      {pairing && (
        <div className="phone-panel-qr">
          <img src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(pairing.svg)}`} alt={t("phone.pair")} width={180} height={180} />
          <p>{t("phone.scanHint")}</p>
        </div>
      )}

      <div className="phone-panel-foot">
        <button className="link-btn" onClick={onOpenSettings}>
          {t("phone.settingsLink")}
        </button>
        <span className="grow" />
        {!off && (
          <button className={`btn small ${paired ? "" : "primary"}`} disabled={making} onClick={() => void pair()}>
            <QrCode size={13} strokeWidth={1.75} />
            {pairing ? t("phone.newCode") : paired ? t("phone.pairAnother") : t("phone.showCode")}
          </button>
        )}
      </div>
    </div>,
    document.body,
  );
}
