import { useEffect, useState } from "react";
import { Check, ChevronDown, Repeat, UserRound } from "lucide-react";

import { useI18n } from "../i18n";
import type { AgentAccount, AccountUsage } from "../lib/api";
import { useAccountUsage } from "../lib/useAccountUsage";
import { clock, compactSummaryText } from "../lib/usage";
import { Popover } from "./AgentMenu";

/** Account lists that can't be read just leave the picker out. */
function ignore() {}

/** An account's name as Settings → AI accounts shows it (`n`: its place in the list, for a host that doesn't number them). */
export function accountLabel(t: ReturnType<typeof useI18n>["t"], a: AgentAccount, n: number) {
  return a.name || a.email || (a.source === "default" ? t("account.default") : t("account.unnamed", { n: a.number ?? n }));
}

/** The account's tightest window, or when it is back when used up. */
export function usageLine(t: ReturnType<typeof useI18n>["t"], locale: string, usage: AccountUsage | undefined) {
  if (!usage || usage.windows.length === 0) return "";
  const full = usage.windows.filter((w) => w.percent >= 100 && w.resetsAt != null);
  if (full.length > 0) return t("accountPick.backAt", { time: clock(Math.max(...full.map((w) => w.resetsAt!)), locale) });
  return compactSummaryText(t, usage.windows);
}

/**
 * Which account a task's writer uses (docs/design/task-accounts.md): Auto (the one chosen for the agent, switching when
 * one runs out) or one account, only that one. Left out while the agent has fewer than two accounts. `task`: an
 * existing task, whose host's accounts these are.
 */
export function AccountPicker({
  agent,
  task,
  value,
  onPick,
  onAccounts,
}: {
  agent: string;
  task?: number;
  value: string | null;
  onPick(id: string | null): void;
  onAccounts?(accounts: AgentAccount[]): void;
}) {
  const { t, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const { accounts, rows } = useAccountUsage(agent, task, ignore);
  useEffect(() => {
    if (accounts) onAccounts?.(accounts);
  }, [accounts, onAccounts]);
  if (!accounts || accounts.length < 2) return null;
  const at = value == null ? -1 : accounts.findIndex((a) => a.id === value);
  const chosen = accounts.findIndex((a) => a.chosen);
  const pick = (id: string | null) => {
    onPick(id);
    setOpen(false);
  };
  const name = at < 0 ? t("accountPick.auto") : accountLabel(t, accounts[at], at);
  return (
    <div className="dropdown-anchor account-picker">
      <button
        className={`chip ${open ? "is-open" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        title={t("accountPick.tooltip")}
        onClick={() => setOpen(!open)}
      >
        {at < 0 ? <Repeat size={13} strokeWidth={1.75} /> : <UserRound size={13} strokeWidth={1.75} />}
        <span className="ellipsis">{name}</span>
        <ChevronDown size={12} strokeWidth={1.75} className="dim" />
      </button>
      {open && (
        <Popover onClose={() => setOpen(false)}>
          <div className="menu-title">{t("accountPick.title")}</div>
          <div className="menu-list">
            <button className="menu-item" onClick={() => pick(null)}>
              <Repeat size={14} strokeWidth={1.75} />
              <span>{t("accountPick.auto")}</span>
              {chosen >= 0 && (
                <span className="meta ellipsis">{t("accountPick.autoNow", { account: accountLabel(t, accounts[chosen], chosen) })}</span>
              )}
              <span className="grow" />
              {at < 0 && <Check size={13} strokeWidth={2} />}
            </button>
            {accounts.map((a, i) => {
              const label = accountLabel(t, a, i);
              const summary = usageLine(t, locale, rows.find((r) => r.account === a.id));
              return (
                <button key={a.id} className="menu-item account-picker-item" onClick={() => pick(a.id)}>
                  <UserRound size={14} strokeWidth={1.75} />
                  <span className="account-picker-name ellipsis" title={label}>{label}</span>
                  {summary && (
                    <span className="account-picker-usage meta ellipsis" title={summary}>
                      {summary}
                    </span>
                  )}
                  <span className="grow" />
                  {i === at && <Check size={13} strokeWidth={2} />}
                </button>
              );
            })}
          </div>
          <div className="menu-hint">{t("accountPick.hint")}</div>
        </Popover>
      )}
    </div>
  );
}
