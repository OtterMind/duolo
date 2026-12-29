import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, Repeat, UserRound } from "lucide-react";

import { errorMessage, useI18n, useT } from "../i18n";
import { api, type Agent, type Task } from "../lib/api";
import { useModalFocus } from "../lib/modal";
import { useBundledPlugins } from "../lib/bundledPlugins";
import { agentEnabled, pluginOf, usePluginsRevision } from "../lib/plugins";
import { requestSetup } from "../lib/setup";
import { useAccountUsage } from "../lib/useAccountUsage";
import { accountLabel, usageLine } from "./AccountPicker";
import { AgentIcon } from "./AgentIcon";
import { accountsChanged } from "./UsageMeter";

type Props = { task: Task; agent: Agent };

/** The dialog lives with the composer, even when starting another turn clears the error. */
export function useBotAccountPicker(task: Task, agent: Agent, enabled: boolean) {
  const t = useT();
  const [open, setOpen] = useState(false);
  usePluginsRevision();
  useBundledPlugins();
  if (!enabled || task.host || !pluginOf(agent.kind)?.accounts || !agentEnabled(agent.kind)) return null;
  const show = () => setOpen(true);
  return {
    inline: <button className="btn small" aria-haspopup="dialog" onClick={show}>{t("bot.switchAccount")}</button>,
    button: (
      <>
        <button className="chip bot-account-picker" title={t("bot.switchAccount")} aria-haspopup="dialog" onClick={show}>
          <AgentIcon kind={agent.kind} />
          <span className="ellipsis">{t("bot.account", { agent: agent.name })}</span>
          <ChevronDown size={12} strokeWidth={1.75} />
        </button>
        {open && createPortal(
          <BotAccounts key={agent.kind} task={task} agent={agent} close={() => setOpen(false)} />,
          document.body,
        )}
      </>
    ),
  };
}

function BotAccounts({ task, agent, close }: Props & { close(): void }) {
  const { t, locale } = useI18n();
  const cancel = useRef<HTMLButtonElement>(null);
  useModalFocus(cancel);
  const [problem, setProblem] = useState<unknown>(null);
  const { accounts, rows, refresh } = useAccountUsage(agent.kind, task.id, setProblem);
  const [saving, setSaving] = useState(false);
  // undefined is untouched, null follows the agent and "" is the system default account.
  const [pick, setPick] = useState<string | null>();
  const selected = pick === undefined ? task.account : pick;
  const defaultAccount = accounts?.find((a) => a.chosen);
  const active = task.startedAccount ?? task.account ?? defaultAccount?.id;
  const target = selected === null ? defaultAccount : accounts?.find((a) => a.id === selected);
  // A quota provider can reject credentials that work for the agent itself.
  const ready = !saving && pick !== undefined && target && target.signedIn !== false &&
    (selected !== task.account || target.id !== active);
  const apply = async () => {
    if (!ready) return;
    setSaving(true);
    try {
      await api.setTaskAccount(task.id, selected, true);
      accountsChanged();
      close();
    } catch (error) {
      setProblem(error);
      setSaving(false);
    }
  };
  const setup = (id: string) => {
    close();
    requestSetup(agent.kind, id);
  };
  const option = (id: string | null, name: string, detail?: string, unavailable = false) => (
    <button
      key={id ?? "auto"}
      className={unavailable ? "menu-item signed-out" : "menu-item"}
      aria-pressed={id === selected}
      disabled={saving || unavailable}
      onClick={() => setPick(id)}
    >
      {id === null ? <Repeat size={15} /> : <UserRound size={15} />}
      <span className="grow">
        <span className="ellipsis" title={name}>{name}</span>
        {detail && <span className="meta ellipsis" title={detail}>{detail}</span>}
      </span>
      {id === active && <span className="meta">{t("bot.accountInUse")}</span>}
      {id === selected && <Check size={15} />}
    </button>
  );

  return (
    <div className="scrim" onMouseDown={() => !saving && close()} onKeyDown={(e) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        if (!saving) close();
      }
    }}>
      <div className="dialog bot-accounts" role="dialog" aria-modal="true" aria-labelledby="bot-account-title" onMouseDown={(e) => e.stopPropagation()}>
        <h2 id="bot-account-title">{t("bot.account", { agent: agent.name })}</h2>
        <p>{t("bot.accountHint")}</p>
        {problem != null && (
          <div role="alert">
            {errorMessage(t, problem)}
            <button className="link-btn" onClick={() => { setProblem(null); void refresh(); }}>{t("usage.refresh")}</button>
          </div>
        )}
        {!accounts && !problem && <p>{t("common.pleaseWait")}</p>}
        {accounts && accounts.length > 0 && (
          <div className="bot-account-options">
            {option(null, t("accountPick.auto"), defaultAccount && accountLabel(t, defaultAccount, accounts.indexOf(defaultAccount)))}
            {accounts.map((account, i) => {
              const unavailable = account.signedIn === false;
              const detail = unavailable ? t("usage.signedOut") : usageLine(t, locale, rows.find((row) => row.account === account.id));
              return option(account.id, accountLabel(t, account, i), detail, unavailable);
            })}
          </div>
        )}
        <div className="bot-account-setup">
          {active != null && <button className="link-btn" disabled={saving} onClick={() => setup(active)}>{t("usage.signIn")}</button>}
          <button className="link-btn" disabled={saving} onClick={() => setup("new")}>{t("account.add")}</button>
        </div>
        <p>{t("bot.switchHint")}</p>
        <div className="dialog-actions">
          <button className="btn" disabled={saving} onClick={close} ref={cancel}>{t("common.cancel")}</button>
          <button className="btn primary" disabled={!ready} onClick={() => void apply()}>{t("accountPick.now")}</button>
        </div>
      </div>
    </div>
  );
}
