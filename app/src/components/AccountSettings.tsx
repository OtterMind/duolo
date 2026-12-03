import { useCallback, useEffect, useState } from "react";
import { Check, LogIn, Plus, Trash2 } from "lucide-react";

import { useI18n, useT } from "../i18n";
import { api, type AccountUsage, type AgentAccount } from "../lib/api";
import { clock, day, extraText, resetCaption, shortName } from "../lib/usage";
import { allPlugins } from "../lib/plugins";
import { onSetupReady, requestSetup } from "../lib/setup";
import { AgentIcon } from "./AgentIcon";
import { accountsChanged } from "./UsageMeter";

/**
 * 设置里的"AI 账号"（Agent 登录 AI 服务商用的账号，不是 Duolo 的账号）：每种能用多个账号的 Agent 列出它的账号（默认的、在 Duolo 里添加的、别的软件里登录好的，例如 Orca），
 * 选一个用；额度用完时自动换下一个（见 `crates/duolo-engine/src/accounts.rs`）。
 */
export function AccountSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const agents = allPlugins().filter((p) => p.accounts);
  const [auto, setAuto] = useState<boolean | null>(null);

  useEffect(() => {
    api.autoSwitchAccount().then(setAuto, onError);
  }, [onError]);

  if (agents.length === 0) return null;
  return (
    <>
      <p className="settings-hint account-intro">{t("account.intro")}</p>
      {auto !== null && (
        <label className="settings-card settings-row">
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
              api.setAutoSwitchAccount(e.target.checked).catch(onError);
            }}
          />
        </label>
      )}
      {agents.map((p) => (
        <AgentAccounts key={p.id} agent={p.id} name={p.name} onError={onError} />
      ))}
    </>
  );
}

function AgentAccounts({ agent, name, onError }: { agent: string; name: string; onError(err: unknown): void }) {
  const t = useT();
  const [accounts, setAccounts] = useState<AgentAccount[] | null>(null);
  const [usage, setUsage] = useState<Map<string, AccountUsage>>(new Map());
  const load = useCallback(() => {
    void api.agentAccounts(agent).then(setAccounts, onError);
    // 各账号的额度（插件不支持查额度时是空的）。慢一点没关系，查到了再补上。
    void api.agentUsage(agent).then((list) => setUsage(new Map(list.map((u) => [u.account, u]))), () => {});
  }, [agent, onError]);

  useEffect(load, [load]);
  // 添加、登录好一个账号后重新查。
  useEffect(() => onSetupReady((id) => id === agent && load()), [agent, load]);

  const label = (a: AgentAccount, i: number) =>
    a.email || (a.source === "default" ? t("account.default") : t("account.unnamed", { n: i }));
  const source = (a: AgentAccount) =>
    a.source === "default"
      ? t("account.default")
      : a.source === "duolo"
        ? t("account.sourceDuolo")
        : t("account.sourceApp", { app: a.source });

  return (
    <div className="settings-card account-group">
      <div className="account-head">
        <AgentIcon kind={agent} size={14} />
        <span className="grow">{name}</span>
        <button className="btn small" onClick={() => requestSetup(agent, "new")}>
          <Plus size={12} strokeWidth={2} />
          {t("account.add")}
        </button>
      </div>
      {accounts === null && <div className="account-row meta">{t("common.pleaseWait")}</div>}
      {accounts?.map((a, i) => (
        <div key={a.id} className={a.chosen ? "account-row is-chosen" : "account-row"}>
          <button
            className="account-pick"
            title={a.id || undefined}
            onClick={() =>
              api
                .chooseAccount(agent, a.id)
                .then(() => {
                  setAccounts((list) => list && list.map((x) => ({ ...x, chosen: x.id === a.id })));
                  accountsChanged();
                })
                .catch(onError)
            }
          >
            <span className="account-check">{a.chosen && <Check size={12} strokeWidth={2} />}</span>
            <span className="account-main">
              <span className="account-title">
                <span className="account-name">{label(a, i)}</span>
                {usage.get(a.id)?.plan && <span className="usage-plan">{usage.get(a.id)!.plan}</span>}
                {(a.email || a.source !== "default") && <span className="account-source">{source(a)}</span>}
              </span>
              {usage.get(a.id) && <AccountUsageLine usage={usage.get(a.id)!} />}
            </span>
          </button>
          {a.signedIn === false && (
            <button
              className="icon-btn"
              title={t("setup.signInTitle", { agent: name })}
              aria-label={t("setup.signInTitle", { agent: name })}
              onClick={() => requestSetup(agent, a.id)}
            >
              <LogIn size={13} strokeWidth={1.75} />
            </button>
          )}
          {a.source === "duolo" && (
            <button
              className="icon-btn"
              title={t("account.remove")}
              aria-label={t("account.remove")}
              onClick={() => api.removeAccount(agent, a.id).then(load, onError)}
            >
              <Trash2 size={13} strokeWidth={1.75} />
            </button>
          )}
        </div>
      ))}
    </div>
  );
}

/** 账号行下面的额度：每个窗口一小段（名字、细条、百分比、多久后重置），超额用量、续费时间。 */
function AccountUsageLine({ usage }: { usage: AccountUsage }) {
  const { t, locale } = useI18n();
  if (usage.windows.length === 0) {
    return usage.problem === "failed" ? <span className="account-usage meta">{t("usage.failed")}</span> : null;
  }
  return (
    <span className="account-usage">
      {usage.windows.map((w) => (
        <span
          key={`${w.minutes}-${w.model ?? ""}`}
          className={`account-window usage-${w.level}`}
          title={w.resetsAt != null ? t("usage.resetsAt", { time: clock(w.resetsAt, locale) }) : undefined}
        >
          <span className="usage-label">{shortName(t, w)}</span>
          <span className="usage-bar">
            <span style={{ width: `${Math.min(100, Math.max(0, w.percent))}%` }} />
          </span>
          <span className="usage-pct">{Math.round(w.percent)}%</span>
          {resetCaption(t, w) && <span className="meta">{resetCaption(t, w)}</span>}
        </span>
      ))}
      {usage.extra && <span className="meta">{extraText(t, usage.extra, locale)}</span>}
      {usage.renewsAt != null && <span className="meta">{t("usage.renews", { date: day(usage.renewsAt, locale) })}</span>}
    </span>
  );
}
