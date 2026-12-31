import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { Check, ChevronDown, ChevronRight, X } from "lucide-react";
import { useT, type MessageKey } from "../i18n";
import { api, type Finding, type Review, type Task } from "../lib/api";
import type { AgentOption, EnvStatus } from "../lib/agents";
import { awaitingYou, elapsed, toSend, unanswered, writerOf } from "../lib/format";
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
  const foot = useRef<HTMLDivElement>(null);
  const review = task.review;
  const preview = running ? task.reviewPreview ?? [] : [];
  const earlier = running && review ? [review, ...task.earlierReviews] : task.earlierReviews;
  const self = !!review?.selfReview;
  const offerSelf = task.canSelfReview && (!review || (self && !review.ok) || review.staleBase != null);
  const reviewer = running ? task.reviewer : review?.reviewer ?? task.reviewer;
  const reviewers = reviewersFirst(agents.filter((a) => a.reviews), task.reviewer.kind, writer?.kind);
  // The writer can review its own work too. Before the first round its self-review, offered above the list, stands for it.
  const choices = !review && offerSelf ? reviewers.filter((a) => a.id !== writer?.kind) : reviewers;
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
  const onDecide = (f: Finding, decision: "accepted" | "must_fix") => {
    void api.decideFinding(task.id, f.id, decision).then(() => {
      if (decision === "must_fix" && writer) return sendToWriter(t("review.mustFix", { id: f.id, text: f.text }));
    }).catch(onError);
  };
  // Send unstructured reviews in full and only unresolved items from structured reviews.
  const canSend = !!review?.ok && (review.findings.length === 0 ? review.verdict !== "pass" : sendable.length > 0);
  const anyFixed = !!review?.findings.some((f) => f.reply?.fixed);
  const rework = review?.ok && review.verdict === "rework";
  const latest = task.reviewProgress?.[task.reviewProgress.length - 1];
  const round = running ? (review?.round ?? 0) + 1 : review?.round;
  const head = running
    ? [t("review.runningTitle", { agent: reviewer.name }), t("review.round", { n: round! }), elapsed(task.reviewingSince!, now)]
    : review
      ? roundLine(t, review, reviewer.name, now)
      : [];
  return (
    <aside className={`review-panel ${embedded ? "is-embedded" : ""}`}>
      <div className="review-body">
        {(head.length > 0 || !embedded) && (
          <div className="review-line">
            {head.length > 0 && <AgentIcon kind={reviewer.kind} size={13} />}
            <span className="grow">{head.join(" · ")}</span>
            {!embedded && (
              <button className="icon-btn" title={t("common.collapse")} onClick={onClose}>
                <X size={14} strokeWidth={1.75} />
              </button>
            )}
          </div>
        )}
        {running && (
          // Only a step is cut short, being in All progress too: the note is nowhere else.
          <p className={`review-summary ${latest != null ? "review-progress" : ""}`}>
            {latest ??
              t("review.runningNote", {
                branch: task.branch,
                base: task.reviewingBase ?? task.base,
                reviewer: task.reviewer.name,
                writer: writerName,
              })}
          </p>
        )}
        {running && (task.reviewingReadOnly ?? pluginOf(task.reviewer.kind)?.reviewsReadOnly) === false && (
          <p className="review-note">{t("review.notReadOnly", { agent: task.reviewer.name })}</p>
        )}
        {preview.length > 0 && (
          <section className="review-preview" aria-live="polite">
            <GroupHead label={t("review.found")} n={preview.length} />
            <ol className="findings">
              {preview.map((f) => <FindingItem key={f.id} finding={f} />)}
            </ol>
          </section>
        )}
        {review?.staleBase != null && !running && (
          <p className="review-note is-warning">{t("review.staleNote", { base: review.staleBase })}</p>
        )}
        {!running && rework && (
          <p className="review-note is-warning">{t("review.rework", { agent: review!.reviewer?.name ?? task.reviewer.name })}</p>
        )}
        {!running && review && (
          <LatestRound key={roundKey} review={review} writer={writerName} onDecide={onDecide} picked={picked} onPick={setPicked} />
        )}
        {!running && !review && (choices.length > 0 || offerSelf) && <p className="review-summary">{t("review.pick")}</p>}
        {!running && offerSelf && writer && (
          <div className="menu-list review-self">
            <button
              className="menu-item"
              title={t("review.selfNote")}
              onClick={() => void api.startSelfReview(task.id, writer.id).catch(onError)}
            >
              <AgentIcon kind={writer.kind} size={14} />
              <span className="ellipsis">{t("review.self", { agent: writerName })}</span>
              <span className="meta">{t("review.selfFirst")}</span>
            </button>
          </div>
        )}
        {!running && !review && (
          <>
            <AgentList agents={choices} selected={task.reviewer.kind} reviewing onPick={start} />
            {choices.length === 0 && !offerSelf && <p className="review-note">{t(EMPTY_NOTE[envStatus])}</p>}
          </>
        )}
        <More
          parts={[
            running && task.reviewProgress?.length > 0 && {
              label: t("review.allProgress"),
              body: () => <ReviewLog lines={task.reviewProgress} />,
            },
            !running && !!review && handled(review).length > 0 && {
              label: t("review.handled", { n: handled(review).length }),
              // Nothing else to look at: what became of the findings is the result.
              open: review.findings.every((f) => !f.open),
              body: () => <Findings findings={handled(review)} />,
            },
            !running && !!review && fullReview(t, review),
            earlier.length > 0 && {
              label: t("review.earlier", { n: earlier.length }),
              body: () => earlier.map((r) => <EarlierRound key={r.round + ":" + r.finishedAt} review={r} now={now} />),
            },
          ]}
          key={running ? "more:running" : `more:${roundKey}`}
        />
      </div>
      {/* Shown when empty too: its top line continues the other bottom bars' line. */}
      <div className="review-foot" ref={foot}>
        {running ? (
          <button className="quiet-btn" onClick={() => void api.cancelReview(task.id).catch(onError)}>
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
                    note={agents.length > 1 ? t("review.fixerNote", { agent: writerName }) : undefined}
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
                className={!canSend && (self || anyFixed) ? "btn primary" : "quiet-btn"}
                onClick={() => setPicking((p) => (p === "reviewer" ? null : "reviewer"))}
              >
                {t(anyFixed ? "review.recheck" : self ? "review.start" : "review.rerun")}
              </button>
              {picking === "reviewer" && (
                <FootPicker
                  title={t("newTask.reviewerTitle")}
                  note={review.round >= 2 ? t("review.manyRounds", { n: review.round + 1 }) : undefined}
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

/** Who reviewed, which round and when, on one line. */
function roundLine(t: ReturnType<typeof useT>, review: Review, name: string, now: number): string[] {
  return [
    review.selfReview ? t("review.self", { agent: name }) : name,
    t("review.round", { n: review.round }),
    t("common.ago", { time: elapsed(review.finishedAt, now) }),
  ];
}

/** Findings nothing is left to do about: fixed, or left with your consent. */
const handled = (review: Review) => (review.ok ? review.findings.filter((f) => !f.open) : []);

/** Whether the round shows as the reviewer wrote it: it failed, or has neither numbered findings nor a summary. */
const showsOutput = (review: Review) =>
  !review.ok || (review.findings.length === 0 && (review.verdict !== "pass" || !review.summary));

/** The round as the reviewer wrote it, where only its summary and findings show. */
const fullReview = (t: ReturnType<typeof useT>, review: Review): Part | false =>
  !showsOutput(review) && {
    label: t("review.showFull"),
    body: () => <div className="review-text"><Markdown text={review.output} /></div>,
  };

/** Everything the reviewer did, while it runs; follows the newest line unless the user scrolled up to read. */
function ReviewLog({ lines }: { lines: string[] }) {
  const box = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  useEffect(() => {
    const el = box.current;
    if (el && following.current) el.scrollTop = el.scrollHeight;
  }, [lines]);
  return (
    <div
      ref={box}
      className="review-log"
      onScroll={(e) => {
        const el = e.currentTarget;
        following.current = el.scrollHeight - el.scrollTop - el.clientHeight < 8;
      }}
    >
      {lines.map((line, i) => <div key={i}>{line}</div>)}
    </div>
  );
}

interface Part {
  label: string;
  /** Open to begin with. */
  open?: boolean;
  body(): ReactNode;
}

/** What is there to read besides the findings to act on: names on one quiet line, each opening below it. */
function More({ parts }: { parts: (Part | false)[] }) {
  const [toggled, setToggled] = useState<Record<string, boolean>>({});
  // By place, not by label: a label holds a count, which may change while it is open.
  const shown = parts.flatMap((part, i) => (part ? [{ ...part, id: i, open: toggled[i] ?? !!part.open }] : []));
  if (shown.length === 0) return null;
  return (
    <div className="review-more">
      <div className="review-more-names">
        {shown.map((p) => (
          <button
            key={p.id}
            className="quiet-btn"
            aria-expanded={p.open}
            onClick={() => setToggled((all) => ({ ...all, [p.id]: !p.open }))}
          >
            {p.label}
          </button>
        ))}
      </div>
      {shown.filter((p) => p.open).map((p) => <div key={p.id} className="review-part">{p.body()}</div>)}
    </div>
  );
}

function GroupHead({ label, n, wait, children }: { label: string; n: number; wait?: boolean; children?: ReactNode }) {
  return (
    <div className={`finding-group ${wait ? "is-wait" : ""}`}>
      <span>{label}</span>
      <span className="finding-count">{n}</span>
      <span className="grow" />
      {children}
    </div>
  );
}

function RoundNotes({ review }: { review: Review }) {
  const t = useT();
  return (
    <>
      {review.reason && <p className="review-note">{t("review.reason", { reason: review.reason })}</p>}
      {review.focus && <p className="review-note">{t("review.focus", { focus: review.focus })}</p>}
      {review.overstepped?.map((what) => (
        <p key={what} className="review-note is-warning">{what}</p>
      ))}
    </>
  );
}

/** What the reviewer concluded: as it wrote it when that is all there is, else its summary. */
function Conclusion({ review }: { review: Review }) {
  const t = useT();
  if (showsOutput(review)) {
    return (
      <div className={`review-text ${review.ok ? "" : "is-failed"}`}>
        <Markdown text={review.output} />
      </div>
    );
  }
  return (
    <>
      {review.verdict === "pass" && review.staleBase == null && (
        <div className="review-passed">
          <Check size={14} strokeWidth={2.25} />
          {t("review.metaPass")}
        </div>
      )}
      <p className="review-summary">{review.summary}</p>
    </>
  );
}

/** The latest round: what waits for your decision first, then what can go back to be fixed. */
function LatestRound({
  review,
  writer,
  onDecide,
  picked,
  onPick,
}: {
  review: Review;
  writer: string;
  onDecide(f: Finding, decision: "accepted" | "must_fix"): void;
  picked: Set<number>;
  onPick(ids: Set<number>): void;
}) {
  const t = useT();
  // P2 is optional: folded away until opened, unless one of them goes back by default. Select all opens it, so none is
  // ticked unseen.
  const [optional, setOptional] = useState(() => {
    const picks = defaultPicks(review);
    return review.findings.some((f) => f.severity === "style" && picks.has(f.id));
  });
  const findings = review.ok ? review.findings : [];
  const waiting = findings.filter(awaitingYou);
  const fixing = findings.filter(unanswered);
  const sendable = fixing.filter(toSend);
  const extra = sendable.filter((f) => f.severity === "style");
  const main = fixing.filter((f) => !extra.includes(f));
  const all = sendable.every((f) => picked.has(f.id));
  const selectAll = sendable.length > 1 && (
    <button
      className="quiet-btn"
      onClick={() => {
        onPick(new Set(all ? [] : sendable.map((f) => f.id)));
        if (!all) setOptional(true);
      }}
    >
      {t(all ? "review.deselectAll" : "review.selectAll")}
    </button>
  );
  const item = (f: Finding) => (
    <FindingItem
      key={f.id}
      finding={f}
      picked={toSend(f) ? picked.has(f.id) : undefined}
      onPick={(on) => {
        const next = new Set(picked);
        if (on) next.add(f.id);
        else next.delete(f.id);
        onPick(next);
      }}
    />
  );
  return (
    <section className="review-round">
      <RoundNotes review={review} />
      <Conclusion review={review} />
      {waiting.length > 0 && (
        <>
          <GroupHead label={t("review.toDecide")} n={waiting.length} wait />
          <ol className="findings">
            {waiting.map((f) => <FindingItem key={f.id} finding={f} writer={writer} onDecide={onDecide} />)}
          </ol>
        </>
      )}
      {main.length > 0 && (
        <>
          <GroupHead label={t("review.toFix")} n={main.length}>{selectAll}</GroupHead>
          <ol className="findings">{main.map(item)}</ol>
        </>
      )}
      {extra.length > 0 && (
        <>
          <div className="review-optional">
            <button className="review-toggle" aria-expanded={optional} onClick={() => setOptional(!optional)}>
              {t("review.optionalItems", { n: extra.length })}
              {optional ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
            </button>
            {main.length === 0 && selectAll}
          </div>
          {optional && <ol className="findings">{extra.map(item)}</ol>}
        </>
      )}
    </section>
  );
}

/** Earlier rounds are read-only. */
function EarlierRound({ review, now }: { review: Review; now: number }) {
  const t = useT();
  return (
    <section className="review-round is-earlier">
      <div className="review-line">
        {review.reviewer && <AgentIcon kind={review.reviewer.kind} size={13} />}
        <span className="grow">{roundLine(t, review, review.reviewer?.name ?? "", now).filter(Boolean).join(" · ")}</span>
      </div>
      <RoundNotes review={review} />
      <Conclusion review={review} />
      {review.ok && <Findings findings={review.findings} />}
      <More parts={[fullReview(t, review)]} />
    </section>
  );
}

function Findings({ findings }: { findings: Finding[] }) {
  return <ol className="findings">{findings.map((f) => <FindingItem key={f.id} finding={f} />)}</ol>;
}

function FindingItem({
  finding: f,
  writer,
  onDecide,
  picked,
  onPick,
}: {
  finding: Finding;
  /** Who declined it, where that is for you to decide on. */
  writer?: string;
  onDecide?(f: Finding, decision: "accepted" | "must_fix"): void;
  /** Whether it goes back to be fixed; undefined when it can't. */
  picked?: boolean;
  onPick?(on: boolean): void;
}) {
  const t = useT();
  const pickable = picked !== undefined && onPick;
  return (
    <li className={`finding ${f.open ? "" : "is-settled"}`}>
      {pickable && (
        <input
          type="checkbox"
          className="finding-pick"
          checked={picked}
          title={t("review.pickTitle")}
          aria-label={f.text}
          onChange={(e) => onPick(e.currentTarget.checked)}
        />
      )}
      <div className="finding-body">
        <div className="finding-text">{f.text}</div>
        <div className="finding-meta">
          <span className={`sev-${f.severity}`} title={t(SEVERITY[f.severity])}>{LEVEL[f.severity]}</span>
          {f.location && <code className="ellipsis" title={f.location}>{f.location.split(/[\\/]/).pop()}</code>}
          <span>#{f.id}</span>
        </div>
        {f.reply && (
          <div className="finding-note">
            {writer && !f.reply.fixed && f.reply.note
              ? t("review.declined", { agent: writer, note: f.reply.note })
              : [t(f.reply.fixed ? "review.replyFixed" : "review.replyDeclined"), f.reply.note].filter(Boolean).join(" · ")}
          </div>
        )}
        {f.decision === "accepted" && <div className="finding-note">{t("review.accepted")}</div>}
        {(f.decision === "must_fix" || f.sent) && !f.reply && <div className="finding-note">{t("review.sentBack")}</div>}
        {f.queued && !f.sent && f.decision !== "must_fix" && !f.reply && <div className="finding-note">{t("review.queued")}</div>}
        {onDecide && awaitingYou(f) && (
          <div className="finding-actions">
            <button className="quiet-btn" onClick={() => onDecide(f, "accepted")}>
              {t("review.accept")}
            </button>
            <button className="quiet-btn" onClick={() => onDecide(f, "must_fix")}>
              {t("review.insist")}
            </button>
          </div>
        )}
      </div>
    </li>
  );
}

const LEVEL: Record<Finding["severity"], string> = { critical: "P0", suggestion: "P1", style: "P2" };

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

/** The current one first, the writer last unless it is the current one: it reviews its own work less well. */
function reviewersFirst(agents: AgentOption[], current: string, writer?: string): AgentOption[] {
  const rank = (a: AgentOption) => (a.id === current ? 0 : a.id === writer ? 2 : 1);
  return [...agents].sort((a, b) => rank(a) - rank(b));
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
      {note && agents.length > 0 && <p className="review-note">{note}</p>}
    </Popover>
  );
}
