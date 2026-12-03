import { useCallback, useEffect, useRef, useState } from "react";
import {
  Archive,
  Check,
  ChevronDown,
  ChevronRight,
  CircleSlash,
  Database,
  CircleDot,
  Columns2,
  Ellipsis,
  FileDiff,
  Folder,
  GitBranch,
  GripVertical,
  Maximize2,
  MessagesSquare,
  Minimize2,
  Plus,
  SquareTerminal,
  X,
} from "lucide-react";

import { onTerminalFontSizeChange } from "../lib/terminalFont";
import { errorMessage, useT, type MessageKey } from "../i18n";

import {
  api,
  type Agent,
  type Diff,
  type Finding,
  type Permission,
  type Review,
  type Surface,
  type Task,
} from "../lib/api";
import type { AgentOption } from "../lib/agents";
import { awaitingYou, elapsed, isLive, toSend, writerOf } from "../lib/format";
import * as terminals from "../lib/terminals";
import type { Voice, VoiceTarget } from "../lib/voice";
import { ChangesPanel } from "./ChangesPanel";
import { ChatView } from "./ChatView";
import { ReviewIcon, RunningIcon, StatusIcon } from "./StatusIcon";
import { AgentIcon } from "./AgentIcon";
import { AgentList, Popover } from "./AgentMenu";
import type { ConfirmSpec } from "./Confirm";
import { Markdown } from "./Markdown";
import { PlanCard } from "./PlanCard";
import { BotHistory, useBotStatus, type BotContext } from "./Bot";
import { DuoloMark } from "./DuoloMark";
import { VoiceBar } from "./VoiceBar";
import { isMac, kbd } from "../lib/platform";
import { beginPaneDrag } from "../lib/paneDrag";
import { openDatabaseFor } from "../lib/databaseDialog";
import { requestShell, useShellRequests } from "../lib/shellPanel";
import { PaneDivider } from "./PaneDivider";
import { WallpaperLayer } from "./WallpaperLayer";
import { PermissionMenu, useLaunchSettings } from "./PermissionMenu";

interface Props {
  task: Task;
  voice: Voice;
  /** 聊天模式下，语音文字插到对话的输入框里。 */
  setVoiceTarget(target: VoiceTarget | null): void;
  reviewOpen: boolean;
  /** 这个任务的审阅 Agent 本机装了没有。 */
  /** 可以换成的 Agent。 */
  agents: AgentOption[];
  onReviewOpenChange(open: boolean): void;
  /** 交给另一个 Agent：审阅、接力或分出新任务。 */
  onHandoff(): void;
  /** 没并排时：在旁边再开一个任务（⌘\\）。 */
  onSplit?(): void;
  /** 并排时：这一格的放大和关闭。 */
  pane?: { zoomed: boolean; onZoom(): void; onClose(): void };
  /** 三格以上并排，格子窄：顶栏只留要紧的。 */
  compact?: boolean;
  onConfirm(spec: ConfirmSpec): void;
  onClose(): void;
  onError(err: unknown): void;
  /** 这是 Duolo Bot：它拆出来的方案、你的任务，和打开它建的任务。 */
  bot?: BotContext;
}

/** 任务页：顶部一行任务信息和审阅入口，下面就是写代码的 Agent 自己的命令行。 */
export function TaskView(props: Props) {
  const { task, voice, reviewOpen, agents, onReviewOpenChange, onClose, onError } = props;
  const t = useT();
  const agent = writerOf(task) ?? task.agents[0];
  const chat = agent.surface === "chat";
  const ref = { task: task.id, agent: agent.id };
  const diff = useDiff(task.id);
  const [menu, setMenu] = useState(false);
  // 右边的"改动"面板：开没开、占任务页多宽（比例）。
  const [changesOpen, setChangesOpen] = useState(false);
  const [changesWidth, setChangesWidth] = useState(0.55);
  // 下方的终端面板：开着的话占多高（比例）、选的是哪个终端。有终端在跑时默认打开；
  // 新任务的初始化命令还没运行时也打开，终端一挂上就运行，看得到进度和报错。
  const shells = task.agents.filter((a) => a.role === "shell");
  const [shellOpen, setShellOpen] = useState(() =>
    shells.some((s) => isLive(s.status) || (s.setupPending && s.status === "not_started")),
  );
  const [shellHeight, setShellHeight] = useState(0.4);
  const [shellPicked, setShellPicked] = useState<number | null>(null);
  const newShell = () => {
    setShellOpen(true);
    api.openShell(task.id).then(setShellPicked, onError);
  };
  useShellRequests(task.id, (what) => {
    if (typeof what === "object") {
      setShellOpen(true);
      setShellPicked(what.show);
    } else if (what === "new" || (what === "toggle" && !shellOpen && shells.length === 0)) newShell();
    else setShellOpen((o) => !o);
  });
  const focusTerminal = () => {
    if (!chat) terminals.terminalFor(ref).term.focus();
  };

  /** 叫 `reviewer`（不给就是上次叫的那个）来审阅。 */
  const startReview = (reviewer?: string) => {
    onReviewOpenChange(true);
    api.startReview(task.id, reviewer).catch(onError);
  };
  /** 把审阅交回写代码的 Agent：有逐条问题时只交还要它处理的，并告诉它怎么逐条回应。 */
  const sendReview = () => {
    const review = task.review;
    if (!review) return;
    const agent = review.reviewer?.name ?? task.reviewer.name;
    const todo = review.findings.filter(toSend);
    const text =
      todo.length > 0
        ? `${t("review.handoffItems", { agent })}\n\n${todo.map(findingLine).join("\n")}`
        : `${t("review.handoff", { agent })}\n\n${review.output}`;
    api.sendText(ref, text, true).catch(onError);
    onReviewOpenChange(false);
    focusTerminal();
  };
  /** 它说不改的那条，你的决定；还是要改时交回给它。 */
  const decide = (f: Finding, decision: "accepted" | "must_fix") => {
    api
      .decideFinding(task.id, f.id, decision)
      .then(() => {
        if (decision === "must_fix") return api.sendText(ref, t("review.mustFix", { id: f.id, text: f.text }), true);
      })
      .catch(onError);
  };

  return (
    <div className="task">
      <header className={`topbar ${props.compact ? "is-compact" : ""}`} data-tauri-drag-region>
        {props.pane && (
          <span
            className="pane-grip"
            title={t("pane.move")}
            onPointerDown={(e) => beginPaneDrag(e, task.id, task.untitled ? t("task.untitled") : task.title)}
          >
            <GripVertical size={14} strokeWidth={1.75} />
          </span>
        )}
        <button className="agent-switch" title={t("task.writer", { agent: agent.name })} onClick={props.onHandoff}>
          <AgentIcon kind={agent.kind} />
          {!props.compact && <span>{agent.name}</span>}
          <ChevronDown size={12} strokeWidth={1.75} className="dim" />
        </button>
        {props.bot ? (
          <span className="topbar-title bot-title ellipsis" data-tauri-drag-region>
            <DuoloMark size={18} />
            {t("bot.name")}
          </span>
        ) : (
          <span
            className={`topbar-title ellipsis ${task.untitled ? "untitled" : ""}`}
            title={props.compact ? `${task.prompt}\n${task.branch}` : task.prompt}
            data-tauri-drag-region
          >
            {task.untitled ? t("task.untitled") : task.title}
          </span>
        )}
        <StatusIcon status={agent.status} />
        {props.bot ? (
          <BotMeta bot={props.bot} />
        ) : task.inPlace ? (
          // 没有用 git：没有分支，也算不出改了多少。
          <span className="topbar-meta" data-tauri-drag-region title={task.worktree}>
            <Folder size={12} strokeWidth={1.75} />
            {t("task.inFolder")}
          </span>
        ) : (
          <span className="topbar-meta" data-tauri-drag-region title={t("task.basedOn", { base: task.base })}>
            <GitBranch size={12} strokeWidth={1.75} />
            {task.repo && `${task.repo} · `}
            {task.branch}
            {diff && diff.files > 0 && (
              <>
                {"  "}
                <span className="ins">+{diff.insertions}</span> <span className="del">−{diff.deletions}</span>
              </>
            )}
          </span>
        )}
        {task.issue && (
          <button
            className="topbar-issue"
            title={t("issue.openInBrowser", { number: task.issue.number, title: task.issue.title })}
            onClick={() => void api.openUrl(task.issue!.url).catch(onError)}
          >
            <CircleDot size={12} strokeWidth={1.75} className="issue-open" />#{task.issue.number}
          </button>
        )}
        <span className="grow" data-tauri-drag-region />
        {props.bot && <BotHistory bot={props.bot} onJump={jumpToPlan} />}
        {props.bot && (
          <button
            className="btn small"
            title={t("bot.archiveTitle")}
            onClick={() => void api.execute({ type: "send_message", task: task.id, text: t("bot.askArchive") }).catch(onError)}
          >
            <Archive size={13} strokeWidth={1.75} />
            {!props.compact && t("bot.archive")}
          </button>
        )}
        {task.databases > 0 && (
          <button
            className="icon-btn topbar-db"
            title={t("db.topbar", { count: task.databases })}
            onClick={() => openDatabaseFor(task.id)}
          >
            <Database size={15} strokeWidth={1.75} />
          </button>
        )}
        {agent.surface === "terminal" && agent.role === "writer" && agent.kind !== "shell" && (
          <TerminalPermission task={task} agent={agent} onConfirm={props.onConfirm} onError={onError} />
        )}
        {agent.chat && <SurfaceSwitch task={task} agent={agent} onConfirm={props.onConfirm} onError={onError} />}
        {/* 审阅和看改动都要用 git：直接在项目文件夹里运行的任务没有。 */}
        {!task.inPlace && (
          <>
            <ReviewButton
              task={task}
              others={agents.filter((a) => a.installed && a.id !== agent?.kind)}
              open={reviewOpen}
              onHandoff={props.onHandoff}
              onToggle={() => onReviewOpenChange(!reviewOpen)}
            />
            <button
              className={`icon-btn ${changesOpen ? "is-on" : ""}`}
              title={t("changes.toggle")}
              onClick={() => setChangesOpen((o) => !o)}
            >
              <FileDiff size={15} strokeWidth={1.75} />
            </button>
          </>
        )}
        {props.onSplit && (
          <button className="icon-btn" title={`${t("task.split")} (${kbd("⌘\\")})`} onClick={props.onSplit}>
            <Columns2 size={15} strokeWidth={1.75} />
          </button>
        )}
        <button
          className={`icon-btn ${shellOpen ? "is-on" : ""}`}
          title={`${t("shell.toggle")} (${kbd("⌃`")})`}
          onClick={() => requestShell(task.id, "toggle")}
        >
          <SquareTerminal size={15} strokeWidth={1.75} />
        </button>
        {props.pane && (
          <button
            className="icon-btn"
            title={`${t(props.pane.zoomed ? "pane.unzoom" : "pane.zoom")} (${kbd("⌘⇧↵")})`}
            onClick={props.pane.onZoom}
          >
            {props.pane.zoomed ? <Minimize2 size={14} strokeWidth={1.75} /> : <Maximize2 size={14} strokeWidth={1.75} />}
          </button>
        )}
        {props.pane && (
          <button className="icon-btn" title={t("task.unsplit")} onClick={props.pane.onClose}>
            <X size={15} strokeWidth={1.75} />
          </button>
        )}
        <div className="more" onMouseDown={(e) => e.stopPropagation()}>
          <button className="icon-btn" title={t("common.more")} onClick={() => setMenu((m) => !m)}>
            <Ellipsis size={15} strokeWidth={1.75} />
          </button>
          {menu && (
            <MoreMenu
              onDismiss={() => setMenu(false)}
              items={[
                { label: t(isMac ? "task.reveal" : "task.openFolder"), kbd: "⌘⇧F", run: () => void api.reveal(task.worktree) },
                { label: t("shell.openHere"), kbd: "⌃`", run: () => requestShell(task.id, "new") },
                { label: t("task.openTerminal"), run: () => void api.openTerminal(task.worktree) },
                { label: t("task.copyPath"), run: () => void navigator.clipboard.writeText(task.worktree) },
                { sep: true },
                ...(props.pane ? [{ label: t("task.unsplit"), run: props.pane.onClose }] : []),
                { label: t("task.close"), kbd: "⌘⇧W", run: onClose, danger: true },
              ]}
            />
          )}
        </div>
      </header>

      <div className="task-body">
        <div className="task-main">
          <div className="task-top" style={{ flex: `${shellOpen ? 1 - shellHeight : 1} 1 0` }}>
          {chat ? (
            <ChatView
              key={`${task.id}:${agent.id}`}
              task={task}
              agent={agent}
              voice={voice}
              setVoiceTarget={props.setVoiceTarget}
              bot={props.bot}
              onError={onError}
            />
          ) : (
            <>
              {/* 调度 bot 在终端里运行时，等批准的方案放在终端上面。 */}
              {props.bot && props.bot.plans.some((p) => p.status === "proposed") && (
                <div className="plan-strip">
                  {props.bot.plans
                    .filter((p) => p.status === "proposed")
                    .map((plan) => (
                      <PlanCard
                        key={plan.id}
                        plan={plan}
                        tasks={props.bot!.tasks}
                        onOpenTask={props.bot!.onOpenTask}
                        onRevise={focusTerminal}
                        onSay={(text) => void api.execute({ type: "send_message", task: task.id, text }).catch(onError)}
                        onError={onError}
                      />
                    ))}
                </div>
              )}
              <AgentTerminal key={`${task.id}:${agent.id}`} task={task} agent={agent} onError={onError} />
              <VoiceBar agent={ref} voice={voice} />
            </>
          )}
          </div>
          {shellOpen && (
            <>
              <PaneDivider
                vertical={false}
                onDrag={(d) => setShellHeight((h) => Math.min(0.85, Math.max(0.15, h - d)))}
                onEven={() => setShellHeight(0.5)}
              />
              <ShellPanel
                task={task}
                shells={shells}
                picked={shellPicked}
                height={shellHeight}
                onPick={setShellPicked}
                onNew={newShell}
                onHide={() => setShellOpen(false)}
                onError={onError}
              />
            </>
          )}
        </div>
        {changesOpen && !task.inPlace && (
          <>
            <PaneDivider
              vertical
              onDrag={(d) => setChangesWidth((w) => Math.min(0.85, Math.max(0.25, w - d)))}
              onEven={() => setChangesWidth(0.5)}
            />
            <ChangesPanel
              task={task}
              stamp={diff ? `${diff.files}:${diff.insertions}:${diff.deletions}` : ""}
              width={`${changesWidth * 100}%`}
              onClose={() => {
                setChangesOpen(false);
                focusTerminal();
              }}
              onCloseTask={onClose}
              onSent={focusTerminal}
              onError={onError}
            />
          </>
        )}
        {reviewOpen && (
          <ReviewPanel
            task={task}
            agents={agents}
            onRerun={startReview}
            onCancel={() => void api.cancelReview(task.id)}
            onSend={sendReview}
            onDecide={decide}
            onClose={() => {
              onReviewOpenChange(false);
              focusTerminal();
            }}
          />
        )}
      </div>
    </div>
  );
}

/**
 * 在终端里运行时换权限：启动参数里带的，要重新启动才生效。它在运行时问要不要现在重新启动（接着同一次会话），
 * 不重新启动就下次启动时生效。聊天模式下的在输入框旁边，马上生效。
 */
function TerminalPermission({
  task,
  agent,
  onConfirm,
  onError,
}: {
  task: Task;
  agent: Agent;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const settings = useLaunchSettings();
  if (!settings) return null;
  const pick = async (permission: Permission | null) => {
    try {
      await api.setTaskPermission(task.id, permission);
    } catch (err) {
      return onError(err);
    }
    if (!isLive(agent.status)) return;
    onConfirm({
      title: t("permission.restartTitle", { agent: agent.name }),
      body: t("permission.restartBody", { agent: agent.name }),
      action: t("permission.restart"),
      run: () => api.setTaskPermission(task.id, permission, true),
    });
  };
  return (
    <PermissionMenu agent={agent.kind} surface="terminal" chosen={task.permission} settings={settings} onPick={(p) => void pick(p)} />
  );
}

/** 终端 / 聊天：同一个会话换个方式继续，Agent 会重新启动。 */
/** 在终端和聊天之间切换：换个方式重新启动，接着同一个会话。它正在干活时先确认（这一轮会被打断）。 */
function SurfaceSwitch({
  task,
  agent,
  onConfirm,
  onError,
}: {
  task: Task;
  agent: Agent;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const pick = (surface: Surface) => {
    if (surface === agent.surface) return;
    const busy = agent.status === "running" || agent.status === "needs_input";
    if (!busy) return void api.setSurface(task.id, surface).catch(onError);
    onConfirm({
      title: t(surface === "chat" ? "task.surfaceChatTitle" : "task.surfaceTerminalTitle"),
      body: t("task.surfaceBusyBody", { agent: agent.name }),
      action: t("task.switchWriterAction"),
      run: async () => {
        await api.setSurface(task.id, surface);
      },
    });
  };
  return (
    <div className="segmented" role="group">
      <button
        className={`icon-btn ${agent.surface === "terminal" ? "is-on" : ""}`}
        title={t("task.surfaceTerminal", { agent: agent.name })}
        onClick={() => pick("terminal")}
      >
        <SquareTerminal size={14} strokeWidth={1.75} />
      </button>
      <button
        className={`icon-btn ${agent.surface === "chat" ? "is-on" : ""}`}
        title={t("task.surfaceChat", { agent: agent.name })}
        onClick={() => pick("chat")}
      >
        <MessagesSquare size={14} strokeWidth={1.75} />
      </button>
    </div>
  );
}

/**
 * 顶部的「交给…」入口：平时点开交给另一个 Agent（审阅、接力或分出新任务）；审阅中显示用时，有结论时显示摘要，
 * 点了开关审阅面板。
 */
function ReviewButton({
  task,
  others,
  open,
  onHandoff,
  onToggle,
}: {
  task: Task;
  /** 可以交给的别的 Agent（装了的，不含现在写代码的）。 */
  others: AgentOption[];
  open: boolean;
  onHandoff(): void;
  onToggle(): void;
}) {
  const t = useT();
  const now = useNow(task.reviewingSince != null);
  if (task.reviewingSince != null) {
    return (
      <button className={`review-btn is-running ${open ? "is-open" : ""}`} onClick={onToggle} title={t("review.runningTitle", { agent: task.reviewer.name })}>
        <RunningIcon reviewing label={t("state.reviewing")} />
        {t("review.running", { time: elapsed(task.reviewingSince, now) })}
      </button>
    );
  }
  if (task.review) {
    return (
      <button
        className={`review-btn has-result ${task.review.ok ? "" : "is-failed"} ${open ? "is-open" : ""}`}
        onClick={onToggle}
        title={t("review.resultTitle")}
      >
        <ReviewIcon review={task.review} />
        <span className="ellipsis">{task.review.ok ? task.review.summary : t("review.failed")}</span>
      </button>
    );
  }
  // 别的 Agent 的图标叠在一起，审阅的排最前面，一看就知道是交给它们；没有别的装了的时候还是写字。
  const title = t("handoff.buttonTitle", { agent: task.reviewer.name });
  const first = (a: AgentOption) => Number(a.id === task.reviewer.kind);
  const shown = [...others].sort((a, b) => first(b) - first(a)).slice(0, 3);
  return (
    <button className={`review-btn ${shown.length ? "handoff-stack" : ""}`} onClick={onHandoff} title={title} aria-label={title}>
      {shown.length
        ? shown.map((a) => (
            <span key={a.id} className="handoff-avatar">
              <AgentIcon kind={a.id} size={12} />
            </span>
          ))
        : t("handoff.button")}
    </button>
  );
}

function ReviewPanel({
  task,
  agents,
  onRerun,
  onCancel,
  onSend,
  onDecide,
  onClose,
}: {
  task: Task;
  agents: AgentOption[];
  onRerun(reviewer: string): void;
  onCancel(): void;
  onSend(): void;
  onDecide(f: Finding, decision: "accepted" | "must_fix"): void;
  onClose(): void;
}) {
  const t = useT();
  const writerName = writerOf(task)?.name ?? "";
  const running = task.reviewingSince != null;
  const now = useNow(running);
  const [picking, setPicking] = useState(false);
  const [showEarlier, setShowEarlier] = useState(false);
  const review = task.review;
  const todo = review?.findings.filter(toSend).length ?? 0;
  // 没有逐条问题（结论没照格式写）时整段交回；都处理了就不用再交。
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
      <div className="review-foot">
        {running ? (
          <button className="btn" onClick={onCancel}>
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
                  onPick={(id) => {
                    setPicking(false);
                    onRerun(id);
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

/** 一轮审阅：第几轮、谁审的、为什么审，逐条问题和回应；没照格式写的只显示整段结论。
 *  `onDecide` 只给最近一轮：之前的只能看。 */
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

/** 交给写代码的 Agent 的一条问题，和审阅者写的格式一样。 */
function findingLine(f: Finding): string {
  return `${f.id}. [${f.severity}] ${f.location ? `${f.location} — ` : ""}${f.text}`;
}

/** 选谁来审：能审阅的 Agent，上次叫的排在最前并打勾。 */
function ReviewerPicker({
  task,
  agents,
  onPick,
  onClose,
}: {
  task: Task;
  agents: AgentOption[];
  onPick(id: string): void;
  onClose(): void;
}) {
  const t = useT();
  const reviewers = agents.filter((a) => a.reviews);
  const ordered = [...reviewers.filter((a) => a.id === task.reviewer.kind), ...reviewers.filter((a) => a.id !== task.reviewer.kind)];
  return (
    <Popover onClose={onClose}>
      <AgentList title={t("newTask.reviewerTitle")} agents={ordered} selected={task.reviewer.kind} onPick={onPick} />
    </Popover>
  );
}

/**
 * 任务下方的终端面板：一排标签（每个是任务里另开的一个终端），下面是选中的那个。
 * 关掉最后一个就收起面板。终端在任务的工作目录里，用的是用户自己的 shell。
 */
function ShellPanel({
  task,
  shells,
  picked,
  height,
  onPick,
  onNew,
  onHide,
  onError,
}: {
  task: Task;
  shells: Agent[];
  picked: number | null;
  height: number;
  onPick(agent: number): void;
  onNew(): void;
  onHide(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const current = shells.find((s) => s.id === picked) ?? shells[shells.length - 1];
  const close = (shell: Agent) => {
    if (shells.length === 1) onHide();
    api.closeShell(task.id, shell.id).catch(onError);
  };
  return (
    <div className="shell-panel" style={{ flex: `${height} 1 0` }}>
      <div className="shell-tabs" role="tablist">
        {shells.map((shell, i) => (
          <div
            key={shell.id}
            role="tab"
            tabIndex={0}
            aria-selected={shell === current}
            className={`shell-tab ${shell === current ? "is-on" : ""}`}
            onClick={() => onPick(shell.id)}
            onKeyDown={(e) => e.key === "Enter" && onPick(shell.id)}
          >
            <StatusIcon status={shell.status} size={12} />
            <span>{shell.setup ? t("shell.setupTab") : t("shell.tab", { n: i + 1 })}</span>
            <button
              className="icon-btn shell-close"
              title={t("shell.close")}
              onClick={(e) => {
                e.stopPropagation();
                close(shell);
              }}
            >
              <X size={12} strokeWidth={1.75} />
            </button>
          </div>
        ))}
        <button className="icon-btn" title={t("shell.new")} onClick={onNew}>
          <Plus size={14} strokeWidth={1.75} />
        </button>
        <span className="grow" />
        <button className="icon-btn" title={t("shell.hide")} onClick={onHide}>
          <ChevronDown size={14} strokeWidth={1.75} />
        </button>
      </div>
      {current ? (
        <AgentTerminal key={`${task.id}:${current.id}`} task={task} agent={current} onError={onError} />
      ) : (
        <div className="shell-empty">
          <button className="btn" onClick={onNew}>
            {t("shell.new")}
          </button>
        </div>
      )}
    </div>
  );
}

/** Agent 的 CLI。没有运行时自动启动（第一次带需求，之后接着上次的会话）。 */
/** 终端大小停止变化多久后才调整（和 Orca 一样）。 */
const RESIZE_SETTLE_MS = 150;

function AgentTerminal({ task, agent, onError }: { task: Task; agent: Agent; onError(err: unknown): void }) {
  const t = useT();
  const host = useRef<HTMLDivElement>(null);
  const ref = { task: task.id, agent: agent.id };
  const [starting, setStarting] = useState(false);
  // 启动没成功的原因：留在原处，等用户处理好了点重试（不然一直显示"正在启动"）。
  const [failure, setFailure] = useState<string | null>(null);
  const live = isLive(agent.status);
  const ended = agent.status === "exited" || agent.status === "failed";

  // 挂上常驻的 xterm，并跟随窗口大小调整。
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const unmount = terminals.mount(ref, el);
    let last = "";
    const resize = () => {
      const size = terminals.fit(ref);
      if (!size) return;
      const key = `${size.rows}x${size.cols}`;
      if (key !== last) {
        last = key;
        void api.resize(ref, size.rows, size.cols);
      }
    };
    resize();
    terminals.terminalFor(ref).term.focus();
    // 大小连着变（拖分隔线、开关侧栏）时等停下来再调：每调一次 Agent 都要重画一遍，宽度来回变时回滚区里会留下错位的旧画面。
    let timer = 0;
    const observer = new ResizeObserver(() => {
      window.clearTimeout(timer);
      timer = window.setTimeout(resize, RESIZE_SETTLE_MS);
    });
    observer.observe(el);
    // 改了终端字号：格子数变了。
    const offFontSize = onTerminalFontSizeChange(() => requestAnimationFrame(resize));
    return () => {
      window.clearTimeout(timer);
      observer.disconnect();
      offFontSize();
      unmount();
    };
  }, [task.id, agent.id]);

  const start = useCallback(async () => {
    setStarting(true);
    setFailure(null);
    try {
      await api.startAgent(ref);
      terminals.terminalFor(ref).term.focus();
    } catch (err) {
      setFailure(errorMessage(t, err));
    } finally {
      setStarting(false);
    }
  }, [task.id, agent.id, t]);

  // 别处启动了它（或者已经跑起来了），之前的失败就不算了。
  useEffect(() => {
    if (agent.status !== "not_started") setFailure(null);
  }, [agent.status]);

  // 没有进程就启动；有进程就订阅它的输出（进程换了会重新订阅）。
  useEffect(() => {
    if (agent.session != null) {
      terminals.attach(ref, agent.session).catch(onError);
    } else if (agent.status === "not_started" && !starting && !failure) {
      void start();
    }
  }, [agent.session, agent.status, task.id, agent.id]);

  return (
    <div className="terminal-wrap">
      <WallpaperLayer region="terminal" />
      <div ref={host} className="terminal" />
      {(starting || agent.status === "not_started") && !live && !failure && (
        <div className="terminal-note">{t("task.starting", { agent: agent.name })}</div>
      )}
      {failure && !live && !starting && (
        <div className="terminal-ended">
          <span>{failure}</span>
          <button className="btn primary" onClick={() => void start()}>
            {t("task.retryStart")}
          </button>
        </div>
      )}
      {ended && (
        <div className="terminal-ended">
          <span>
            {agent.kind === "shell"
              ? t(agent.status === "failed" ? "shell.failed" : "shell.exited")
              : t(agent.status === "failed" ? "task.agentFailed" : "task.agentExited", { agent: agent.name })}
          </span>
          <button className="btn primary" onClick={() => void start()} disabled={starting}>
            {t(agent.kind === "shell" ? "shell.reopen" : "task.resume")}
          </button>
          {/* Agent 退出了，可能是想在这个文件夹里自己跑点命令：就地开终端，之后还能回到 Agent 的会话。 */}
          {agent.kind !== "shell" && (
            <button className="btn" onClick={() => requestShell(task.id, "new")}>
              {t("shell.openHere")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

type MenuItem = { label: string; kbd?: string; run(): void; danger?: boolean } | { sep: true };

function MoreMenu({ items, onDismiss }: { items: MenuItem[]; onDismiss(): void }) {
  useEffect(() => {
    window.addEventListener("mousedown", onDismiss);
    return () => window.removeEventListener("mousedown", onDismiss);
  }, [onDismiss]);
  return (
    <div className="menu more-menu">
      {items.map((item, i) =>
        "sep" in item ? (
          <div key={i} className="menu-sep" />
        ) : (
          <button
            key={i}
            className={`menu-item ${item.danger ? "danger" : ""}`}
            onClick={() => {
              onDismiss();
              item.run();
            }}
          >
            <span className="grow">{item.label}</span>
            {item.kbd && <kbd>{kbd(item.kbd)}</kbd>}
          </button>
        ),
      )}
    </div>
  );
}

/** `active` 时每秒刷新一次的当前时间（秒）。 */
function useNow(active: boolean) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    if (!active) return;
    setNow(Date.now() / 1000);
    const id = window.setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => window.clearInterval(id);
  }, [active]);
  return now;
}

/** 每 3 秒刷新一次改动统计。 */
function useDiff(task: number) {
  const [diff, setDiff] = useState<Diff | null>(null);
  useEffect(() => {
    let alive = true;
    const load = () => api.diffStat(task).then((d) => alive && setDiff(d), () => {});
    void load();
    const id = window.setInterval(load, 3000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [task]);
  return diff;
}

/** Duolo Bot 的副标题：等你拍板的、在跑的，或者管着几个项目。 */
function BotMeta({ bot }: { bot: BotContext }) {
  const status = useBotStatus(bot);
  return (
    <span className="topbar-meta ellipsis" data-tauri-drag-region>
      {status}
    </span>
  );
}

/** 需求记录里点了一份方案：滚到对话里那张卡，闪一下。 */
function jumpToPlan(id: number) {
  const card = document.getElementById(`plan-${id}`);
  if (!card) return;
  card.scrollIntoView({ behavior: "smooth", block: "center" });
  card.classList.remove("is-flash");
  void card.offsetWidth;
  card.classList.add("is-flash");
}
