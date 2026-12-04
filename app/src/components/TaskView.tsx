import { useViewPlugin } from "../lib/bundledPlugins";
import { useEffect, useState } from "react";
import { ChevronDown, CircleDot, Folder, GitBranch, GripVertical } from "lucide-react";

import { useT } from "../i18n";

import {
  api,
  type Diff,
  type Task,
} from "../lib/api";
import type { AgentOption } from "../lib/agents";
import { writerOf } from "../lib/format";
import * as terminals from "../lib/terminals";
import type { Voice, VoiceTarget } from "../lib/voice";
import { ChangesPanel, ReviewPanel, ShellPanel, useShellPanel } from "../plugins/views";
import { ChatView } from "./ChatView";
import { StatusIcon } from "./StatusIcon";
import { AgentIcon } from "./AgentIcon";
import type { ConfirmSpec } from "./Confirm";
import { PlanCard } from "./PlanCard";
import { useBotStatus, type BotContext } from "./Bot";
import { DuoloMark } from "./DuoloMark";
import { VoiceBar } from "./VoiceBar";
import { beginPaneDrag } from "../lib/paneDrag";
import { panelContext } from "../lib/pluginContext";
import { openViewFor } from "../lib/viewRequests";
import { requestShell } from "../lib/shellPanel";
import { PluginTaskPanel } from "./PluginTaskPanel";
import { PaneDivider } from "./PaneDivider";
import { TaskToolbar } from "./TaskToolbar";
import { AgentTerminal } from "./AgentTerminal";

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
  // The plugins drawing the views beside the agent; a view whose plugin is off is not shown.
  const changesPlugin = useViewPlugin("changes");
  const reviewPlugin = useViewPlugin("review");
  const terminalPlugin = useViewPlugin("terminal");
  const [changesOpen, setChangesOpen] = useState(false);
  useEffect(() => {
    if (!changesPlugin) setChangesOpen(false);
  }, [changesPlugin]);
  const [changesWidth, setChangesWidth] = useState(0.55);
  const { shells, shellOpen, setShellOpen, shellHeight, setShellHeight, shellPicked, setShellPicked, newShell } =
    useShellPanel(terminalPlugin ? panelContext(terminalPlugin) : null, task, onError);
  const focusTerminal = () => {
    if (!chat) terminals.terminalFor(ref).term.focus();
  };

  return (
    <div className="task">
      <header className={`topbar ${props.compact ? "is-compact" : ""}`} data-part="toolbar" data-tauri-drag-region>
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
        <TaskToolbar
          task={task}
          agent={agent}
          agents={agents}
          reviewOpen={reviewOpen}
          onReviewToggle={() => onReviewOpenChange(!reviewOpen)}
          onHandoff={props.onHandoff}
          changesOpen={changesOpen}
          onChangesToggle={() => setChangesOpen((o) => !o)}
          shellOpen={shellOpen}
          onSplit={props.onSplit}
          pane={props.pane}
          compact={props.compact}
          bot={props.bot}
          onConfirm={props.onConfirm}
          onClose={onClose}
          onError={onError}
        />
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
              {voice.enabled && <VoiceBar agent={ref} voice={voice} />}
            </>
          )}
          </div>
          {shellOpen && terminalPlugin && (
            <>
              <PaneDivider
                vertical={false}
                onDrag={(d) => setShellHeight((h) => Math.min(0.85, Math.max(0.15, h - d)))}
                onEven={() => setShellHeight(0.5)}
              />
              <ShellPanel
                ctx={panelContext(terminalPlugin)}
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
        <PluginTaskPanel key={task.id} task={task.id} onNative={(view) => {
          switch (view) {
            case "terminal": requestShell(task.id, "toggle"); break;
            case "changes": if (!task.inPlace) setChangesOpen((open) => !open); break;
            case "review": if (!task.inPlace) onReviewOpenChange(!reviewOpen); break;
            default: openViewFor(view, task.id);
          }
        }} />
        {changesPlugin && changesOpen && !task.inPlace && (
          <>
            <PaneDivider
              vertical
              onDrag={(d) => setChangesWidth((w) => Math.min(0.85, Math.max(0.25, w - d)))}
              onEven={() => setChangesWidth(0.5)}
            />
            <ChangesPanel
              ctx={panelContext(changesPlugin)}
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
        {reviewOpen && reviewPlugin && (
          <ReviewPanel
            ctx={panelContext(reviewPlugin)}
            task={task}
            agents={agents}
            onError={onError}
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
