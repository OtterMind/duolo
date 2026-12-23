import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import { Check, ChevronDown, ChevronRight, CircleSlash, X } from "lucide-react";
import { useT, type MessageKey } from "../i18n";
import { api, type Finding, type Review, type Task } from "../lib/api";
import type { AgentOption, EnvStatus } from "../lib/agents";
import { awaitingYou, elapsed, toSend, writerOf } from "../lib/format";
import { placeMenu, visibleSpan } from "../lib/placement";
import { pluginOf } from "../lib/plugins";
import { AgentIcon, AgentList, Popover, useNow } from "../ui";
import { Markdown } from "./Markdown";

export function ReviewPanel({
  task,
  agents,
  envStatus,
  embedded = false,
  onError,
  onClose,
}: {
  task: Task;
  agents: AgentOption[];
  envStatus: EnvStatus;
  embedded?: boolean;
  onError(err: unknown): void;
  onClose(): void;
}) {
  const t = useT();
  const writer = writerOf(task) ?? task.agents[0];
  const writerName = writer?.name ?? "";
  const running = task.reviewingSince != null;
  const now = useNow(running);
  const [picking, setPicking] = useState<"reviewer" | "fixer" | null>(null);
  const [showEarlier, setShowEarlier] = useState(false);
  const foot = useRef<HTMLDivElement>(null);
  const review = task.review;
  const preview = running ? task.reviewPreview ?? [] : [];
  const earlier = running && review ? [review, ...task.earlierReviews] : task.earlierReviews;
  const self = !!review?.selfReview;
  const offerSelf = task.canSelfReview && (!review || (self && !review.ok) || review.staleBase != null);
  const reviewer = running ? task.reviewer : review?.reviewer ?? task.reviewer;
  const reviewers = reviewersFirst(agents.filter((a) => a.reviews), task.reviewer.kind);
  const others = reviewers.filter((a) => a.id !== writer?.kind && (!self || a.id !== review?.reviewer?.kind));
  const independent = self || (!review && (task.canSelfReview || others.some((a) => a.installed)));
  const choices = independent ? others : reviewers;
  const start = (id: string) => {
    setPicking(null);
    void api.startReview(task.id, id).catch(onError);
  };
  // What goes back to be fixed: P0 and unverified possible blockers by default, the rest when ticked; nothing by
  // default when the approach needs rethinking.
  const [picked, setPicked] = useState<Set<number>>(() => defaultPicks(review));
  const [fixer, setFixer] = useState(writer?.kind ?? "");
  const roundKey = review ? `${review.round}:${review.finishedAt}` : "";
  useEffect(() => {
    setPicked(defaultPicks(review));
    setFixer(writer?.kind ?? "");
    // eslint-disable-next-line react-hooks/exhaustive-deps -- a new round starts over
  }, [roundKey, writer?.kind]);
  const sendable = review?.findings.filter(toSend) ?? [];
  const todo = sendable.filter((f) => picked.has(f.id)).length;
  const fixerName = agents.find((a) => a.id === fixer)?.name ?? writerName;
  const sendToWriter = (text: string) => api.sendText({ task: task.id, agent: writer.id }, text, true);
  const onSend = () => {
    if (!review || !writer) return;
    const items = review.findings.length > 0 ? sendable.filter((f) => picked.has(f.id)).map((f) => f.id) : undefined;
    // Worded by the computer, the same as when sent from a phone; another agent takes the task over to fix them.
    void api.sendFindings(task.id, review.round, items, fixer !== writer.kind ? fixer : undefined).catch(onError);
    onClose();
  };
  const onPick = (f: Finding, on: boolean) =>
    setPicked((now) => {
      const next = new Set(now);
      if (on) next.add(f.id);
      else next.delete(f.id);
      return next;
    });
  const onDecide = (f: Finding, decision: "accepted" | "must_fix") => {
    void api.decideFinding(task.id, f.id, decision).then(() => {
      if (decision === "must_fix" && writer) return sendToWriter(t("review.mustFix", { id: f.id, text: f.text }));
    }).catch(onError);
  };
  // Send unstructured reviews in full and only unresolved items from structured reviews.
  const canSend = !!review?.ok && (review.findings.length === 0 ? review.verdict !== "pass" : sendable.length > 0);
  const anyFixed = !!review?.findings.some((f) => f.reply?.fixed);
  const rework = review?.ok && review.verdict === "rework";
  return (
    <aside className={`review-panel ${embedded ? "is-embedded" : ""}`}>
      <div className="review-head">
        <span className="grow">
          {!running && !review ? t("menu.review") : t("review.panelTitle", { agent: reviewer.name })}
          <span className="meta">
            {running
              ? ` · ${t("review.inProgress", { time: elapsed(task.reviewingSince!, now) })}`
              : review
                ? ` · ${t("common.ago", { time: elapsed(review.finishedAt, now) })}`
                : ""}
          </span>
        </span>
        {!embedded && (
          <button className="icon-btn" title={t("common.collapse")} onClick={onClose}>
            <X size={14} strokeWidth={1.75} />
          </button>
        )}
      </div>
      <div className="review-body">
        {running && (
          <p className="review-note">{t("review.runningNote", {
              branch: task.branch,
              base: task.reviewingBase ?? task.base,
              reviewer: task.reviewer.name,
              writer: writerName,
            })}</p>
        )}
        {running && pluginOf(task.reviewer.kind)?.reviewsReadOnly === false && (
          <p className="review-note">{t("review.notReadOnly", { agent: task.reviewer.name })}</p>
        )}
        {preview.length > 0 && (
          <section className="review-preview" aria-live="polite">
            <p className="review-note">{t("review.preview", { n: preview.length })}</p>
            <ol className="findings">
              {preview.map((f) => <FindingItem key={f.id} finding={f} />)}
            </ol>
          </section>
        )}
        {running && task.reviewProgress.length > 0 && <ReviewProgress lines={task.reviewProgress} />}
        {review?.staleBase != null && !running && (
          <p className="review-note is-warning">{t("review.staleNote", { base: review.staleBase })}</p>
        )}
        {!running && review && rework && (
          <p className="review-note is-warning">{t("review.rework", { agent: review.reviewer?.name ?? task.reviewer.name })}</p>
        )}
        {!running && review && <ReviewRound review={review} now={now} onDecide={onDecide} picked={picked} onPick={onPick} />}
        {review && !running && review.round >= 2 && <p className="review-note">{t("review.manyRounds", { n: review.round + 1 })}</p>}
        {!running && offerSelf && writer && (
          <div className="review-first">
            <button className="btn primary" onClick={() => void api.startSelfReview(task.id, writer.id).catch(onError)}>
              <AgentIcon kind={writer.kind} size={14} />
              {t("review.self", { agent: writerName })}
            </button>
            <p className="review-note">{t("review.selfNote")}</p>
          </div>
        )}
        {!running && !review && (
          <>
            <AgentList
              title={t(independent ? "review.independent" : "review.start")}
              agents={choices}
              selected={task.reviewer.kind}
              reviewing
              onPick={start}
            />
            {choices.length === 0 && <p className="review-note">{t(EMPTY_NOTE[envStatus])}</p>}
          </>
        )}
        {earlier.length > 0 && (
          <div className="review-earlier">
            <button className="review-toggle" onClick={() => setShowEarlier((v) => !v)}>
              {showEarlier ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
              {t("review.earlier", { n: earlier.length })}
            </button>
            {showEarlier &&
              earlier.map((r) => <ReviewRound key={r.round + ":" + r.finishedAt} review={r} now={now} />)}
          </div>
        )}
      </div>
      {/* Shown when empty too: its top line continues the other bottom bars' line. */}
      <div className="review-foot" ref={foot}>
        {running ? (
          <button className="btn" onClick={() => void api.cancelReview(task.id).catch(onError)}>
            {t("review.stop")}
          </button>
        ) : review && (
          <>
            {canSend && (
              <div className="dropdown-anchor btn-split">
                <button
                  className={`btn ${rework ? "" : "primary"}`}
                  disabled={review.findings.length > 0 && todo === 0}
                  onClick={onSend}
                >
                  {review.findings.length > 0
                    ? t("review.sendItems", { n: todo, agent: fixerName })
                    : t("review.sendToWriter", { agent: fixerName })}
                </button>
                <button
                  className={`btn ${rework ? "" : "primary"}`}
                  title={t("review.fixerTitle")}
                  onClick={() => setPicking((p) => (p === "fixer" ? null : "fixer"))}
                >
                  <ChevronDown size={13} />
                </button>
                {picking === "fixer" && (
                  <FootPicker
                    title={t("review.fixerTitle")}
                    note={t("review.fixerNote", { agent: writerName })}
                    agents={[...agents.filter((a) => a.id === writer?.kind), ...agents.filter((a) => a.id !== writer?.kind)]}
                    selected={fixer}
                    emptyNote={t(EMPTY_NOTE[envStatus])}
                    foot={foot}
                    onPick={(id) => {
                      setPicking(null);
                      setFixer(id);
                    }}
                    onClose={() => setPicking(null)}
                  />
                )}
              </div>
            )}
            <div className="dropdown-anchor">
              <button
                className={`btn ${!canSend && (self || anyFixed) ? "primary" : ""}`}
                onClick={() => setPicking((p) => (p === "reviewer" ? null : "reviewer"))}
              >
                {self ? t("review.independent") : anyFixed ? t("review.recheck") : t("review.rerun")}
              </button>
              {picking === "reviewer" && (
                <FootPicker
                  title={t("newTask.reviewerTitle")}
                  agents={choices}
                  selected={task.reviewer.kind}
                  reviewing
                  emptyNote={t(EMPTY_NOTE[envStatus])}
                  foot={foot}
                  onPick={start}
                  onClose={() => setPicking(null)}
                />
              )}
            </div>
          </>
        )}
      </div>
    </aside>
  );
}

/** What the reviewer did lately, while it runs; follows the newest line unless the user scrolled up to read. */
function ReviewProgress({ lines }: { lines: string[] }) {
  const box = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  useEffect(() => {
    const el = box.current;
    if (el && following.current) el.scrollTop = el.scrollHeight;
  }, [lines]);
  return (
    <div
      ref={box}
      className="review-progress"
      onScroll={(e) => {
        const el = e.currentTarget;
        following.current = el.scrollHeight - el.scrollTop - el.clientHeight < 8;
      }}
    >
      {lines.map((line, i) => <div key={i}>{line}</div>)}
    </div>
  );
}

/** Earlier rounds are read-only. */
function ReviewRound({
  review,
  now,
  onDecide,
  picked,
  onPick,
}: {
  review: Review;
  now: number;
  onDecide?(f: Finding, decision: "accepted" | "must_fix"): void;
  picked?: Set<number>;
  onPick?(f: Finding, on: boolean): void;
}) {
  const t = useT();
  const [full, setFull] = useState(false);
  const [optional, setOptional] = useState(false);
  const structured = review.ok && review.findings.length > 0;
  // P2 is optional: folded away in the latest round unless one was handled.
  const folded = onPick ? review.findings.filter((f) => f.severity === "style" && toSend(f) && !picked?.has(f.id)) : [];
  const shown = review.findings.filter((f) => !folded.includes(f));
  const item = (f: Finding) => (
    <FindingItem
      key={f.id}
      finding={f}
      onDecide={onDecide}
      picked={onPick && toSend(f) ? !!picked?.has(f.id) : undefined}
      onPick={onPick}
    />
  );
  return (
    <section className={`review-round ${onDecide ? "" : "is-earlier"}`}>
      <div className="review-round-head">
        {review.reviewer && <AgentIcon kind={review.reviewer.kind} size={12} title={review.reviewer.name} />}
        <span>{t("review.round", { n: review.round })}</span>
        {review.selfReview && review.reviewer && <span>{t("review.self", { agent: review.reviewer.name })}</span>}
        {!onDecide && <span className="meta">· {t("common.ago", { time: elapsed(review.finishedAt, now) })}</span>}
      </div>
      {review.reason && <p className="review-note">{t("review.reason", { reason: review.reason })}</p>}
      {review.focus && <p className="review-note">{t("review.focus", { focus: review.focus })}</p>}
      {review.overstepped?.map((what) => (
        <p key={what} className="review-note is-warning">{what}</p>
      ))}
      {structured ? (
        <>
          <p className="review-summary">{review.summary}</p>
          <ol className="findings">{shown.map(item)}</ol>
          {folded.length > 0 && (
            <>
              <button className="review-toggle" onClick={() => setOptional((v) => !v)}>
                {optional ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                {t("review.optionalItems", { n: folded.length })}
              </button>
              {optional && <ol className="findings">{folded.map(item)}</ol>}
            </>
          )}
          <button className="review-toggle" onClick={() => setFull((v) => !v)}>
            {full ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
            {full ? t("review.hideFull") : t("review.showFull")}
          </button>
          {full && (
            <div className="review-text">
              <Markdown text={review.output} />
            </div>
          )}
        </>
      ) : (
        <div className={`review-text ${review.ok ? "" : "is-failed"}`}>
          <Markdown text={review.output} />
        </div>
      )}
    </section>
  );
}

function FindingItem({
  finding: f,
  onDecide,
  picked,
  onPick,
}: {
  finding: Finding;
  onDecide?(f: Finding, decision: "accepted" | "must_fix"): void;
  /** Whether it goes back to be fixed; undefined when it can't. */
  picked?: boolean;
  onPick?(f: Finding, on: boolean): void;
}) {
  const t = useT();
  return (
    <li className={`finding ${f.open ? "" : "is-settled"}`}>
      <div className="finding-head">
        {picked !== undefined && onPick ? (
          <input
            type="checkbox"
            className="finding-pick"
            checked={picked}
            title={t("review.pickTitle")}
            onChange={(e) => onPick(f, e.currentTarget.checked)}
          />
        ) : (
          <span className="finding-no">{f.id}</span>
        )}
        <span className={`finding-sev sev-${f.severity}`}>{t(SEVERITY[f.severity])}</span>
        {f.location && <code className="finding-loc ellipsis">{f.location}</code>}
      </div>
      <div className="finding-text">{f.text}</div>
      {f.reply && (
        <div className={`finding-reply ${f.reply.fixed ? "is-fixed" : "is-declined"}`}>
          {f.reply.fixed ? <Check size={12} /> : <CircleSlash size={12} />}
          <span>
            <b>{f.reply.fixed ? t("review.replyFixed") : t("review.replyDeclined")}</b>
            {f.reply.note && ` · ${f.reply.note}`}
          </span>
        </div>
      )}
      {f.decision === "accepted" && <div className="finding-decision">{t("review.accepted")}</div>}
      {(f.decision === "must_fix" || f.sent) && !f.reply && <div className="finding-decision">{t("review.sentBack")}</div>}
      {f.queued && !f.sent && f.decision !== "must_fix" && !f.reply && (
        <div className="finding-decision">{t("review.queued")}</div>
      )}
      {onDecide && awaitingYou(f) && (
        <div className="finding-actions">
          <button className="btn small" onClick={() => onDecide(f, "accepted")}>
            {t("review.accept")}
          </button>
          <button className="btn small" onClick={() => onDecide(f, "must_fix")}>
            {t("review.insist")}
          </button>
        </div>
      )}
    </li>
  );
}

const SEVERITY: Record<Finding["severity"], MessageKey> = {
  critical: "review.severity.critical",
  suggestion: "review.severity.suggestion",
  style: "review.severity.style",
};

/** The note for an empty list of reviewers: it may just not be known yet. */
const EMPTY_NOTE: Record<EnvStatus, MessageKey> = {
  checking: "review.checkingReviewers",
  failed: "review.reviewersUnknown",
  done: "review.noReviewers",
};

/** P0 and unverified possible blockers not sent yet, unless the approach needs rethinking: then the owner picks. */
function defaultPicks(review: Review | null): Set<number> {
  if (!review || review.verdict === "rework") return new Set();
  return new Set(review.findings.filter((f) => toSend(f) && f.blocking).map((f) => f.id));
}

/** The current one first. */
function reviewersFirst(agents: AgentOption[], current: string): AgentOption[] {
  return [...agents.filter((a) => a.id === current), ...agents.filter((a) => a.id !== current)];
}

/**
 * A list of agents to pick from, hanging off the panel's footer on the side with room: the footer may be at the
 * window's bottom, or in a split pane only 140px tall.
 */
function FootPicker({
  title,
  note,
  agents,
  selected,
  reviewing,
  emptyNote,
  foot,
  onPick,
  onClose,
}: {
  title: string;
  note?: string;
  agents: AgentOption[];
  selected: string;
  reviewing?: boolean;
  /** For an empty list: it would look like the button did nothing. */
  emptyNote: string;
  foot: RefObject<HTMLDivElement>;
  onPick(id: string): void;
  onClose(): void;
}) {
  const [style, setStyle] = useState<CSSProperties>();
  useLayoutEffect(() => {
    const anchor = foot.current;
    const menu = anchor?.querySelector<HTMLElement>(".dropdown");
    if (!anchor || !menu) return;
    const place = () => {
      // Its height uncapped: once capped, the list has shrunk to fit.
      const cap = menu.style.maxHeight;
      menu.style.maxHeight = "";
      const natural = menu.scrollHeight;
      menu.style.maxHeight = cap;
      // The menu overlaps the footer by as much as it keeps clear of the window's edge (see .review-foot .dropdown).
      const { up, maxHeight } = placeMenu(anchor.getBoundingClientRect(), visibleSpan(anchor), natural);
      setStyle(up ? { top: "auto", bottom: "calc(100% - 4px)", maxHeight } : { top: "calc(100% - 4px)", bottom: "auto", maxHeight });
    };
    place();
    // The window, or the pane in a split, may change size while the menu is open.
    const observer = new ResizeObserver(place);
    observer.observe(anchor.closest(".review-panel") ?? anchor);
    window.addEventListener("resize", place);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", place);
    };
  }, [foot, agents.length, emptyNote]);
  return (
    <Popover style={style} onClose={onClose}>
      <AgentList title={title} agents={agents} selected={selected} reviewing={reviewing} onPick={onPick} />
      {agents.length === 0 && <p className="review-note">{emptyNote}</p>}
      {note && agents.length > 1 && <p className="review-note">{note}</p>}
    </Popover>
  );
}
