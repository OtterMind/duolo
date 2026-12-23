import { useEffect, useRef, useState } from "react";
import { Folder, GitBranch, GripVertical } from "lucide-react";

import { useT } from "../i18n";

import { api, type Task } from "../lib/api";
import { bindDocuments, type DocumentChoice } from "../lib/documentLinks";
import { useDiff } from "../lib/useDiff";
import type { AgentOption, EnvStatus } from "../lib/agents";
import { writerOf } from "../lib/format";
import * as terminals from "../lib/terminals";
import type { Voice, VoiceTarget } from "../lib/voice";
import { ContextMenu } from "./ContextMenu";
import { ChangesPanel } from "./ChangesPanel";
import { ReviewPanel } from "./ReviewPanel";
import { ShellPanel, useShellPanel } from "./ShellPanel";
import { TaskContext, useTaskContext } from "./TaskContext";
import { TaskFooter } from "./TaskFooter";
import { ChatView } from "./ChatView";
import { StatusIcon } from "./StatusIcon";
import { AgentIcon } from "./AgentIcon";
import type { ConfirmSpec } from "./Confirm";
import { useBotStatus, type BotContext } from "./Bot";
import { BotPanel } from "./BotPanel";
import { noticeNew, showBotPanel, useBotPanel } from "../lib/botPanel";
import { pendingItems } from "../lib/pending";
import { DuoloMark } from "./DuoloMark";
import { VoiceBar } from "./VoiceBar";
import { beginPaneDrag } from "../lib/paneDrag";
import { openViewFor } from "../lib/viewRequests";
import { PluginTaskPanel } from "./PluginTaskPanel";
import { PaneDivider } from "./PaneDivider";
import { IssueActions } from "../plugins/views";
import { panelContext } from "../lib/pluginContext";
import { useNativePlugin } from "../lib/bundledPlugins";
import { TaskToolbar } from "./TaskToolbar";
import { AgentTerminal } from "./AgentTerminal";
import { AccountNoteBar } from "./AccountNoteBar";
import { ModelNoteBar } from "./ModelNoteBar";
import { QueuedMessagesBar } from "./QueuedMessagesBar";
import { PhoneWatchingBar } from "./PhoneWatchingBar";
import { FreshSessionBar } from "./FreshSessionBar";

interface Props {
  project: string;
  task: Task;
  voice: Voice;
  /** 聊天模式下，语音文字插到对话的输入框里。 */
  setVoiceTarget(target: VoiceTarget | null): void;
  reviewOpen: boolean;
  /** 可以换成的 Agent。 */
  agents: AgentOption[];
  /** Whether `agents` is the environment check's answer yet. */
  envStatus: EnvStatus;
  onReviewOpenChange(open: boolean): void;
  /** Change writers here or continue in a new task. */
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

/** Below this width the agent, the changes and the review don't each get a comfortable width side by side (360 + 320 + 380). */
const BOTH_PANELS_MIN = 1060;

/** 任务页：顶部一行任务信息和审阅入口，下面就是写代码的 Agent 自己的命令行。 */
export function TaskView(props: Props) {
  const writer = writerOf(props.task) ?? props.task.agents[0];
  return <TaskContext key={writer.id} task={props.task}><TaskBody {...props} /></TaskContext>;
}

function TaskBody(props: Props) {
  const { active, setActive } = useTaskContext();
  const { task, voice, reviewOpen, agents, onReviewOpenChange, onClose, onError } = props;
  const t = useT();
  const issuesPlugin = useNativePlugin("task_sources", "github_issues");
  const agent = writerOf(task) ?? task.agents[0];
  const chat = agent.surface === "chat";
  // Remote hosts do not provide the tool session required to resolve references.
  const localAgent = !task.host && !props.bot && agent.kind !== "shell";
  const ref = { task: task.id, agent: agent.id };
  const diff = useDiff(task.inPlace ? null : task.id);
  const [changesOpen, setChangesOpen] = useState(false);
  const [changesWidth, setChangesWidth] = useState(0.55);
  // In a narrow window opening one side panel closes the other, so the agent never gets squeezed out of sight.
  const body = useRef<HTMLDivElement>(null);
  const [choice, setChoice] = useState<DocumentChoice | null>(null);
  useEffect(() => {
    if (body.current) return bindDocuments(body.current, { worktree: task.worktree, host: task.host }, onError, setChoice);
  }, [task.worktree, task.host, onError]);
  const narrow = () => (body.current?.clientWidth ?? Infinity) < BOTH_PANELS_MIN;
  useEffect(() => {
    if (reviewOpen && changesOpen && narrow()) setChangesOpen(false);
  }, [reviewOpen]);
  useEffect(() => {
    if (changesOpen && reviewOpen && narrow()) onReviewOpenChange(false);
  }, [changesOpen]);
  useEffect(() => {
    if (active && narrow()) {
      setChangesOpen(false);
      if (reviewOpen) onReviewOpenChange(false);
    }
  }, [active]);
  useEffect(() => {
    if ((changesOpen || reviewOpen) && narrow()) setActive(null);
  }, [changesOpen, reviewOpen]);
  const { shells, shellOpen, setShellOpen, shellHeight, setShellHeight, shellPicked, setShellPicked, newShell } =
    useShellPanel(task, onError);
  const focusTerminal = () => {
    if (!chat) terminals.terminalFor(ref)?.term.focus();
  };
  const panel = useBotPanel();
  // Something new waits for you: the bot's panel opens on it by itself (closing it again is remembered per item).
  const pendingKeys = props.bot ? pendingItems(props.bot.plans, props.bot.tasks, props.bot.ask).map((p) => p.key).join(" ") : "";
  useEffect(() => {
    if (pendingKeys && noticeNew(pendingKeys.split(" "))) showBotPanel("pending");
  }, [pendingKeys]);

  return (
    <div className="task">
      {choice && (
        <ContextMenu
          className="document-choices"
          at={choice.at}
          entries={choice.paths.map((path) => ({ label: path, run: () => choice.open(path) }))}
          onDismiss={() => setChoice(null)}
        />
      )}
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
        {/* Who does it; handing it to another agent is in the footer. */}
        <span className="topbar-agent" title={agent.name}>
          <AgentIcon kind={agent.kind} />
        </span>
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
        {/* A chat refused until the user signs in needs them; it did not crash (the task's state says the same). */}
        <StatusIcon status={agent.logins?.length ? "needs_input" : agent.status} />
        {props.bot ? (
          <BotMeta bot={props.bot} />
        ) : task.inPlace ? (
          // 没有用 git：没有分支，也算不出改了多少。
          <span className="topbar-meta" data-tauri-drag-region title={task.worktree}>
            <Folder size={12} strokeWidth={1.75} />
            {t("task.inFolder")}
          </span>
        ) : (
          <span
            className="topbar-meta"
            data-tauri-drag-region
            title={
              task.checkouts?.length
                ? task.checkouts.map((c) => t("task.checkoutBasedOn", { repo: c.name, branch: c.branch, base: c.base })).join("\n")
                : t("task.basedOn", { base: task.base })
            }
          >
            <GitBranch size={12} strokeWidth={1.75} />
            {task.checkouts?.length ? `${task.checkouts[0].name} · ` : task.repo && `${task.repo} · `}
            {task.branch}
            {task.checkouts && task.checkouts.length > 1 && <span className="dim"> +{task.checkouts.length - 1}</span>}
            {diff && diff.files > 0 && (
              <>
                {"  "}
                <span className="ins">+{diff.insertions}</span> <span className="del">−{diff.deletions}</span>
              </>
            )}
          </span>
        )}
        {task.issue && (
          <IssueActions
            // Another computer's task: its checkout isn't here for gh or glab to run in.
            ctx={issuesPlugin && !task.host ? panelContext(issuesPlugin) : null}
            repo={task.checkouts?.length ? `${task.worktree}/${task.checkouts[0].name}` : task.worktree}
            issue={task.issue}
            onOpen={() => void api.openUrl(task.issue!.url).catch(onError)}
          />
        )}
        <span className="grow" data-tauri-drag-region />
        <TaskToolbar
          task={task}
          agent={agent}
          reviewOpen={reviewOpen}
          onReviewToggle={() => onReviewOpenChange(!reviewOpen)}
          changesOpen={changesOpen}
          onChangesToggle={() => setChangesOpen((o) => !o)}
          shellOpen={shellOpen}
          onSplit={props.onSplit}
          pane={props.pane}
          compact={props.compact}
          bot={props.bot}
          onClose={onClose}
          onError={onError}
        />
      </header>

      <div className="task-body" ref={body}>
        <div className="task-main">
          <div className="task-top" style={{ flex: `${shellOpen ? 1 - shellHeight : 1} 1 0` }}>
          <FreshSessionBar task={task} onError={onError} />
          <AccountNoteBar task={task} onError={onError} />
          <ModelNoteBar task={task} />
          <QueuedMessagesBar task={task.id} agent={agent} onError={onError} />
          <PhoneWatchingBar agent={agent} />
          {chat ? (
            <ChatView
              key={`${task.id}:${agent.id}`}
              task={task}
              agent={agent}
              voice={voice}
              setVoiceTarget={props.setVoiceTarget}
              bot={props.bot}
              onHandoff={props.onHandoff}
              onError={onError}
            />
          ) : (
            <>
              <AgentTerminal
                key={`${task.id}:${agent.id}`}
                task={task}
                agent={agent}
                onHandoff={props.onHandoff}
                onError={onError}
              />
              {voice.enabled && <VoiceBar agent={ref} voice={voice} onError={onError} />}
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
          <TaskFooter
            task={task}
            agent={agent}
            context={localAgent}
            bot={props.bot != null}
            onHandoff={props.onHandoff}
            onConfirm={props.onConfirm}
            onCloseTask={onClose}
            onError={onError}
          />
        </div>
        <PluginTaskPanel key={task.id} project={props.project} enabled={localAgent} task={task.id} onNative={(view) => openViewFor(view, task.id)} />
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
        {props.bot && panel.open && (
          <BotPanel bot={props.bot} botTask={task.id} chat={chat} tab={panel.tab} onError={onError} />
        )}
        {reviewOpen && (
          <ReviewPanel
            task={task}
            agents={agents}
            envStatus={props.envStatus}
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

/** Duolo Bot 的副标题：等你拍板的、在跑的，或者管着几个项目。 */
function BotMeta({ bot }: { bot: BotContext }) {
  const status = useBotStatus(bot);
  return (
    <span className="topbar-meta ellipsis" data-tauri-drag-region>
      {status}
    </span>
  );
}
