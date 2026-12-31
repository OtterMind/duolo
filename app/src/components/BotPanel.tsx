import { useCallback, useEffect, useRef, useState } from "react";
import { Check, ChevronRight, Clock, Eye, ListChecks, MessageCircleQuestion, MessageSquare, PanelRightClose, ShieldCheck, X } from "lucide-react";

import { useT } from "../i18n";
import { api, type BotWake, type Plan } from "../lib/api";
import { askBot } from "../lib/botHome";
import { closeBotPanel, showBotPanel, type BotPanelTab } from "../lib/botPanel";
import { awaitingYou, plainLine } from "../lib/format";
import { pendingItems, type Pending } from "../lib/pending";
import { composing, kbd, matches } from "../lib/platform";
import { APPROVE_PLAN } from "./PlanCard";
import { planProgress } from "../lib/plans";
import { AgentIcon } from "./AgentIcon";
import { BotHome, PlanMark, type BotContext } from "./Bot";
import { LanExchangeReview, LanPairRequestCard } from "./LanReview";
import { PlanCard } from "./PlanCard";

interface Props {
  bot: BotContext;
  /** The bot's own task: what the panel says to it goes there. */
  botTask: number;
  /** The bot runs in chat: picking an entry can fill its input; in a terminal it is sent. */
  chat: boolean;
  tab: BotPanelTab;
  onDiscuss?(prompt: string): void;
  onError(err: unknown): void;
}

/**
 * Duolo Bot's side panel (docs/mobile-bot.md): the chat stays a plain chat, and what you approve, answer or start lives here.
 * Three tabs: what waits for you (each item opens in place into its form), the team (plans in progress, recent requests,
 * the bot's follow-ups), and what it can do (the bot's home). Below 1100px it covers the chat as a drawer.
 */
export function BotPanel({ bot, botTask, chat, tab, onDiscuss, onError }: Props) {
  const t = useT();
  const pending = pendingItems(bot.plans, bot.tasks, bot.ask, bot.lan ?? null);
  const say = useCallback(
    (text: string) =>
      void api
        .execute({ type: "send_message", task: botTask, text })
        .then((r) => !r.ok && onError({ code: r.error ?? "internal" }), onError),
    [botTask, onError],
  );
  const prefill = (text: string) => (chat ? askBot(text) : say(text));
  // LAN handoffs must never auto-send untrusted peer input, even if the bot is in terminal mode.
  const discuss = useCallback(
    (prompt: string) => {
      if (onDiscuss) {
        onDiscuss(prompt);
        return;
      }
      if (typeof window !== "undefined" && window.innerWidth <= 1100) {
        closeBotPanel();
      }
      askBot(prompt, { prefillOnly: true, cue: t("lan.discussCue") });
    },
    [onDiscuss, t],
  );
  const tabs: [BotPanelTab, string, number | null][] = [
    ["pending", t("bot.panelPending"), pending.length],
    ["team", t("bot.panelTeam"), null],
    ["can", t("bot.panelCan"), null],
  ];

  return (
    <aside className="bot-panel" aria-label={t("bot.panel")}>
      <div className="bot-panel-head">
        <span className="settings-segmented bot-panel-tabs" role="tablist">
          {tabs.map(([id, label, count]) => (
            <button key={id} role="tab" aria-selected={tab === id} className={tab === id ? "is-on" : ""} onClick={() => showBotPanel(id)}>
              {label}
              {count != null && count > 0 && <span className="bot-panel-count">{count}</span>}
            </button>
          ))}
        </span>
        <button className="icon-btn" title={`${t("bot.panelClose")} (${kbd("⌘⇧Y")})`} aria-label={t("bot.panelClose")} onClick={closeBotPanel}>
          <PanelRightClose size={15} strokeWidth={1.75} />
        </button>
      </div>
      <div className="bot-panel-body">
        {tab === "pending" && <PendingList bot={bot} pending={pending} prefill={prefill} discuss={discuss} say={say} onError={onError} />}
        {tab === "team" && <Team bot={bot} say={say} prefill={prefill} onError={onError} />}
        {tab === "can" && <BotHome bot={bot} onSend={say} onPrefill={prefill} embedded onError={onError} />}
      </div>
    </aside>
  );
}

/** What waits for you: one card each, only one open at a time; the first opens by itself. */
function PendingList({
  bot,
  pending,
  prefill,
  discuss,
  say,
  onError,
}: {
  bot: BotContext;
  pending: Pending[];
  prefill(text: string): void;
  discuss(prompt: string): void;
  say(text: string): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const list = useRef<HTMLDivElement>(null);
  const [picked, setPicked] = useState<string | null>(null);
  // The picked one; the first when none was picked or the picked one was handled; none after closing the open one ("").
  const open = picked === "" ? null : pending.some((p) => p.key === picked) ? picked : (pending[0]?.key ?? null);
  // Keys, unless typing somewhere (the bot's input, a terminal): ↑↓ move, 1–9 pick an option, ⌘↩ approves the open plan, Esc closes.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const pane = list.current?.closest(".pane");
      if (pane?.closest(".panes.is-split") && !pane.classList.contains("is-active")) return;
      if (e.defaultPrevented || composing(e) || document.querySelector('[aria-modal="true"], .scrim, .context-menu')) return;
      if (pane?.querySelector(".ctx-menu")) return;
      if ((e.target as HTMLElement | null)?.closest?.("input, textarea, select, [contenteditable='true']")) return;
      const at = pending.findIndex((p) => p.key === open);
      const item = pending[at];
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        if (pending.length === 0) return;
        e.preventDefault();
        const step = e.key === "ArrowDown" ? 1 : -1;
        setPicked(pending[(Math.max(at, 0) + step + pending.length) % pending.length].key);
      } else if (e.key === "Escape") {
        closeBotPanel();
      } else if (e.repeat) {
        // Holding a key must not answer the next question or approve another plan.
        return;
      } else if (matches(e, "⌘↵") && item?.kind === "plan") {
        e.preventDefault();
        window.dispatchEvent(new CustomEvent(APPROVE_PLAN, { detail: item.plan.id }));
      } else if (/^[1-9]$/.test(e.key) && !e.metaKey && !e.ctrlKey && !e.altKey && item) {
        const n = Number(e.key) - 1;
        if (item.kind === "ask" && n < item.ask.options.length) say(item.ask.options[n]);
        if (item.kind === "choice" && item.task.waiting && n < item.task.waiting.options.length) {
          void api
            .execute({ type: "answer", task: item.task.id, option: n, prompt: item.task.waiting.seq })
            .then((r) => !r.ok && onError({ code: r.error ?? "internal" }), onError);
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pending, open, say, onError]);
  if (pending.length === 0) {
    return (
      <div ref={list} className="bot-panel-empty">
        <Check size={16} strokeWidth={2} />
        {t("bot.pendingNone")}
      </div>
    );
  }
  return (
    <div ref={list} className="bot-pending">
      {pending.map((item) => (
        <PendingCard
          key={item.key}
          item={item}
          open={item.key === open}
          onToggle={() => setPicked(item.key === open ? "" : item.key)}
          bot={bot}
          prefill={prefill}
          discuss={discuss}
          say={say}
          onError={onError}
        />
      ))}
      <div className="bot-panel-keys">{t("bot.panelKeys")}</div>
    </div>
  );
}

function PendingCard({
  item,
  open,
  onToggle,
  bot,
  prefill,
  discuss,
  say,
  onError,
}: {
  item: Pending;
  open: boolean;
  onToggle(): void;
  bot: BotContext;
  prefill(text: string): void;
  discuss(prompt: string): void;
  say(text: string): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const head =
    item.kind === "ask"
      ? { tile: "is-ask", icon: <MessageCircleQuestion size={15} strokeWidth={1.9} />, title: item.ask.question || t("bot.askTitle"), sub: t("bot.askSub") }
      : item.kind === "plan"
      ? {
          tile: "is-plan",
          icon: <ListChecks size={15} strokeWidth={1.9} />,
          title: item.plan.title,
          sub: t("bot.pendingPlan", { plan: item.plan.id, n: item.plan.items.length + item.plan.automations.length + item.plan.actions.length }),
        }
      : item.kind === "choice"
        ? {
            tile: "is-choice",
            icon: <MessageCircleQuestion size={15} strokeWidth={1.9} />,
            title: `#${item.task.id} ${item.task.title}`,
            sub: t("bot.pendingChoice"),
          }
        : item.kind === "lanPair"
          ? {
              tile: "is-lan-pair",
              icon: <ShieldCheck size={15} strokeWidth={1.9} />,
              title: t("lan.pendingPairTitle", { name: item.request.displayName || item.request.peerId }),
              sub: t("lan.pendingPairSub", { code: item.request.sasCode }),
            }
          : item.kind === "lanExchange"
            ? {
                tile: "is-lan-ask",
                icon: <MessageSquare size={15} strokeWidth={1.9} />,
                title: t("lan.pendingExchangeTitle", { name: item.exchange.peerName || item.exchange.peerId }),
                sub:
                  [
                    item.exchange.targetBotName ? `@${item.exchange.targetBotName}` : null,
                    item.exchange.projectId,
                    plainLine(item.exchange.text),
                  ]
                    .filter(Boolean)
                    .join(" · ") || t("lan.pendingExchangeSub"),
              }
            : {
                tile: "is-review",
                icon: <Eye size={15} strokeWidth={1.9} />,
                title: `#${item.task.id} ${item.task.title}`,
                sub: t("bot.pendingReview", { n: item.task.review?.findings.filter(awaitingYou).length ?? 0 }),
              };
  return (
    <div className={`bot-pending-card ${open ? "is-open" : ""}`}>
      <button className="bot-pending-head" aria-expanded={open} onClick={onToggle}>
        <span className={`bot-tile ${head.tile}`}>{head.icon}</span>
        <span className="grow">
          <span className="bot-pending-title ellipsis">{head.title}</span>
          <span className="bot-pending-sub ellipsis">{head.sub}</span>
        </span>
        <ChevronRight size={13} strokeWidth={2} className="bot-pending-chevron" />
      </button>
      {open && item.kind === "plan" && (
        <PlanCard
          plan={item.plan}
          tasks={bot.tasks}
          onOpenTask={bot.onOpenTask}
          onRevise={(plan) => prefill(t("plan.revisePrefix", { plan: plan.id }) + " ")}
          onSay={say}
          embedded
          onError={onError}
        />
      )}
      {open && item.kind === "choice" && <Choice task={item.task} bot={bot} onError={onError} />}
      {open && item.kind === "ask" && (
        <div className="bot-pending-body">
          <div className="bot-choice">
            {item.ask.options.map((option, i) => (
              <button key={i} className="bot-choice-option" onClick={() => say(option)}>
                <span className="bot-choice-key">{i + 1}</span>
                <span className="grow">{option}</span>
              </button>
            ))}
          </div>
          <span className="bot-panel-hint">{t("bot.askHint")}</span>
        </div>
      )}
      {open && item.kind === "lanPair" && <LanPairRequestCard request={item.request} onError={onError} compact />}
      {open && item.kind === "lanExchange" && <LanExchangeReview exchange={item.exchange} onDiscuss={discuss} onError={onError} compact />}
      {open && item.kind === "review" && (
        <div className="bot-pending-body">
          <p className="bot-pending-text">{t("bot.pendingReviewBody")}</p>
          <div className="bot-actions">
            <button className="btn bot-go grow" onClick={() => bot.onOpenTask(item.task.id)}>
              {t("bot.openTask")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

/** A dispatched task waits for your choice: its question, detail and options; picking one answers it. */
function Choice({ task, bot, onError }: { task: BotContext["tasks"][number]; bot: BotContext; onError(err: unknown): void }) {
  const t = useT();
  // Without one Duolo read, it is answered on the task's screen.
  const waiting = task.waiting;
  const answer = (option: number) =>
    waiting &&
    void api
      .execute({ type: "answer", task: task.id, option, prompt: waiting.seq })
      .then((r) => !r.ok && onError({ code: r.error ?? "internal" }), onError);
  return (
    <div className="bot-pending-body">
      {waiting?.question && <p className="bot-pending-text">{waiting.question}</p>}
      {waiting?.detail && <code className="bot-wait-detail">{waiting.detail}</code>}
      {waiting && (
        <div className="bot-choice">
          {waiting.options.map((option, i) => (
            <button key={i} className="bot-choice-option" onClick={() => answer(i)}>
              <span className="bot-choice-key">{i + 1}</span>
              <span className="grow">{option}</span>
            </button>
          ))}
        </div>
      )}
      <button className="link-btn" onClick={() => bot.onOpenTask(task.id)}>
        {t("bot.openTask")}
      </button>
    </div>
  );
}

/** Plans in progress with their tasks, recent requests (open one to see it), and the bot's follow-ups. */
function Team({ bot, say, prefill, onError }: { bot: BotContext; say(text: string): void; prefill(text: string): void; onError(err: unknown): void }) {
  const t = useT();
  const [wakes, setWakes] = useState<BotWake[]>([]);
  const [opened, setOpened] = useState<number | null>(null);
  const reload = useCallback(() => void api.botHome().then((home) => setWakes(home.wakes), onError), [onError]);
  useEffect(reload, [reload]);
  const rows = [...bot.plans].reverse().map((plan) => ({ plan, progress: planProgress(plan, bot.tasks) }));
  const active = rows.filter((r) => r.plan.status === "approved" && !r.plan.direct && r.progress.group === "active");
  const recent = rows.filter((r) => !active.includes(r) && r.plan.status !== "proposed").slice(0, 10);
  const card = (plan: Plan) => (
    <PlanCard
      plan={plan}
      tasks={bot.tasks}
      onOpenTask={bot.onOpenTask}
      onRevise={(p) => prefill(t("plan.revisePrefix", { plan: p.id }) + " ")}
      onSay={say}
      onError={onError}
    />
  );
  return (
    <div className="bot-team">
      <div className="bot-panel-section">{t("bot.historyActive")}</div>
      {active.length === 0 ? (
        <div className="bot-panel-hint">{t("bot.teamNone")}</div>
      ) : (
        active.map(({ plan }) => <div key={plan.id}>{card(plan)}</div>)
      )}
      {wakes.length > 0 && (
        <>
          <div className="bot-panel-section">{t("home.wakes")}</div>
          <div className="bot-home-patrols">
            {wakes.map((w) => (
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
      {recent.length > 0 && (
        <>
          <div className="bot-panel-section">{t("bot.history")}</div>
          <div className="bot-team-recent">
            {recent.map(({ plan, progress }) => (
              <div key={plan.id}>
                <button className="bot-team-row" aria-expanded={opened === plan.id} onClick={() => setOpened(opened === plan.id ? null : plan.id)}>
                  <PlanMark plan={plan} finished={progress.finished} />
                  <span className="grow ellipsis">{plan.direct ? t("plan.direct") : plan.title}</span>
                  {plan.items[0] && <AgentIcon kind={plan.items[0].writer.kind} size={12} />}
                  <ChevronRight size={12} strokeWidth={2} className="bot-pending-chevron" />
                </button>
                {opened === plan.id && card(plan)}
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}
