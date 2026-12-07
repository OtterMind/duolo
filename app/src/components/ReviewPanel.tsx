import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import { Check, ChevronDown, ChevronRight, CircleSlash, X } from "lucide-react";
import { useT, type MessageKey } from "../i18n";
import { api, type Finding, type Review, type Task } from "../lib/api";
import type { AgentOption, EnvStatus } from "../lib/agents";
import { awaitingYou, elapsed, toSend, writerOf } from "../lib/format";
import { placeMenu, visibleSpan } from "../lib/placement";
import { AgentIcon, AgentList, Popover, useNow } from "../ui";
import { Markdown } from "./Markdown";

export function ReviewPanel({
  task,
  agents,
  envStatus,
  onError,
  onClose,
}: {
  task: Task;
  agents: AgentOption[];
  envStatus: EnvStatus;
  onError(err: unknown): void;
  onClose(): void;
}) {
  const t = useT();
  const writer = writerOf(task) ?? task.agents[0];
  const writerName = writer?.name ?? "";
  const running = task.reviewingSince != null;
  const now = useNow(running);
  const [picking, setPicking] = useState(false);
  const [showEarlier, setShowEarlier] = useState(false);
  const foot = useRef<HTMLDivElement>(null);
  const review = task.review;
  const remaining = review?.findings.filter(toSend) ?? [];
  const todo = remaining.length;
  const sendToWriter = (text: string) => api.sendText({ task: task.id, agent: writer.id }, text, true);
  const onSend = () => {
    if (!review || !writer) return;
    // Worded by the computer, the same as when sent from a phone.
    void api.sendFindings(task.id, review.round).catch(onError);
    onClose();
  };
  const onDecide = (f: Finding, decision: "accepted" | "must_fix") => {
    void api.decideFinding(task.id, f.id, decision).then(() => {
      if (decision === "must_fix" && writer) return sendToWriter(t("review.mustFix", { id: f.id, text: f.text }));
    }).catch(onError);
  };
  // Send unstructured reviews in full and only unresolved items from structured reviews.
  const canSend = !!review?.ok && (review.findings.length === 0 || todo > 0);
  const anyFixed = !!review?.findings.some((f) => f.reply?.fixed);
  return (
    <aside className="review-panel">
      <div className="review-head">
        <span className="grow">
          {t("review.panelTitle", { agent: task.reviewer.name })}
          <span className="meta">
            {running
              ? ` · ${t("review.inProgress", { time: elapsed(task.reviewingSince!, now) })}`
              : review
                ? ` · ${t("common.ago", { time: elapsed(review.finishedAt, now) })}`
                : ""}
          </span>
        </span>
        <button className="icon-btn" title={t("common.collapse")} onClick={onClose}>
          <X size={14} strokeWidth={1.75} />
        </button>
      </div>
      <div className="review-body">
        {running && (
          <p className="review-note">{t("review.runningNote", {
              branch: task.branch,
              base: task.base,
              reviewer: task.reviewer.name,
              writer: writerName,
            })}</p>
        )}
        {running && task.reviewProgress.length > 0 && <ReviewProgress lines={task.reviewProgress} />}
        {review && <ReviewRound review={review} now={now} onDecide={onDecide} />}
        {!running && !review && <p className="review-note">{t("review.none")}</p>}
        {task.earlierReviews.length > 0 && (
          <div className="review-earlier">
            <button className="review-toggle" onClick={() => setShowEarlier((v) => !v)}>
              {showEarlier ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
              {t("review.earlier", { n: task.earlierReviews.length })}
            </button>
            {showEarlier &&
              task.earlierReviews.map((r) => <ReviewRound key={r.round + ":" + r.finishedAt} review={r} now={now} />)}
          </div>
        )}
      </div>
      <div className="review-foot" ref={foot}>
        {running ? (
          <button className="btn" onClick={() => void api.cancelReview(task.id).catch(onError)}>
            {t("review.stop")}
          </button>
        ) : (
          <>
            {canSend && (
              <button className="btn primary" onClick={onSend}>
                {todo > 0
                  ? t("review.sendItems", { n: todo, agent: writerName })
                  : t("review.sendToWriter", { agent: writerName })}
              </button>
            )}
            <div className="dropdown-anchor">
              <button className={`btn ${!canSend && anyFixed ? "primary" : ""}`} onClick={() => setPicking((p) => !p)}>
                {!review ? t("review.start") : anyFixed ? t("review.recheck") : t("review.rerun")}
              </button>
              {picking && (
                <ReviewerPicker
                  task={task}
                  agents={agents}
                  envStatus={envStatus}
                  foot={foot}
                  onPick={(id) => {
                    setPicking(false);
                    void api.startReview(task.id, id).catch(onError);
                  }}
                  onClose={() => setPicking(false)}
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
}: {
  review: Review;
  now: number;
  onDecide?(f: Finding, decision: "accepted" | "must_fix"): void;
}) {
  const t = useT();
  const [full, setFull] = useState(false);
  const structured = review.ok && review.findings.length > 0;
  return (
    <section className={`review-round ${onDecide ? "" : "is-earlier"}`}>
      <div className="review-round-head">
        {review.reviewer && <AgentIcon kind={review.reviewer.kind} size={12} title={review.reviewer.name} />}
        <span>{t("review.round", { n: review.round })}</span>
        {!onDecide && <span className="meta">· {t("common.ago", { time: elapsed(review.finishedAt, now) })}</span>}
      </div>
      {review.reason && <p className="review-note">{t("review.reason", { reason: review.reason })}</p>}
      {review.focus && <p className="review-note">{t("review.focus", { focus: review.focus })}</p>}
      {structured ? (
        <>
          <p className="review-summary">{review.summary}</p>
          <ol className="findings">
            {review.findings.map((f) => (
              <FindingItem key={f.id} finding={f} onDecide={onDecide} />
            ))}
          </ol>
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
}: {
  finding: Finding;
  onDecide?(f: Finding, decision: "accepted" | "must_fix"): void;
}) {
  const t = useT();
  return (
    <li className={`finding ${f.open ? "" : "is-settled"}`}>
      <div className="finding-head">
        <span className="finding-no">{f.id}</span>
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
      {f.decision === "must_fix" && !f.reply && <div className="finding-decision">{t("review.sentBack")}</div>}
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

/**
 * List review-capable agents, with the current reviewer first. Hangs off the panel's footer, on the side with room:
 * the footer may be at the window's bottom, or in a split pane only 140px tall.
 */
function ReviewerPicker({
  task,
  agents,
  envStatus,
  foot,
  onPick,
  onClose,
}: {
  task: Task;
  agents: AgentOption[];
  envStatus: EnvStatus;
  foot: RefObject<HTMLDivElement>;
  onPick(id: string): void;
  onClose(): void;
}) {
  const t = useT();
  const [style, setStyle] = useState<CSSProperties>();
  const reviewers = agents.filter((a) => a.reviews);
  const ordered = [...reviewers.filter((a) => a.id === task.reviewer.kind), ...reviewers.filter((a) => a.id !== task.reviewer.kind)];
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
      setStyle(up ? { top: "auto", bottom: "calc(100% - 8px)", maxHeight } : { top: "calc(100% - 8px)", bottom: "auto", maxHeight });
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
  }, [foot, ordered.length, envStatus]);
  return (
    <Popover style={style} onClose={onClose}>
      <AgentList title={t("newTask.reviewerTitle")} agents={ordered} selected={task.reviewer.kind} onPick={onPick} />
      {/* An empty list would look like the button did nothing. */}
      {ordered.length === 0 && <p className="review-note">{t(EMPTY_NOTE[envStatus])}</p>}
    </Popover>
  );
}
