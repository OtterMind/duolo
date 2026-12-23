import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { LogIn, MoreHorizontal, Plus, RotateCw, TriangleAlert } from "lucide-react";

import { useI18n, useT } from "../i18n";
import { api, type AccountUsage, type AgentAccount, type UsageWindow } from "../lib/api";
import { clock, day, duration, extraText, resetCaption, windowName } from "../lib/usage";
import { allPlugins } from "../lib/plugins";
import { onSetupReady, requestSetup } from "../lib/setup";
import { AgentIcon } from "./AgentIcon";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { useAccountUsage } from "../lib/useAccountUsage";
import { accountsChanged } from "./UsageMeter";

/**
 * 设置里的"AI 账号"（Agent 登录 AI 服务商用的账号，不是 Duolo 的账号）：每种能用多个账号的 Agent 一张表，
 * 一行一个账号（默认的、在 Duolo 里添加的、别的软件里登录好的，例如 Orca），每个额度窗口一列。点一行就用它；
 * 额度用完时自动换下一个（见 `crates/duolo-engine/src/accounts.rs`）。
 */
export function AccountSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const agents = allPlugins().filter((p) => p.accounts);
  const [auto, setAuto] = useState<boolean | null>(null);
  const [fresh, setFresh] = useState<boolean | null>(null);

  useEffect(() => {
    const load = () => {
      api.autoSwitchAccount().then(setAuto, onError);
      api.freshSessionOnSwitch().then(setFresh, onError);
    };
    load();
    // A phone may turn auto-switching on or off.
    const switched = listen("accounts-switched", load);
    return () => void switched.then((stop) => stop()).catch(console.error);
  }, [onError]);

  if (agents.length === 0) return null;
  return (
    <>
      {auto !== null && (
        <div className="settings-card">
          <label className="settings-row">
            <span className="grow">
              {t("account.autoSwitch")}
              <span className="settings-hint">{t("account.addedBody")}</span>
            </span>
            <input
              type="checkbox"
              className="switch"
              checked={auto}
              onChange={(e) => {
                setAuto(e.target.checked);
                api.setAutoSwitchAccount(e.target.checked).catch((err) => {
                  // Not saved: show what is in effect again.
                  onError(err);
                  api.autoSwitchAccount().then(setAuto, onError);
                });
              }}
            />
          </label>
          {fresh !== null && (
            // 只在自动换账号时用得上。
            <label className="settings-row">
              <span className="grow">
                {t("account.freshSession")}
                <span className="settings-hint">{t("account.freshSessionHint")}</span>
              </span>
              <input
                type="checkbox"
                className="switch"
                checked={fresh}
                disabled={!auto}
                onChange={(e) => {
                  setFresh(e.target.checked);
                  api.setFreshSessionOnSwitch(e.target.checked).catch((err) => {
                    onError(err);
                    api.freshSessionOnSwitch().then(setFresh, onError);
                  });
                }}
              />
            </label>
          )}
        </div>
      )}
      {agents.map((p) => (
        <AgentAccounts key={p.id} agent={p.id} name={p.name} onError={onError} />
      ))}
    </>
  );
}

/** A window's column: the same length and model across the agent's accounts. */
const windowKey = (w: UsageWindow) => `${w.minutes}-${w.model ?? ""}`;
/** Used up in any window: it can't be used until that one resets. */
const usedUp = (u: AccountUsage | undefined) => !!u?.windows.some((w) => w.percent >= 100);

function AgentAccounts({ agent, name, onError }: { agent: string; name: string; onError(err: unknown): void }) {
  const { t, locale } = useI18n();
  const { accounts, setAccounts, rows, refresh } = useAccountUsage(agent, undefined, onError);
  const usage = new Map(rows.map(row => [row.account, row]));
  const [menu, setMenu] = useState<{ account: AgentAccount; at: { x: number; y: number } } | null>(null);
  // What a refresh or a reset is doing or did, by the heading: each says what came of it.
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // An account whose reset was asked once: a second click within a few seconds spends it.
  const [confirming, setConfirming] = useState<string | null>(null);
  useEffect(() => onSetupReady(id => {
    if (id === agent) void refresh(true);
  }), [agent, refresh]);
  useEffect(() => {
    // The default account's id is "": only null means none.
    if (confirming === null) return;
    const timer = setTimeout(() => setConfirming(null), 4000);
    return () => clearTimeout(timer);
  }, [confirming]);

  /** Asks every account's provider now, and says how it went. */
  const refreshNow = async () => {
    if (busy) return;
    setBusy(true);
    setNotice(t("usage.refreshing"));
    try {
      const fresh = await refresh(true);
      // Nothing came back: the read failed (and said so) or another one took its place.
      if (fresh === undefined) {
        setNotice(null);
        return;
      }
      const failed = fresh.filter((u) => u.problem).length;
      setNotice(failed > 0 ? t("usage.refreshedSome", { n: failed }) : t("usage.refreshed", { time: clock(Date.now() / 1000, locale) }));
    } catch (error) {
      setNotice(null);
      onError(error);
    } finally {
      setBusy(false);
    }
  };

  /** Spends one of the account's usage-limit resets, after a second click; says what it did. */
  const reset = async (a: AgentAccount) => {
    if (busy) return;
    if (confirming !== a.id) {
      setConfirming(a.id);
      return;
    }
    setConfirming(null);
    setBusy(true);
    setNotice(t("usage.resetting"));
    try {
      const outcome = await api.resetUsageLimit(agent, a.id);
      setNotice(t(outcome === "reset" ? "usage.resetDone" : outcome === "nothingToReset" ? "usage.resetNothing" : "usage.resetNoCredit"));
      await refresh();
    } catch (error) {
      setNotice(null);
      onError(error);
    } finally {
      setBusy(false);
    }
  };

  const choose = (a: AgentAccount) =>
    api
      .chooseAccount(agent, a.id)
      .then(() => {
        setAccounts((list) => list.map((x) => ({ ...x, chosen: x.id === a.id })));
        accountsChanged();
      })
      .catch(onError);
  const label = (a: AgentAccount, i: number) =>
    a.email || (a.source === "default" ? t("account.default") : t("account.unnamed", { n: i }));
  const source = (a: AgentAccount) =>
    a.source === "default"
      ? t("account.default")
      : a.source === "duolo"
        ? t("account.sourceDuolo")
        : t("account.sourceApp", { app: a.source });

  // Columns: every window any account reports, shortest first.
  const columns = [...new Map([...usage.values()].flatMap((u) => u.windows.map((w) => [windowKey(w), w] as const))).values()]
    .sort((a, b) => a.minutes - b.minutes || (a.model ?? "").localeCompare(b.model ?? ""));
  // Without usage columns the middle one holds the sign-in notice (or stays empty), so the row still has three.
  const colWidth = 128;
  const middle = columns.length ? columns.map(() => `${colWidth}px`).join(" ") : "auto";
  // Keep every column and the account name readable when a provider reports 4+ windows; the card scrolls horizontally.
  const minRowWidth = columns.length ? 180 + columns.length * colWidth + 28 + (columns.length + 1) * 12 + 20 : undefined;
  const grid = {
    gridTemplateColumns: columns.length ? `minmax(180px, 1fr) ${middle} 28px` : "minmax(0, 1fr) auto 28px",
    minWidth: minRowWidth ? `${minRowWidth}px` : undefined,
  };
  // Unknown stays usable: some agents have no sign-in check, and a usage source may cover one provider only
  // (OpenCode's is OpenCode Go). An agent whose command is missing reports signed out.
  const status = (a: AgentAccount) => {
    const signedOut = a.signedIn === false;
    return { signedOut, available: !signedOut && !usedUp(usage.get(a.id)) };
  };
  const rank = (a: AgentAccount) => (a.chosen ? 0 : status(a).available ? 1 : 2);
  const sorted = accounts?.map((a, i) => ({ a, i })).sort((x, y) => rank(x.a) - rank(y.a) || x.i - y.i);
  const available = accounts?.filter((a) => status(a).available).length ?? 0;

  const entries = (a: AgentAccount): MenuEntry[] => [
    ...(a.chosen ? [] : [{ label: t("account.use"), run: () => void choose(a) }]),
    { label: t("usage.signIn"), run: () => requestSetup(agent, a.id) },
    { label: t("usage.refresh"), run: () => void refreshNow() },
    ...(a.source === "duolo"
      ? [{ sep: true as const }, { label: t("account.remove"), danger: true, run: () => void api.removeAccount(agent, a.id).then(() => refresh(), onError) }]
      : []),
  ];

  return (
    <section className="account-section">
      <div className="account-head">
        <AgentIcon kind={agent} size={14} />
        <h3>{name}</h3>
        {accounts && <span className="meta">{t("account.count", { count: accounts.length, available })}</span>}
        {notice && <span className="meta account-notice" role="status">{notice}</span>}
        <span className="grow" />
        <button className="icon-btn" title={t("usage.refresh")} aria-label={t("usage.refresh")} disabled={busy} onClick={() => void refreshNow()}>
          <RotateCw size={13} strokeWidth={2} className={busy ? "spinning" : undefined} />
        </button>
        <button className="btn small" onClick={() => requestSetup(agent, "new")}>
          <Plus size={12} strokeWidth={2} />
          {t("account.add")}
        </button>
      </div>
      <div className="settings-card account-table">
        {columns.length > 0 && (
          <div className="account-row account-columns" style={grid}>
            <span className="account-col-name ellipsis">{t("account.column")}</span>
            {columns.map((w) => {
              const colLabel = windowName(t, w);
              return (
                <span key={windowKey(w)} className="account-col-window ellipsis" title={colLabel}>
                  {colLabel}
                </span>
              );
            })}
            <span />
          </div>
        )}
        {accounts === null && <div className="account-row meta">{t("common.pleaseWait")}</div>}
        {sorted?.map(({ a, i }) => {
          const u = usage.get(a.id);
          const meta = [
            u?.plan,
            a.email || a.source !== "default" ? source(a) : null,
            u?.extra ? extraText(t, u.extra, locale) : null,
            u?.renewsAt != null ? t("usage.renews", { date: day(u.renewsAt, locale) }) : null,
            u?.resetCredits ? t("usage.resetCredits", { n: u.resetCredits }) : null,
          ]
            .filter(Boolean)
            .join(" · ");
          const { signedOut, available } = status(a);
          return (
            <div key={a.id} className={`account-row${a.chosen ? " is-chosen" : ""}${!available && !a.chosen ? " is-out" : ""}`} style={grid}>
              <span className="account-name-cell">
              <button
                className="account-pick"
                aria-pressed={a.chosen}
                title={a.chosen ? t("usage.chosenHint") : t("usage.switchHint")}
                onClick={() => !a.chosen && void choose(a)}
              >
                <span className="account-radio" />
                <span className="account-main">
                  <span className="account-title">
                    <span className="account-name">{label(a, i)}</span>
                    {a.chosen && <span className="account-tag">{t("usage.chosen")}</span>}
                  </span>
                  {meta && <span className="account-meta">{meta}</span>}
                </span>
              </button>
              {u?.resetCredits ? (
                <button
                  className={`btn small account-reset${confirming === a.id ? " is-confirming" : ""}`}
                  disabled={busy}
                  title={t("usage.resetHint", { n: u.resetCredits })}
                  onClick={() => void reset(a)}
                >
                  {confirming === a.id ? t("usage.resetConfirm") : t("usage.reset")}
                </button>
              ) : null}
              </span>
              {signedOut ? (
                <span className="account-signed-out" style={{ gridColumn: `span ${Math.max(1, columns.length)}` }}>
                  <TriangleAlert size={13} strokeWidth={2} />
                  <span className="grow">{t("usage.signedOut")}</span>
                  <button className="btn small" onClick={() => requestSetup(agent, a.id)}>
                    <LogIn size={12} strokeWidth={2} />
                    {t("usage.signIn")}
                  </button>
                </span>
              ) : u?.problem && u.problem !== "signedOut" && u.windows.length === 0 && columns.length > 0 ? (
                <span className="account-cell meta" style={{ gridColumn: `span ${columns.length}` }}>
                  {u.problem === "expired" ? t("usage.expired", { agent: name }) : t("usage.failed")}
                </span>
              ) : (
                columns.map((c) => <WindowCell key={windowKey(c)} window={u?.windows.find((w) => windowKey(w) === windowKey(c))} />)
              )}
              {columns.length === 0 && !signedOut && <span />}
              <button
                className="icon-btn"
                title={t("common.more")}
                aria-label={t("common.more")}
                onClick={(e) => {
                  const box = e.currentTarget.getBoundingClientRect();
                  setMenu({ account: a, at: { x: box.right - 180, y: box.bottom + 4 } });
                }}
              >
                <MoreHorizontal size={15} strokeWidth={1.75} />
              </button>
            </div>
          );
        })}
      </div>
      {menu && <ContextMenu at={menu.at} entries={entries(menu.account)} onDismiss={() => setMenu(null)} />}
    </section>
  );
}

/** One window of one account: a short bar, the percentage, and when it resets. */
function WindowCell({ window: w }: { window: UsageWindow | undefined }) {
  const { t, locale } = useI18n();
  if (!w) return <span className="account-cell meta">—</span>;
  // Used up: when it can be used again, rather than when the count starts over.
  const caption =
    w.percent >= 100 && w.resetsAt != null
      ? t("account.restoresIn", { duration: duration(t, w.resetsAt - Date.now() / 1000) })
      : resetCaption(t, w);
  return (
    <span
      className={`account-cell usage-${w.level}`}
      title={w.resetsAt != null ? t("usage.resetsAt", { time: clock(w.resetsAt, locale) }) : undefined}
    >
      <span className="account-cell-line">
        <span className="usage-bar">
          <span style={{ width: `${Math.min(100, Math.max(0, w.percent))}%` }} />
        </span>
        <span className="usage-pct">{Math.round(w.percent)}%</span>
      </span>
      {caption && <span className="account-cell-caption">{caption}</span>}
    </span>
  );
}
