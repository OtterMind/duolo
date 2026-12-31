import { useCallback, useEffect, useState, type CSSProperties } from "react";
import { ArrowRight, Check, Clock, Eye, RefreshCw, Sparkles, X } from "lucide-react";

import { useI18n, useT } from "../i18n";
import { api, type BotAsk, type BotHome as BotHomeData, type BotHomeEntry, type LanSnapshot, type Plan, type Task } from "../lib/api";
import { pendingItems } from "../lib/pending";
import { iconTone, pluginIcon } from "../lib/pluginIcons";
import { formatWhen } from "../lib/schedule";
import { DuoloMark } from "./DuoloMark";
import { RunningIcon } from "./StatusIcon";

/** Duolo Bot 的对话页要用的：它的方案、你所有项目里的任务（不含 bot 自己）、项目个数、打开任务。 */
export interface BotContext {
  plans: Plan[];
  /** The bot asks you to pick one of a few options. */
  ask: BotAsk | null;
  tasks: Task[];
  projects: number;
  lan?: LanSnapshot | null;
  onOpenTask(id: number): void;
}

/** What waits for you: the "Waiting for you" tab of the bot's panel (see `pendingItems`). */
export function decideCount(plans: Plan[], tasks: Task[], ask: BotAsk | null = null, lan: LanSnapshot | null = null): number {
  return pendingItems(plans, tasks, ask, lan).length;
}

/** 对话页顶部的第二行：等你拍板的、在跑的；都没有时是管着几个项目。 */
export function useBotStatus(bot: BotContext): string {
  const t = useT();
  const decide = decideCount(bot.plans, bot.tasks, bot.ask, bot.lan ?? null);
  const running = bot.tasks.filter((task) => task.state === "writing" || task.state === "reviewing").length;
  const parts = [decide > 0 && t("bot.metaDecide", { n: decide }), running > 0 && t("bot.metaRunning", { n: running })];
  const shown = parts.filter((p): p is string => !!p);
  return shown.length > 0 ? shown.join(" · ") : t("bot.projects", { n: bot.projects });
}

/**
  * Duolo Bot's home: what needs you now, whether to turn on patrols, shortcuts, capabilities by group, daily patrols.
  * Shown while the chat is still empty, and in the "What it can do" tab of the bot's panel (`embedded`: no welcome, and
  * what waits for you is the panel's first tab). The backend supplies the content (`api.botHome`) so plugins can add to it;
  * opening it costs no tokens, picking an entry only fills the input (or sends it to the bot).
 */
export function BotHome({
  bot,
  onSend,
  onPrefill,
  embedded = false,
  onError,
}: {
  bot: BotContext;
  onSend(text: string): void;
  onPrefill(text: string): void;
  embedded?: boolean;
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  const [home, setHome] = useState<BotHomeData | null>(null);
  const [checking, setChecking] = useState(false);
  const [checked, setChecked] = useState<string | null>(null);
  const reload = useCallback(() => void api.botHome().then(setHome, onError), [onError]);
  useEffect(reload, [reload]);
  if (!home) return null;

  const entries = home.groups.flatMap((g) => g.entries);
  const use = (entry: BotHomeEntry) => (entry.send ? onSend(entry.say) : onPrefill(entry.say));
  const decide = decideCount(bot.plans, bot.tasks, bot.ask, bot.lan ?? null);
  const found = home.patrols.filter((p) => p.enabled && p.items > 0);
  const answer = (on: boolean) => void api.answerPatrols(on).then(reload, onError);
  const toggle = (id: string, on: boolean) => void api.setPatrolEnabled(id, on).then(reload, onError);
  const check = () => {
    setChecking(true);
    setChecked(null);
    api
      .runPatrol()
      .then((told) => setChecked(told > 0 ? t("home.patrolTold", { n: told }) : t("home.patrolNothingNew")))
      .then(reload)
      .catch(onError)
      .finally(() => setChecking(false));
  };

  return (
    <div className={`bot-home ${embedded ? "is-embedded" : ""}`}>
      {!embedded && (
        <div className="bot-home-head">
          <DuoloMark size={44} />
          <div className="grow">
            <h2>{t("bot.welcomeTitle")}</h2>
            <p>{t("bot.welcomeBody")}</p>
          </div>
        </div>
      )}

      {(!embedded || found.length > 0) && <div className="bot-home-now">
        {decide === 0 && found.length === 0 ? (
          <div className="bot-home-now-row is-fine">
            <Check size={14} strokeWidth={2.2} />
            <span className="grow">{t("home.allClear")}</span>
          </div>
        ) : (
          <>
            {decide > 0 && !embedded && (
              <div className="bot-home-now-row">
                <span className="bot-wait-dot">!</span>
                <span className="grow">{t("bot.metaDecide", { n: decide })}</span>
              </div>
            )}
            {found.map((p) => (
              <div className="bot-home-now-row" key={p.id}>
                <Sparkles size={14} strokeWidth={1.75} />
                <span className="grow ellipsis">
                  {p.title} · {p.summary}
                </span>
                <button className="btn small bot-go" onClick={() => onSend(t("home.handlePatrol", { patrol: p.title }))}>
                  {t("home.handle")}
                </button>
              </div>
            ))}
          </>
        )}
      </div>}

      {home.askPatrols && (
        <div className="bot-home-ask">
          <Eye size={16} strokeWidth={1.75} />
          <div className="grow">
            <div className="bot-can-title">{t("home.askTitle")}</div>
            <div className="bot-can-body">{t("home.askBody")}</div>
          </div>
          <button className="btn small" onClick={() => answer(false)}>
            {t("home.askNo")}
          </button>
          <button className="btn small bot-go" onClick={() => answer(true)}>
            {t("home.askYes")}
          </button>
        </div>
      )}

      <div className="bot-home-section">{t("home.quick")}</div>
      <div className="bot-home-quick">
        {home.quick
          .map((id) => entries.find((e) => e.id === id))
          .filter((e): e is BotHomeEntry => !!e)
          .map((entry) => {
            const Icon = pluginIcon(entry.icon);
            return (
              <button className="chip bot-home-chip" key={entry.id} title={entry.body} style={tone(entry.icon)} onClick={() => use(entry)}>
                <Icon size={13} strokeWidth={2} className="bot-home-chip-icon" />
                {entry.title}
              </button>
            );
          })}
      </div>

      <div className="bot-home-section">{t("home.can")}</div>
      {home.groups.map((group) => (
        <div className="bot-home-group" key={group.id}>
          <div className="bot-home-group-title">{group.title}</div>
          <div className="bot-home-cards">
            {group.entries.map((entry) => {
              const Icon = pluginIcon(entry.icon);
              return (
                <button className="bot-home-entry" key={entry.id} style={tone(entry.icon)} onClick={() => use(entry)}>
                  <span className="cap-tile">
                    <Icon size={16} strokeWidth={1.9} />
                  </span>
                  <span className="grow">
                    <span className="bot-can-title">{entry.title}</span>
                    <span className="bot-can-body">{entry.body}</span>
                  </span>
                  <ArrowRight size={13} strokeWidth={2} className="bot-home-entry-go" />
                </button>
              );
            })}
          </div>
        </div>
      ))}

      {home.wakes.length > 0 && (
        <>
          <div className="bot-home-section">{t("home.wakes")}</div>
          <div className="bot-home-patrols">
            {home.wakes.map((w) => (
              <div className="bot-home-wake" key={w.id}>
                <Clock size={14} strokeWidth={1.75} className="dim" />
                <span className="grow">
                  <span className="bot-can-title">{w.message}</span>
                  <span className="bot-can-body">{w.when}</span>
                </span>
                <button
                  className="icon-btn"
                  title={t("home.wakeCancel")}
                  aria-label={t("home.wakeCancel")}
                  onClick={() => void api.cancelWake(w.id).then(reload, onError)}
                >
                  <X size={13} strokeWidth={2} />
                </button>
              </div>
            ))}
          </div>
        </>
      )}

      <div className="bot-home-section">{t("home.patrols")}</div>
      <div className="bot-home-patrols">
        {home.patrols.map((p) => (
          <label className="bot-home-patrol" key={p.id}>
            <span className="cap-tile is-small" style={tone("eye")}>
              <Eye size={13} strokeWidth={1.9} />
            </span>
            <span className="grow">
              <span className="bot-can-title">{p.title}</span>
              <span className="bot-can-body">{p.enabled && p.summary ? p.summary : p.body}</span>
            </span>
            <input type="checkbox" className="switch" checked={p.enabled} onChange={(e) => toggle(p.id, e.target.checked)} />
          </label>
        ))}
        <div className="bot-home-patrol-foot">
          <span className="grow dim">
            {checked ??
              (home.patrolledAt != null ? t("home.patrolAt", { when: formatWhen(locale, home.patrolledAt) }) : t("home.patrolNever"))}
          </span>
          <button className="btn small" disabled={checking || !home.patrols.some((p) => p.enabled)} onClick={check}>
            <RefreshCw size={12} strokeWidth={1.75} className={checking ? "spin" : undefined} />
            {checking ? t("home.patrolChecking") : t("home.patrolNow")}
          </button>
        </div>
      </div>
    </div>
  );
}

/** Gives an icon tile its color (`--tone`), the same for the same icon wherever it shows. */
const tone = (icon: string | null) => ({ "--tone": iconTone(icon) }) as CSSProperties;

/** A plan's state in the request list: a dot while it waits for approval, a spinner in progress, a tick when done, a cross when cancelled. */
export function PlanMark({ plan, finished }: { plan: Plan; finished: boolean }) {
  const t = useT();
  if (plan.status === "proposed") return <span className="plan-mark is-proposed" />;
  if (plan.status === "discarded")
    return (
      <span className="plan-mark is-discarded">
        <X size={10} strokeWidth={3} />
      </span>
    );
  if (finished)
    return (
      <span className="plan-mark is-done">
        <Check size={10} strokeWidth={3.2} />
      </span>
    );
  return <RunningIcon label={t("plan.statusApproved")} size={14} />;
}
