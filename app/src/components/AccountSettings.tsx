import { Fragment, useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { GripVertical, KeyRound, LogIn, MoreHorizontal, Plus, RotateCw, TriangleAlert } from "lucide-react";

import { useI18n } from "../i18n";
import { api, type AccountUsage, type AgentAccount, type Check, type UsageKey, type UsageWindow } from "../lib/api";
import { clock, day, duration, extraLine, resetCaption, windowName } from "../lib/usage";
import { agentOptions } from "../lib/agents";
import { listOf } from "../lib/format";
import { allPlugins } from "../lib/plugins";
import { onSetupReady, requestLimitReset, requestSetup } from "../lib/setup";
import { AgentIcon } from "./AgentIcon";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { useAccountUsage } from "../lib/useAccountUsage";
import { accountLabel } from "./AccountPicker";
import { offerToMove } from "./MoveTasks";
import { RenameInput } from "./RenameInput";
import { UsageKeys } from "./UsageKeys";
import { accountsChanged } from "./UsageMeter";

/**
 * Settings → AI accounts: the accounts agents sign in to their AI providers with (not a Duolo account). Each agent that
 * can use several gets a table, a row per account (this computer's own sign-in, those added in Duolo, those signed in to
 * in other apps such as Orca) and a column per quota window. Clicking a row makes it the default, which new tasks use;
 * any other can be removed. When one runs out the next takes over
 * (`crates/duolo-engine/src/accounts.rs`). The other installed agents share one table ([`OtherAgents`]).
 */
export function AccountSettings({ env = null, onRefreshEnv, onError }: {
  env?: Check[] | null;
  /** Checks the agents' sign-ins again: which account counts changed. */
  onRefreshEnv?(): void;
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  const installed = new Map(agentOptions(env).filter((a) => a.installed || a.tooOld).map((a) => [a.id, a]));
  const several = allPlugins().filter((p) => p.accounts);
  const agents = env === null ? several : several.filter((p) => installed.has(p.id));
  /** Those that say when an account ran out, so that the next takes over by itself. */
  const switching = agents.filter((p) => p.switchesAccounts !== false);
  const others = allPlugins()
    .filter((p) => !p.accounts && p.hasAccount && installed.has(p.id))
    .map((p) => ({ id: p.id, name: p.name, signIn: !__WEB__ && (!!p.loginCommand || !!installed.get(p.id)?.canSignIn), keys: __WEB__ ? undefined : p.usageKeys }));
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

  if (agents.length === 0 && others.length === 0) return null;
  return (
    <>
      {switching.length > 0 && auto !== null && (
        <div className="settings-card">
          <label className="settings-row">
            <span className="grow">
              {t("account.autoSwitch")}
              <span className="settings-hint">
                {switching.length < agents.length
                  ? t("account.autoSwitchOnly", { agents: listOf(locale, switching.map((p) => p.name)) })
                  : t("account.addedBody")}
              </span>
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
        <AgentAccounts
          key={p.id}
          agent={p.id}
          name={p.name}
          // An installed version may be too old to sign in with a command. In a browser there is no terminal for it.
          signIn={!__WEB__ && (!!p.loginCommand || installed.get(p.id)?.canSignIn !== false)}
          switches={p.switchesAccounts !== false}
          resetsInside={!!p.resetCommand}
          keys={__WEB__ ? undefined : p.usageKeys}
          onDefault={onRefreshEnv}
          onError={onError}
        />
      ))}
      {others.length > 0 && (
        <section className="account-section">
          <div className="account-head">
            <h3>{t("account.others")}</h3>
            <span className="meta">{t("account.othersHint")}</span>
          </div>
          <div className="settings-card account-table">
            {others.map((a) => (
              <OtherAgent key={a.id} agent={a.id} name={a.name} signIn={a.signIn} keys={a.keys} onError={onError} />
            ))}
          </div>
        </section>
      )}
    </>
  );
}

/** An agent with one sign-in on this computer: who it is, its quota windows, and signing in (again). */
function OtherAgent({ agent, name, signIn, keys = [], onError }: {
  agent: string;
  name: string;
  signIn: boolean;
  keys?: UsageKey[];
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  const { accounts, rows, refresh } = useAccountUsage(agent, undefined, onError);
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState(false);
  useEffect(() => onSetupReady((id) => {
    if (id === agent) void refresh(true);
  }), [agent, refresh]);
  const refreshNow = () => {
    setBusy(true);
    void refresh(true).catch(onError).finally(() => setBusy(false));
  };
  const account = accounts?.[0];
  const u = rows[0];
  const signedOut = account?.signedIn === false;
  const read = !!u && (u.windows.length > 0 || !!u.extra);
  const meta = [
    account?.email || u?.email,
    u?.plan,
    u?.extra ? extraLine(t, u.extra, locale) : null,
    u?.renewsAt != null ? t("usage.renews", { date: day(u.renewsAt, locale) }) : null,
  ]
    .filter(Boolean)
    .join(" · ");
  // A usage source may cover one provider of several (OpenCode's is OpenCode Go), and some sign-ins are where Duolo
  // doesn't look: without a sign-in check, "signed out" there only means there is no usage to show.
  const note = signedOut
    ? t("usage.signedOut")
    : !u || read
      ? null
      : u.problem === "expired"
        ? t("usage.expired", { agent: name })
        : u.problem === "failed"
          ? t("usage.failed")
          : u.problem === "signedOut" || u.checkedAt !== null
            ? t("account.noUsage")
            : t("usage.checking");
  return (
    <div className="account-other" data-agent={agent}>
      <div className="account-other-line">
        <AgentIcon kind={agent} size={14} />
        <span className="account-main grow">
          <span className="account-name">{name}</span>
          {meta && <span className="account-meta">{meta}</span>}
          {note && <span className={signedOut ? "account-meta is-signed-out" : "account-meta"}>{note}</span>}
        </span>
        {u && (
          <button className="icon-btn" title={t("usage.refresh")} aria-label={t("usage.refresh")} disabled={busy} onClick={refreshNow}>
            <RotateCw size={13} strokeWidth={2} className={busy ? "spinning" : undefined} />
          </button>
        )}
        {keys.length > 0 && account && (
          <button
            className="icon-btn"
            title={t("account.keys")}
            aria-label={t("account.keys")}
            aria-expanded={editing}
            onClick={() => setEditing(!editing)}
          >
            <KeyRound size={13} strokeWidth={2} />
          </button>
        )}
        {signIn && accounts && (
          <button className="btn small" onClick={() => requestSetup(agent, "")}>
            <LogIn size={12} strokeWidth={2} />
            {t(!signedOut && (account?.signedIn || read) ? "usage.signIn" : "setup.signIn")}
          </button>
        )}
      </div>
      {!signedOut && !!u?.windows.length && (
        <div className="account-other-windows">
          {u.windows.map((w) => (
            <div key={windowKey(w)} className="account-other-window">
              <span className="account-cell-caption" title={windowName(t, w)}>{windowName(t, w)}</span>
              <WindowCell window={w} />
            </div>
          ))}
        </div>
      )}
      {editing && account && (
        <UsageKeys agent={agent} account={account} keys={keys} onSaved={refreshNow} onClose={() => setEditing(false)} onError={onError} />
      )}
    </div>
  );
}

/** A window's column: the same length and model across the agent's accounts. */
const windowKey = (w: UsageWindow) => `${w.minutes}-${w.model ?? ""}`;
/** Used up in any window: it can't be used until that one resets. */
const usedUp = (u: AccountUsage | undefined) => !!u?.windows.some((w) => w.percent >= 100);

/**
 * `switches`: the next account takes over by itself when one runs out, in the order of the list. `resetsInside`: its
 * usage-limit resets are used in the agent itself. `keys`: what can be saved for reading an account's usage. `onDefault`:
 * another account is the default now.
 */
function AgentAccounts({ agent, name, signIn, switches, resetsInside, keys = [], onDefault, onError }: {
  agent: string;
  name: string;
  signIn: boolean;
  switches: boolean;
  resetsInside: boolean;
  keys?: UsageKey[];
  onDefault?(): void;
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  const { accounts, setAccounts, rows, refresh } = useAccountUsage(agent, undefined, onError);
  const usage = new Map(rows.map(row => [row.account, row]));
  const [menu, setMenu] = useState<{ account: AgentAccount; name: string; at: { x: number; y: number } } | null>(null);
  // What a refresh or a reset is doing or did, by the heading: each says what came of it.
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  // The one being dragged, and the one it would go before (null: behind all).
  const [drag, setDrag] = useState<{ id: string; before: string | null } | null>(null);
  const lines = useRef(new Map<string, HTMLElement>());
  // An account whose reset was asked once: a second click within a few seconds spends it.
  const [confirming, setConfirming] = useState<string | null>(null);
  useEffect(() => onSetupReady(id => {
    if (id === agent) void refresh(true);
  }), [agent, refresh]);
  // Sign-ins taken off the list that can be brought back.
  const [removed, setRemoved] = useState(0);
  const countRemoved = useCallback(() => api.removedAccounts(agent).then((n) => setRemoved(n ?? 0), () => {}), [agent]);
  useEffect(() => void countRemoved(), [countRemoved]);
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

  const choose = (a: AgentAccount, name: string) =>
    api
      .chooseAccount(agent, a.id)
      .then(() => {
        setAccounts((list) => list.map((x) => ({ ...x, chosen: x.id === a.id })));
        accountsChanged();
        onDefault?.();
        offerToMove({ agent, account: a.id, name });
      })
      .catch(onError);
  /** Taking it off the list, or back on it: the list is read again. */
  const relist = async (save: Promise<void>, said: string | null) => {
    try {
      await save;
      setNotice(said);
      accountsChanged();
      await Promise.all([refresh(), countRemoved()]);
    } catch (error) {
      onError(error);
    }
  };
  // Its own folder is deleted with it; another sign-in stays where it is.
  const remove = (a: AgentAccount) =>
    void relist(api.removeAccount(agent, a.id), a.source === "duolo" ? null : t("account.removedKept", { agent: name }));
  /** Who is signed in: as the agent says, or its provider with the usage. */
  const nameOf = (a: AgentAccount) => a.email || usage.get(a.id)?.email;
  const label = (a: AgentAccount, i: number) => accountLabel(t, { ...a, email: nameOf(a) ?? "" }, i);
  /** Shown at once; when it isn't saved, the list is read again. */
  const change = (list: (accounts: AgentAccount[]) => AgentAccount[], save: () => Promise<void>) => {
    setAccounts(list);
    save()
      .then(accountsChanged)
      .catch((error) => {
        onError(error);
        void refresh();
      });
  };
  const patch = (a: AgentAccount, to: Partial<AgentAccount>) => (list: AgentAccount[]) =>
    list.map((x) => (x.id === a.id ? { ...x, ...to } : x));
  /** Puts an account before another (null: behind all): the list is the order they are switched in. */
  const place = (id: string, before: string | null) => {
    const old = accounts ?? [];
    const moved = old.find((x) => x.id === id);
    if (!moved || before === id) return;
    const list = old.filter((x) => x.id !== id);
    const at = before === null ? list.length : list.findIndex((x) => x.id === before);
    if (at < 0) return;
    list.splice(at, 0, moved);
    if (list.every((x, i) => x.id === old[i].id)) return;
    change(() => list, () => api.orderAccounts(agent, list.map((x) => x.id)));
  };
  /** Moves an account one place. */
  const move = (a: AgentAccount, by: 1 | -1) => {
    const list = accounts ?? [];
    const at = list.findIndex((x) => x.id === a.id);
    if (at < 0 || !list[at + by]) return;
    place(a.id, by < 0 ? list[at - 1].id : (list[at + 2]?.id ?? null));
  };
  const dropAt = (y: number) =>
    accounts?.find((x) => {
      const box = lines.current.get(x.id)?.getBoundingClientRect();
      return box && y < box.top + box.height / 2;
    })?.id ?? null;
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
  const available = accounts?.filter((a) => status(a).available).length ?? 0;

  const entries = (a: AgentAccount, name: string): MenuEntry[] => [
    ...(a.chosen ? [] : [{ label: t("account.use"), run: () => void choose(a, name) }]),
    ...(signIn ? [{ label: t("usage.signIn"), run: () => requestSetup(agent, a.id) }] : []),
    { label: t("usage.refresh"), run: () => void refreshNow() },
    ...(resetsInside && !__WEB__ ? [{ label: t("usage.resetInside"), run: () => requestLimitReset(agent, a.id) }] : []),
    ...(keys.length > 0 ? [{ label: t("account.keys"), run: () => setEditing(a.id) }] : []),
    { sep: true as const },
    { label: t("sidebar.rename"), run: () => setRenaming(a.id) },
    ...(accounts && accounts.length > 1
      ? [
          ...(accounts[0].id === a.id ? [] : [{ label: t("account.moveUp"), run: () => move(a, -1) }]),
          ...(accounts[accounts.length - 1].id === a.id ? [] : [{ label: t("account.moveDown"), run: () => move(a, 1) }]),
          ...(switches
            ? [{
                label: a.paused ? t("account.unpause") : t("account.pause"),
                run: () => change(patch(a, { paused: !a.paused }), () => api.pauseAccount(agent, a.id, !a.paused)),
              }]
            : []),
        ]
      : []),
    // The default one stays: another is made the default first.
    ...(a.chosen ? [] : [{ sep: true as const }, { label: t("account.remove"), danger: true, run: () => remove(a) }]),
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
        {removed > 0 && (
          <button className="btn small" title={t("account.restoreHint")} onClick={() => void relist(api.restoreAccounts(agent), null)}>
            {t("account.restore", { n: removed })}
          </button>
        )}
        {signIn && (
          <button className="btn small" onClick={() => requestSetup(agent, "new")}>
            <Plus size={12} strokeWidth={2} />
            {t("account.add")}
          </button>
        )}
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
        {accounts?.map((a, i) => {
          const u = usage.get(a.id);
          const meta = [
            a.name ? nameOf(a) : null,
            u?.plan,
            a.name || nameOf(a) || a.source !== "default" ? source(a) : null,
            u?.extra ? extraLine(t, u.extra, locale) : null,
            u?.renewsAt != null ? t("usage.renews", { date: day(u.renewsAt, locale) }) : null,
            u?.resetCredits ? t("usage.resetCredits", { n: u.resetCredits }) : null,
            // With columns, theirs say it.
            columns.length === 0 && u?.problem === "expired" ? t("usage.expired", { agent: name }) : null,
            columns.length === 0 && u?.problem === "failed" ? t("usage.failed") : null,
            // Not said to be signed out: it may be signed in where Duolo doesn't look.
            a.signedIn !== false && u?.problem === "signedOut" ? t("account.noUsage") : null,
          ]
            .filter(Boolean)
            .join(" · ");
          const { signedOut, available } = status(a);
          return (
            <Fragment key={a.id}>
            <div
              ref={(el) => void (el ? lines.current.set(a.id, el) : lines.current.delete(a.id))}
              className={[
                "account-row",
                a.chosen && "is-chosen",
                !available && !a.chosen && "is-out",
                drag?.id === a.id && "is-dragged",
                drag && drag.id !== a.id && drag.before === a.id && "is-before",
                drag && drag.id !== a.id && drag.before === null && i === accounts.length - 1 && "is-after",
              ].filter(Boolean).join(" ")}
              style={grid}
            >
              <span className="account-name-cell">
              {accounts.length > 1 && (
                <button
                  className="icon-btn account-grip"
                  title={t("chat.moveWaiting")}
                  aria-label={t("chat.moveWaiting")}
                  onPointerDown={(e) => {
                    if (e.button !== 0) return;
                    e.currentTarget.setPointerCapture(e.pointerId);
                    setDrag({ id: a.id, before: a.id });
                  }}
                  onPointerMove={(e) => drag && setDrag({ id: drag.id, before: dropAt(e.clientY) })}
                  onPointerUp={() => {
                    setDrag(null);
                    if (drag) place(drag.id, drag.before);
                  }}
                  onPointerCancel={() => setDrag(null)}
                  onKeyDown={(e) => {
                    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
                    move(a, e.key === "ArrowUp" ? -1 : 1);
                    e.preventDefault();
                  }}
                >
                  <GripVertical size={13} strokeWidth={1.75} />
                </button>
              )}
              {renaming === a.id ? (
                <RenameInput
                  initial={a.name ?? ""}
                  label={t("sidebar.rename")}
                  placeholder={label({ ...a, name: "" }, i)}
                  onDone={(name) => {
                    setRenaming(null);
                    if (name !== null && name !== (a.name ?? "")) change(patch(a, { name }), () => api.renameAccount(agent, a.id, name));
                  }}
                />
              ) : (
              <button
                className="account-pick"
                aria-pressed={a.chosen}
                title={a.chosen ? t("usage.chosenHint") : t("usage.switchHint")}
                onClick={() => !a.chosen && void choose(a, label(a, i))}
              >
                <span className="account-radio" />
                <span className="account-main">
                  <span className="account-title">
                    <span className="account-name">{label(a, i)}</span>
                    {a.chosen && <span className="account-tag">{t("usage.chosen")}</span>}
                    {a.paused && switches && (
                      <span className="account-tag is-paused" title={t("account.pausedHint")}>{t("account.paused")}</span>
                    )}
                  </span>
                  {meta && <span className="account-meta">{meta}</span>}
                </span>
              </button>
              )}
              {resetsInside ? (
                !__WEB__ && (u?.resetCredits || usedUp(u)) && !signedOut ? (
                  <button className="btn small account-reset" title={t("usage.resetInsideTip", { agent: name })} onClick={() => requestLimitReset(agent, a.id)}>
                    {t("usage.resetInside")}
                  </button>
                ) : null
              ) : u?.resetCredits ? (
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
                  {signIn && (
                    <button className="btn small" onClick={() => requestSetup(agent, a.id)}>
                      <LogIn size={12} strokeWidth={2} />
                      {t("usage.signIn")}
                    </button>
                  )}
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
                  setMenu({ account: a, name: label(a, i), at: { x: box.right - 180, y: box.bottom + 4 } });
                }}
              >
                <MoreHorizontal size={15} strokeWidth={1.75} />
              </button>
            </div>
            {editing === a.id && (
              <UsageKeys
                agent={agent}
                account={a}
                keys={keys}
                onSaved={() => void refresh(true).catch(onError)}
                onClose={() => setEditing(null)}
                onError={onError}
              />
            )}
            </Fragment>
          );
        })}
      </div>
      {menu && <ContextMenu at={menu.at} entries={entries(menu.account, menu.name)} onDismiss={() => setMenu(null)} />}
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
