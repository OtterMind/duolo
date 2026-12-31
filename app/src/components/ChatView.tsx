import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { ArrowUp, Brain, Check, ChevronDown, ChevronRight, Copy, ImagePlus, Mic, Plus, RefreshCw, Square, SquareTerminal, Undo2, Wrench } from "lucide-react";

import { errorCode, errorMessage, useT } from "../i18n";
import { api, type Agent, type AgentLogin, type SessionTurn, type Task, type TaskEvent } from "../lib/api";
import { onSetupReady, requestChatLogin, requestSetup } from "../lib/setup";
import { onHostConnected, taskOn } from "../lib/hosts";
import { isCommandTool } from "../lib/plugins";
import { useBotAccountPicker } from "./BotAccountPicker";
import { BotHome, type BotContext } from "./Bot";
import { onAskBot, takeBotDraft } from "../lib/botHome";
import { showBotPanel, useBotPanel } from "../lib/botPanel";
import { pendingItems } from "../lib/pending";
import { botAskShown } from "../lib/botAsk";
import { plainLine } from "../lib/format";
import { composing, kbd } from "../lib/platform";
import { useTalkKey } from "../lib/voiceSwitch";
import type { Voice, VoiceTarget } from "../lib/voice";
import { pastedImages, useImageDraft } from "../lib/images";
import { DraftImages, MessageImages } from "./Images";
import { TaskActivity } from "./TaskFooter";
import { referenceBytes, returnToInput, typedText, UserMessage, useReferences, useReturned, useTaskContext } from "./TaskContext";
import { Markdown } from "./Markdown";
import { AskForm } from "./AskForm";
import { RunningIcon } from "./StatusIcon";
import { WaitingMessages } from "./WaitingMessages";
import { BackgroundTasks } from "./BackgroundTasks";
import { useChatCommands, useCommandMenu } from "./ChatCommands";
import { ChatFind } from "./ChatFind";
import { COMPACT, ContextMeter } from "./ContextMeter";
import { RewindDialog, useRewindPoints } from "./Rewind";
import { ToolIcon, ToolRow, TurnChanges, type Tool } from "./ToolCall";
import { ErrorBoundary } from "./ErrorBoundary";
import type { ChatCard } from "../ui";

interface Props {
  task: Task;
  agent: Agent;
  voice: Voice;
  /** 聊天页打开期间，语音文字插到输入框里。 */
  setVoiceTarget(target: VoiceTarget | null): void;
  /** Duolo Bot's chat: a plain chat; what waits for you is in its side panel, reached from the entry above the input. */
  bot?: BotContext;
  /** Hands the task to another agent (offered when this one was removed). */
  onHandoff?(): void;
  onError(err: unknown): void;
}

/** One thing on the timeline: words said or thought, a tool used, a question asked, what Duolo told the bot on its own,
 *  or that the conversation was compacted or taken back. */
type Item = Extract<TaskEvent, { type: "message" | "tool" | "prompt" | "notice" | "thought" | "compacted" | "rewound" }>;
type Message = Extract<Item, { type: "message" }>;
type Thought = Extract<Item, { type: "thought" }>;
const SHOWN = ["message", "tool", "prompt", "notice", "thought", "compacted", "rewound"];
const isItem = (e: TaskEvent): e is Item => SHOWN.includes(e.type);

/** Leaves out what the chat took back, as `without_rewound` in crates/duolo-core does. */
export function keepItem(items: Item[], next: Item): Item[] {
  if (next.type !== "rewound") return [...items, next];
  // Where it went back earlier only matters if that has files to get back.
  const left = items.filter((e) => e.seq < next.to || e.type === "notice" || (e.type === "rewound" && !!e.saved));
  return [...left, next];
}

/** A run of tools keeps its first event's key as more calls arrive, including inside bot notices. */
/** What it thought between them stays among them. */
type ToolGroup = { type: "tools"; seq: number; items: (Tool | Thought)[]; commandsOnly: boolean };
/** What the agent changed in answer to one message, after its last word. */
type TurnEnd = { type: "changes"; seq: number; items: Tool[] };
type NoticeGroup = { type: "notices"; seq: number; items: (Item | ToolGroup)[] };
type Entry = Item | ToolGroup | NoticeGroup | TurnEnd;

/** `kindOf`: the kind of the task's agent of that id (its tools are told apart by its declaration). */
function fold(items: Item[], kindOf: (agent: number) => string | undefined): Entry[] {
  const out: Entry[] = [];
  for (const item of items) {
    const last = out[out.length - 1];
    if (item.type === "notice" && last?.type !== "notices") {
      out.push({ type: "notices", seq: item.seq, items: [item] });
      continue;
    }
    // Notices include the bot's answers until the user speaks (mobile/contract/behavior.json `timeline`).
    const rows = last?.type === "notices" && !(item.type === "message" && item.speaker === "user") ? last.items : out;
    if (item.type === "thought") {
      const before = rows[rows.length - 1];
      if (before?.type === "tools" && before.items[0].agent === item.agent) before.items.push(item);
      else rows.push(item);
      continue;
    }
    if (item.type !== "tool") {
      rows.push(item);
      continue;
    }
    const previous = rows[rows.length - 1];
    const command = isCommandTool(item.tool, kindOf(item.agent));
    if (previous?.type === "tools" && previous.items[0].agent === item.agent) {
      previous.items.push(item);
      previous.commandsOnly &&= command;
    } else {
      rows.push({ type: "tools", seq: item.seq, items: [item], commandsOnly: command });
    }
  }
  return out;
}

/** Adds after each turn that ended which files it changed. `working`: the last one goes on. */
export function withChanges(items: Item[], entries: Entry[], working: boolean): Entry[] {
  const out: Entry[] = [];
  const starts = items.filter((i) => i.type === "message" && i.speaker === "user").map((i) => i.seq);
  const tools = items.filter((i): i is Tool => i.type === "tool" && !!i.call && !!(i.call.insertions || i.call.deletions));
  if (tools.length === 0) return entries;
  let from = 0;
  const end = (to: number) => {
    const turn = tools.filter((i) => i.seq >= from && i.seq < to);
    // The number of its last change, halved: no event has it.
    if (turn.length > 0) out.push({ type: "changes", seq: turn[turn.length - 1].seq + 0.5, items: turn });
    from = to;
  };
  for (const entry of entries) {
    if (entry.type === "message" && entry.speaker === "user" && starts.includes(entry.seq)) end(entry.seq);
    out.push(entry);
  }
  if (!working) end(Infinity);
  return out;
}

type Placed = Entry | { type: "card"; card: ChatCard };

/** Puts what plugins show where it happened: before the first thing said after it. A run of tool calls it fell in stays
 *  whole, so it comes after that. What is older than this conversation is left out. */
export function withCards(entries: Entry[], cards: ChatCard[]): Placed[] {
  const at = (entry: Entry): number | null => (entry.type === "changes" ? null : entry.type === "tools" || entry.type === "notices" ? at(entry.items[0]) : entry.at);
  const begins = entries.length > 0 ? at(entries[0]) : null;
  const waiting = cards.filter((c) => begins !== null && c.at >= begins).sort((a, b) => a.at - b.at);
  if (waiting.length === 0) return entries;
  const out: Placed[] = [];
  for (const entry of entries) {
    const said = entry.type === "tools" ? null : at(entry);
    while (said !== null && waiting.length > 0 && waiting[0].at < said) out.push({ type: "card", card: waiting.shift()! });
    out.push(entry);
  }
  return [...out, ...waiting.map((card) => ({ type: "card" as const, card }))];
}

/**
 * 聊天模式下的任务页：对话由 Duolo 自己画（事件流），下面是输入框。和终端里是同一个会话，可以随时切回去。
 * 正在写的话、在用的工具来自快照（`agent.draft`），写完后变成事件。
 */
export function ChatView({ task, agent, voice, setVoiceTarget, bot, onHandoff, onError }: Props) {
  const t = useT();
  const talkKey = useTalkKey();
  const botAccounts = useBotAccountPicker(task, agent, !!bot);
  const kindOf = useCallback((id: number) => task.agents.find((a) => a.id === id)?.kind, [task.agents]);
  const { items: history, earlier } = useTimeline(task.id, kindOf);
  const items = useMemo(() => {
    // The same diagnostic can arrive as both the last reply and the live error below it.
    const last = history[history.length - 1];
    return agent.error && last?.type === "message" && last.speaker === "agent" && last.agent === agent.id && last.text === agent.error
      ? history.slice(0, -1) : history;
  }, [history, agent.id, agent.error]);
  const working = agent.status === "running" || agent.status === "needs_input";
  const entries = useMemo(() => withChanges(items, fold(items, kindOf), working), [items, kindOf, working]);
  // Duolo Bot's earlier conversations stay out of sight until asked for.
  const [showEarlier, setShowEarlier] = useState(false);
  const workspace = useTaskContext();
  const { text, setText, sources } = workspace;
  const placed = useMemo(() => withCards(entries, Object.values(sources).flatMap((s) => s.cards ?? [])), [entries, sources]);
  const asks = Object.entries(sources).filter(([, s]) => s.asking);
  const textRef = useRef(text);
  textRef.current = text;
  const input = useRef<HTMLTextAreaElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const [starting, setStarting] = useState(false);
  const panel = useBotPanel();
  const root = useRef<HTMLDivElement>(null);
  const column = useRef<HTMLDivElement>(null);
  const pics = useImageDraft(onError, { zone: root });
  const pickImages = async () => {
    const picked = await openDialog({ multiple: true, filters: [{ name: t("chat.image"), extensions: ["png", "jpg", "jpeg", "webp", "gif"] }] });
    const paths = Array.isArray(picked) ? picked : typeof picked === "string" ? [picked] : [];
    if (paths.length > 0) pics.addPaths(paths);
    input.current?.focus();
  };
  useReturned(task.id, (message) => {
    // Before what was written since.
    setText((now) => (now.trim() && message.text ? `${message.text}\n${now}` : message.text || now));
    if (message.images.length > 0) pics.restore(message.images);
    if (message.focus !== false) input.current?.focus();
  });
  const picker = useReferences({ input, pickImages });
  const { commands, load: loadCommands } = useChatCommands(task.id, agent);
  const slash = useCommandMenu({ input, text, setText, commands, load: loadCommands });
  // Text another page asked to put in the bot's input (`askBot`), for the user to finish and send.
  useEffect(() => {
    if (!bot) return;
    const fill = () => {
      const asked = takeBotDraft();
      if (!asked) return;
      setText(asked);
      input.current?.focus();
    };
    fill();
    return onAskBot(fill);
  }, [!!bot]);
  // 启动没成功的原因，见 TaskView 的 AgentTerminal。
  const [failure, setFailure] = useState<string | null>(null);
  // It failed to start because the user removed this agent (Settings): starting it again won't help.
  const [gone, setGone] = useState(false);
  // Its command isn't on this computer: offer to install it (then it starts by itself).
  const [missing, setMissing] = useState(false);
  const ref = { task: task.id, agent: agent.id };
  const running = agent.status === "running";
  const ended = agent.status === "exited" || agent.status === "failed";

  const start = useCallback(async () => {
    setStarting(true);
    setFailure(null);
    try {
      await api.startAgent(ref);
    } catch (err) {
      setGone(errorCode(err) === "unknownAgent");
      setMissing(errorCode(err) === "commandNotFound" && taskOn(task.id) === null);
      setFailure(errorMessage(t, err));
    } finally {
      setStarting(false);
    }
  }, [task.id, agent.id, t]);

  // Installed from here: start it.
  useEffect(
    () => onSetupReady((kind) => missing && kind === agent.kind && void start()),
    [missing, agent.kind, start],
  );

  // An older host (`duolo serve`) doesn't send them.
  const logins = agent.logins ?? [];
  // A task on another computer: a way run in a terminal is done there (the setup window's terminal is this
  // computer's); the chat then starts again from here.
  const remote = taskOn(task.id) !== null;
  const signIn = (login: AgentLogin) => {
    // The setup window starts the chat again once signed in (`chatSignIn`), this task's only.
    if (login.terminal && !remote) return requestChatLogin(agent.kind, task.id, login.id);
    setStarting(true);
    setFailure(null);
    api
      .chatSignIn(task.id, login.id)
      .catch((err: unknown) => setFailure(errorMessage(t, err)))
      .finally(() => setStarting(false));
  };

  const newSession = () => {
    setStarting(true);
    setFailure(null);
    api
      .chatNewSession(task.id)
      .catch((err: unknown) => setFailure(errorMessage(t, err)))
      .finally(() => setStarting(false));
  };

  // 别处启动了它（或者已经跑起来了），之前的失败就不算了。
  useEffect(() => {
    if (agent.status !== "not_started") setFailure(null);
  }, [agent.status]);

  // 没有进程就启动（第一次带需求，之后接着上次的会话）。
  useEffect(() => {
    if (agent.status === "not_started" && !starting && !failure) void start();
  }, [agent.status, task.id, agent.id]);

  // Showing the live transcript changes the textarea's selection. Remember the caret before recording starts.
  useEffect(() => {
    let caret: { text: string; at: number } | undefined;
    setVoiceTarget({
      kind: "text",
      begin: () => {
        const el = input.current;
        caret = el ? { text: textRef.current, at: el.selectionStart } : undefined;
      },
      insert: (said, submit) => {
        const el = input.current;
        const at = caret?.text === textRef.current ? caret.at : el?.selectionStart ?? textRef.current.length;
        caret = undefined;
        const before = textRef.current.slice(0, at);
        const glue = before && !/\s$/.test(before) ? " " : "";
        const next = before + glue + said + textRef.current.slice(at);
        // In the input first: sent from there once images still being saved are ready.
        setText(next);
        if (submit) sendWhenReady.current = true;
        el?.focus();
      },
      replace: (old, next) => {
        const i = textRef.current.lastIndexOf(old);
        if (i >= 0) setText(textRef.current.slice(0, i) + next + textRef.current.slice(i + old.length));
      },
    });
    return () => setVoiceTarget(null);
  }, [setVoiceTarget]);

  useEffect(() => input.current?.focus(), [task.id]);

  // 在底部时跟着新内容往下滚；用户往上翻了就不动。
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [placed, asks.length, agent.draft, agent.waiting]);
  const onScroll = () => {
    const el = scroller.current;
    if (el) stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
  };
  // Expanding a tall group should reveal its first rows, even when following the end of the chat.
  const onGroupToggle = useCallback((group: HTMLElement) => {
    stick.current = false;
    requestAnimationFrame(() => {
      group.scrollIntoView({ block: "nearest" });
      onScroll();
    });
  }, []);
  // 内容渲染完又变高了（长代码块、Markdown 折行、字体加载完），窗口大小变了：在底部时照样停在最新的地方。
  useEffect(() => {
    const el = scroller.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const follow = () => {
      if (stick.current) el.scrollTop = el.scrollHeight;
    };
    const observer = new ResizeObserver(follow);
    observer.observe(el);
    for (const child of Array.from(el.children)) observer.observe(child);
    return () => observer.disconnect();
  }, []);

  // Refit wrapped lines when opening a side panel changes the available width.
  const fitInput = useCallback(() => {
    const el = input.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 200)}px`;
  }, []);
  useLayoutEffect(fitInput, [text, fitInput]);
  useLayoutEffect(() => {
    const el = input.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    let width = el.clientWidth;
    const observer = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      fitInput();
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [fitInput]);

  const run = async (command: Parameters<typeof api.execute>[0]) => {
    try {
      const result = await api.execute(command);
      if (!result.ok) onError({ code: result.error ?? "internal" });
      return result.ok;
    } catch (err) {
      onError(err);
      return false;
    }
  };

  const sendText = async (value: string) => {
    const said = value.trim();
    if (!pics.ready || (!said && pics.images.length === 0)) return;
    const refs = workspace.refs;
    if (workspace.unavailable || workspace.notice) {
      onError(workspace.unavailable || workspace.notice);
      workspace.setNotice("");
      return;
    }
    const lookup = !task.host && referenceBytes(refs) > 2048;
    const message = lookup ? said : workspace.message(said);
    const restore = workspace.take();
    picker.close();
    slash.close();
    const images = pics.take();
    stick.current = true;
    setText("");
    const sent = lookup
      ? await api.sendChatContext({ task: task.id, agent: agent.id }, message, refs, images).then(() => true, (e) => {
          onError(e);
          return false;
        })
      : await run({ type: "send_message", task: task.id, text: message, ...(images.length > 0 && { images }) });
    if (!sent) {
      returnToInput(task.id, { text: said, images, focus: false });
      restore?.();
    }
  };
  // Voice's "insert and send": the words wait in the input until the images with them are saved.
  const sendWhenReady = useRef(false);
  useEffect(() => {
    if (!sendWhenReady.current || !pics.ready) return;
    sendWhenReady.current = false;
    void sendText(textRef.current);
  }, [pics.ready, text]);
  const sendable = pics.ready && (!!text.trim() || pics.images.length > 0);
  const send = () => sendText(text);
  const stop = () => void run({ type: "interrupt", task: task.id });

  const onKey = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (composing(e.nativeEvent) || picker.onKey(e) || slash.onKey(e)) return;
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void send();
    } else if (e.key === "Escape" && running) {
      e.preventDefault();
      stop();
    }
  };

  const said = items.filter((i) => i.type === "message" && i.speaker === "user").length;
  const points = useRewindPoints(ref, !bot && agent.status === "idle", said);
  const [back, setBack] = useState<Message | null>(null);
  const backTo = back && points?.get(back.seq);
  // A new turn can take the choice away. Becoming idle again must not reopen the old dialog.
  useEffect(() => {
    if (back && !backTo) setBack(null);
  }, [back, backTo]);
  // The message is there to write again.
  const rewind = async (files: boolean) => {
    if (!back) return;
    const filesFailed = await api.rewindChat(ref, back.seq, files);
    returnToInput(task.id, { text: typedText(back.text), images: back.images ?? [] });
    if (filesFailed) throw filesFailed;
  };

  // 还在等回答的问题：最后一个问题，而且 Agent 正在等。
  const lastPrompt = [...items].reverse().find((i) => i.type === "prompt");
  const asking = agent.status === "needs_input" && lastPrompt?.type === "prompt" ? lastPrompt : null;
  const draft = agent.draft;
  const connecting = voice.phase.kind === "connecting" && voice.targetKind === "text";
  const recording = connecting || (voice.phase.kind === "recording" && voice.targetKind === "text");
  const voiceStarting = voice.phase.kind === "starting" && voice.targetKind === "text";
  const stopping = voice.targetKind === "text" && voice.phase.kind === "stopping";
  const voiceHint = stopping ? t("voice.processing")
    : connecting ? t("voice.recordingConnecting")
    : voiceStarting ? t("common.pleaseWait")
    : recording ? t("voice.listening") : null;
  // 还没和 bot 说过话：显示它是谁、能做什么。
  const welcome = bot && !agent.error && !items.some((i) => i.type === "message") && !draft?.text;
  const prefill = (value: string) => {
    setText(value);
    input.current?.focus();
  };
  // The one entry to what waits for you, while the panel is closed.
  const pending = bot ? pendingItems(bot.plans, bot.tasks, bot.ask).length : 0;

  return (
    <div className="chat" ref={root}>
      <ChatFind chat={root} column={column} version={entries} onJump={() => (stick.current = false)} />
      {back && backTo && (
        <RewindDialog agent={agent.name} point={backTo} onRewind={rewind} onDone={() => setBack(null)} onError={onError} />
      )}
      <div className="chat-scroll" ref={scroller} onScroll={onScroll}>
        <div className="chat-column" ref={column}>
          {earlier.length > 0 && !showEarlier && (
            <button className="link-btn chat-earlier" onClick={() => setShowEarlier(true)}>
              {t("bot.earlierConversations")}
            </button>
          )}
          {showEarlier && earlier.map((entry) => (
            <ChatEntry key={entry.seq} entry={entry} open={null} bot={!!bot} onToggle={onGroupToggle} />
          ))}
          {showEarlier && earlier.length > 0 && <div className="chat-divider">{t("bot.newConversation")}</div>}
          {bot && welcome && !showEarlier && (
            <BotHome bot={bot} onSend={(text) => void run({ type: "send_message", task: task.id, text })} onPrefill={prefill} onError={onError} />
          )}
          {!bot && items.length === 0 && !draft?.text && !(ended && failure) && (
            <p className="chat-empty">
              {failure && !starting
                ? failure
                : starting || agent.status === "not_started"
                  ? t("task.starting", { agent: agent.name })
                  : t("chat.empty", { agent: agent.name })}
            </p>
          )}
          {placed.map((entry) => entry.type === "card" ? (
            <ErrorBoundary key={entry.card.id} scope="plugin">{entry.card.body}</ErrorBoundary>
          ) : (
            <ChatEntry
              key={entry.seq}
              entry={entry}
              open={asking}
              bot={!!bot}
              onToggle={onGroupToggle}
              onRewind={entry.type === "message" && points?.has(entry.seq) ? setBack : undefined}
            />
          ))}
          {asks.map(([id, s]) => <ErrorBoundary key={id} scope="plugin">{s.asking}</ErrorBoundary>)}
          {asking && (
            <div className="chat-ask">
              {asking.questions?.length ? (
                <>
                  <div className="chat-ask-title">{t("chat.form.title", { agent: agent.name })}</div>
                  <AskForm
                    key={asking.seq}
                    questions={asking.questions}
                    onSend={(answers) => run({ type: "answer_form", task: task.id, prompt: asking.seq, answers })}
                  />
                </>
              ) : (
                <>
                  <div className="chat-ask-title">{t("chat.asks", { agent: agent.name })}</div>
                  <div className="chat-ask-what">
                    <ToolIcon tool={asking.question} />
                    <span className="chat-tool-name">{asking.question}</span>
                    {asking.detail && <code>{asking.detail}</code>}
                  </div>
                  <div className="chat-ask-options">
                    {asking.options.map((option, i) => (
                      <button
                        key={i}
                        className={`btn ${i === 0 ? "primary" : ""}`}
                        onClick={() => void run({ type: "answer", task: task.id, option: i, prompt: asking.seq })}
                      >
                        {option}
                      </button>
                    ))}
                  </div>
                </>
              )}
            </div>
          )}
          {draft?.text && (
            <div className="chat-agent is-draft">
              <Markdown text={draft.text} />
            </div>
          )}
          {running && !draft?.text && (
            <div className="chat-working">
              <RunningIcon label={t("chat.working")} />
              {draft?.tool ? (
                <>
                  <ToolIcon tool={draft.tool} />
                  <span className="chat-tool-name">{draft.tool}</span>
                  {draft.target && <span className="chat-tool-target">{draft.target}</span>}
                </>
              ) : (
                <span>{draft?.thinking ? t("chat.thinking") : t("chat.working")}</span>
              )}
            </div>
          )}
          {running && !draft?.text && draft?.thought && <div className="chat-thought-text is-draft">{draft.thought}</div>}
          <WaitingMessages
            task={task.id}
            agent={agent}
            onEdit={(message) => returnToInput(task.id, message)}
            onError={onError}
          />
          {agent.error && (
            <div className="chat-error">
              <div className="chat-error-title">{t("chat.agentError", { agent: agent.name })}</div>
              <div className="chat-error-detail">{agent.error}</div>
              {(botAccounts || logins.length > 0) && (
                <div className="chat-error-actions">
                  {botAccounts?.inline}
                  {logins
                    .filter((login) => !(remote && login.terminal))
                    .map((login) => (
                      <button
                        key={login.id}
                        className="btn small"
                        title={login.description || undefined}
                        disabled={starting}
                        onClick={() => signIn(login)}
                      >
                        {t("chat.signIn", { method: login.name || login.id })}
                      </button>
                    ))}
                </div>
              )}
              {remote && logins.some((login) => login.terminal) && (
                <div className="chat-error-actions">
                  <span className="grow">{t("chat.signInThere", { agent: agent.name })}</span>
                  <button
                    className="btn small"
                    disabled={starting}
                    onClick={() => signIn(logins.find((login) => login.terminal)!)}
                  >
                    {t("chat.signedInThere")}
                  </button>
                </div>
              )}
            </div>
          )}
        </div>
      </div>

      <div className="chat-composer" data-part="composer">
        {failure && !starting && agent.status === "not_started" && (
          <div className="chat-ended">
            <span>{gone ? t("task.agentRemoved", { agent: agent.name }) : failure}</span>
            {gone ? (
              onHandoff && (
                <button className="btn" onClick={onHandoff}>
                  {t("handoff.button")}
                </button>
              )
            ) : (
              <>
                {missing && (
                  <button className="btn primary" onClick={() => requestSetup(agent.kind)}>
                    {t("task.installAgent", { agent: agent.name })}
                  </button>
                )}
                <button className="btn" onClick={() => void start()}>
                  {t("task.retryStart")}
                </button>
              </>
            )}
          </div>
        )}
        {ended && (
          <div className="chat-ended">
            <span>
              {failure ?? t(
                logins.length > 0 ? "chat.signInFirst" : agent.status === "failed" ? "task.agentFailed" : "task.agentExited",
                { agent: agent.name },
              )}
            </span>
            {agent.sessionLost ? (
              // Starting it again would fail the same way: the way on is a new conversation, when the user says so.
              <button className="btn" onClick={newSession} disabled={starting}>
                {t("chat.newConversation")}
              </button>
            ) : (
              <button className="btn" onClick={() => void start()} disabled={starting}>
                {t("task.resume")}
              </button>
            )}
          </div>
        )}
        {bot && pending > 0 && !panel.open && (
          <button className="bot-entry" onClick={() => showBotPanel("pending")}>
            <span className="bot-entry-dot" />
            {t("bot.pendingCount", { n: pending })}
            <span className="dim">{kbd("⌘⇧Y")}</span>
            <ChevronRight size={12} strokeWidth={2} className="dim" />
          </button>
        )}
        <BackgroundTasks task={task.id} agent={agent} onError={onError} />
        <TaskActivity />
        <DraftImages images={pics.images} onRemove={pics.remove} />
        <div className={`chat-input ${recording ? "is-recording" : ""}`} data-focus-home>
          {picker.bar}
          {slash.menu}
          <textarea
            ref={input}
            rows={1}
            value={recording || stopping ? voice.heard : text}
            placeholder={voiceHint ?? (bot ? t("bot.placeholder") : t("chat.placeholder", { agent: agent.name }))}
            onChange={(e) => {
              if (bot) return setText(e.target.value);
              picker.change(e.currentTarget);
              slash.change(e.currentTarget);
            }}
            onKeyDown={onKey}
            onPaste={(e) => {
              // Copied cells and file names come with a picture of themselves: the text is what was meant.
              const files = pastedImages(e.clipboardData);
              if (files.length === 0 || e.clipboardData.getData("text/plain").trim()) return;
              e.preventDefault();
              pics.addFiles(files);
            }}
            readOnly={recording || stopping}
          />
          {/* The text above, its tools under it: what goes with the message on the left, what sends it on the right. */}
          <div className="chat-input-row">
            <div className="chat-input-tools">
              {bot && (
                <button className="icon-btn chat-more" title={t("bot.panelCan")} aria-label={t("bot.panelCan")} onClick={() => showBotPanel("can")}>
                  <Plus size={15} strokeWidth={1.9} />
                </button>
              )}
              {bot || recording || stopping ? (
                <button className="icon-btn" title={t("chat.addImage")} aria-label={t("chat.addImage")} onClick={() => void pickImages()}>
                  <ImagePlus size={15} strokeWidth={1.75} />
                </button>
              ) : picker.button}
              {!bot && Object.entries(sources).map(([id, s]) => s.control && <ErrorBoundary key={id} scope="plugin">{s.control}</ErrorBoundary>)}
              {botAccounts?.button}
            </div>
            <div className="chat-input-actions">
              {agent.context && !bot && (
                <ContextMeter
                  use={agent.context}
                  onOpen={loadCommands}
                  onCompact={
                    commands?.some((c) => c.name === COMPACT)
                      ? agent.status === "idle"
                        ? () => void run({ type: "send_message", task: task.id, text: COMPACT })
                        : null
                      : undefined
                  }
                />
              )}
              {voice.ready && (
                <button
                  className={`icon-btn ${recording || voiceStarting ? "is-on" : ""}`}
                  disabled={stopping || voice.phase.kind === "processing"}
                  title={voiceStarting ? t("voice.discard") : t(recording ? "voice.insert" : "voice.title", { key: talkKey })}
                  onClick={voice.toggle}
                >
                  <Mic size={15} strokeWidth={1.75} />
                </button>
              )}
              {running && !text.trim() && pics.images.length === 0 ? (
                <button className="icon-btn chat-send" title={`${t("chat.stop")} (Esc)`} onClick={stop}>
                  <Square size={12} strokeWidth={2.5} fill="currentColor" />
                </button>
              ) : (
                <button className="icon-btn chat-send" title={`${t("chat.send")} (↵)`} disabled={!sendable} onClick={() => void send()}>
                  <ArrowUp size={15} strokeWidth={2} />
                </button>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

interface EntryProps {
  /** The question still waiting, drawn on its own below. */
  open: Item | null;
  bot: boolean;
  onToggle(group: HTMLElement): void;
  /** Goes back to before this message; left out where it can't. */
  onRewind?(message: Message): void;
}

const nothing = () => {};

/** The newest `count` entries of an agent's conversation, there before the agent is: from Duolo's own record, or from
 *  the agent's when that lacks what was said in its terminal. */
export function RecentConversation({ task, agent, count }: { task: Task; agent: number; count: number }) {
  const kindOf = useCallback((id: number) => task.agents.find((a) => a.id === id)?.kind, [task.agents]);
  const { items } = useTimeline(task.id, kindOf);
  const [turns, setTurns] = useState<Item[]>([]);
  useEffect(() => {
    let alive = true;
    const show = (found: SessionTurn[] | null) => alive && setTurns((found ?? []).map((turn, seq) => ({
      type: "message", task: task.id, seq, at: 0, agent, speaker: turn.user ? "user" : "agent", text: turn.text,
    })));
    // An older host doesn't know this, and its records may not be readable: Duolo's own stays.
    api.unrecordedTurns({ task: task.id, agent }).then(show, () => {});
    return () => {
      alive = false;
    };
  }, [task.id, agent]);
  const entries = useMemo(() => {
    // A task's record is of all its agents.
    const own = turns.length ? turns : items.filter((item) => item.agent === agent);
    return fold(own, kindOf).slice(-count);
  }, [turns, items, agent, kindOf, count]);
  return entries.map((entry) => <ChatEntry key={entry.seq} entry={entry} open={null} bot={false} onToggle={nothing} />);
}

/** Memoized so typing in the input leaves the conversation alone: keep every prop stable between keys. */
const ChatEntry = memo(function ChatEntry({ entry, ...props }: EntryProps & { entry: Entry }) {
  if (entry.type === "tools" && !entry.commandsOnly && entry.items.length === 1) {
    return <ChatItem item={entry.items[0]} {...props} open={false} />;
  }
  if (entry.type === "changes") return <TurnChanges items={entry.items} onToggle={props.onToggle} />;
  if (entry.type === "tools" || entry.type === "notices") return <ChatGroup group={entry} {...props} />;
  return <ChatItem item={entry} {...props} open={entry === props.open} />;
});

function ChatGroup({ group, ...props }: EntryProps & { group: ToolGroup | NoticeGroup }) {
  const t = useT();
  const [shown, setShown] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const notices = group.type === "notices" ? group.items.filter((item) => item.type === "notice") : null;
  const commands = group.type === "tools" && group.commandsOnly;
  const Icon = notices ? RefreshCw : commands ? SquareTerminal : Wrench;
  const label = notices
    ? t("bot.notices", { n: notices.length })
    : t(commands ? "chat.commandCount" : "chat.toolCount", { count: group.items.filter((i) => i.type === "tool").length });
  return (
    <div className={`chat-group chat-${group.type}`} ref={root}>
      <button
        className="chat-group-head"
        aria-expanded={shown}
        onClick={() => {
          setShown((s) => !s);
          if (root.current) props.onToggle(root.current);
        }}
      >
        <Icon size={13} strokeWidth={1.75} className="chat-tool-icon" />
        <span className="chat-group-count">{label}</span>
        {notices && <span className="chat-notices-latest">{notices[notices.length - 1].text.split("\n")[0]}</span>}
        {shown ? <ChevronDown size={13} strokeWidth={1.75} /> : <ChevronRight size={13} strokeWidth={1.75} />}
      </button>
      {shown && (
        <div className="chat-group-body">
          {group.items.map((item) => <ChatEntry key={item.seq} entry={item} {...props} />)}
        </div>
      )}
    </div>
  );
}

/** `bot`: in Duolo Bot's chat its options line is dropped; the question waits in its panel. */
function ChatItem({ item, open, bot, onToggle, onRewind }: Omit<EntryProps, "open"> & { item: Item; open: boolean }) {
  const t = useT();
  if (item.type === "thought") return <ThoughtRow text={item.text} onToggle={onToggle} />;
  if (item.type === "compacted") return <div className="chat-divider">{t("chat.compacted")}</div>;
  if (item.type === "rewound") {
    return (
      <div className="chat-divider">
        {item.saved ? t("chat.rewoundFiles", { commit: item.saved.slice(0, 10) }) : t("chat.rewound")}
      </div>
    );
  }
  if (item.type === "notice") return <div className="chat-notice">{item.text}</div>;
  if (item.type === "message") {
    return item.speaker === "user" ? (
      <div className="chat-said is-user">
        <div className="chat-user">
          {item.images && item.images.length > 0 && <MessageImages images={item.images} />}
          <UserMessage text={item.text} />
        </div>
        <div className="chat-said-actions">
          {onRewind && (
            <button className="icon-btn" title={t("chat.rewind")} aria-label={t("chat.rewind")} onClick={() => onRewind(item)}>
              <Undo2 size={13} strokeWidth={1.75} />
            </button>
          )}
          {item.text && <CopyButton text={item.text} />}
        </div>
      </div>
    ) : (
      <div className="chat-said">
        <div className="chat-agent">
          <Markdown text={bot ? botAskShown(item.text) : item.text} />
        </div>
        <div className="chat-said-actions">
          <CopyButton text={bot ? botAskShown(item.text) : item.text} />
        </div>
      </div>
    );
  }
  // 回答过的问题和用过的工具：一行带过。正在问的在下面单独画。
  if (item.type === "prompt" && open) return null;
  if (item.type === "tool") return <ToolRow item={item} onToggle={onToggle} />;
  return (
    <div className="chat-tool">
      <ToolIcon tool={item.question} />
      <span className="chat-tool-name">{item.question}</span>
      {item.detail && <span className="chat-tool-target">{item.detail}</span>}
    </div>
  );
}

function ThoughtRow({ text, onToggle }: { text: string; onToggle(row: HTMLElement): void }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  return (
    <div className="chat-call">
      <button
        className="chat-tool"
        aria-expanded={open}
        onClick={(e) => {
          setOpen(!open);
          onToggle(e.currentTarget.parentElement!);
        }}
      >
        <Brain size={13} strokeWidth={1.75} className="chat-tool-icon" />
        <span className="chat-tool-name">{t("chat.thought")}</span>
        {!open && <span className="chat-thought-line">{plainLine(text)}</span>}
        {open ? <ChevronDown size={13} strokeWidth={1.75} /> : <ChevronRight size={13} strokeWidth={1.75} />}
      </button>
      {open && (
        <div className="chat-thought-text">
          <Markdown text={text} />
        </div>
      )}
    </div>
  );
}

function CopyButton({ text }: { text: string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [copied]);
  const label = t(copied ? "newTask.copied" : "menu.copy");
  return (
    <button className="icon-btn" title={label} aria-label={label} onClick={() => void navigator.clipboard.writeText(text).then(() => setCopied(true), () => {})}>
      {copied ? <Check size={13} strokeWidth={2} /> : <Copy size={12} strokeWidth={1.75} />}
    </button>
  );
}


/** 任务的对话：先取已有的事件，之后跟着后端推送的新事件。`items` is the current conversation; when Duolo Bot
 *  starts over (`conversation_started`), what came before moves to `earlier`. */
function useTimeline(task: number, kindOf: (agent: number) => string | undefined) {
  const [timeline, setTimeline] = useState<{ items: Item[]; earlier: Entry[] }>({ items: [], earlier: [] });
  // Read when a conversation is folded away, not a reason to fetch the events again.
  const kinds = useRef(kindOf);
  kinds.current = kindOf;
  useEffect(() => {
    let alive = true;
    let confirmed = { last: 0, items: [] as Item[], earlier: [] as Entry[] };
    let shown = confirmed;
    const buffered = new Map<number, TaskEvent>();
    const spans: { first: number; last: number }[] = [];
    const bySeq = (a: TaskEvent, b: TaskEvent) => a.seq - b.seq;
    let status: "loading" | "repairing" | "failed" | "live" = "loading";
    const append = (old: typeof confirmed, events: TaskEvent[]) => {
      let { last, items, earlier } = old;
      for (const e of events) {
        if (e.task !== task || e.seq <= last) continue;
        last = e.seq;
        if (e.type === "conversation_started") {
          // Fold each previous conversation separately so a group never crosses a session boundary.
          earlier = [...earlier, ...fold(items, kinds.current)];
          items = [];
        } else if (isItem(e)) {
          items = keepItem(items, e);
        }
      }
      return last === old.last ? old : { last, items, earlier };
    };
    // Keep only timeline events. Even statuses fill their place in sequence, tracked as contiguous runs.
    const buffer = (batch: TaskEvent[]) => {
      for (const e of batch) {
        if (e.type === "conversation_started" || isItem(e)) buffered.set(e.seq, e);
        spans.push({ first: e.seq, last: e.seq });
      }
      const all = spans.splice(0).sort((a, b) => a.first - b.first);
      for (const span of all) {
        const tail = spans[spans.length - 1];
        if (tail && span.first <= tail.last + 1) tail.last = Math.max(tail.last, span.last);
        else spans.push(span);
      }
    };
    const display = (next: typeof shown) => {
      if (next.items !== shown.items || next.earlier !== shown.earlier) setTimeline(next);
      shown = next;
    };
    const replay = () => {
      const next = append(confirmed, [...buffered.values()].sort(bySeq));
      const tail = spans[spans.length - 1];
      display(tail && tail.last > next.last ? { ...next, last: tail.last } : next);
      // A successful history read can still end before the first push. Keep the gap open for a late batch.
      if (status === "live" && (!tail || tail.first <= confirmed.last + 1)) {
        confirmed = shown;
        buffered.clear();
        spans.length = 0;
      }
    };
    setTimeline(shown);
    let generation = 0;
    const load = (during: "loading" | "repairing") => {
      status = during;
      const request = ++generation;
      api.taskEvents(task, confirmed.last).catch(() => null).then((events) => {
        if (!alive || status === "live") return;
        // An overlapping read can supply earlier events, but only the latest can release the buffer.
        if (events) confirmed = append(confirmed, events);
        if (request === generation) status = events ? "live" : "failed";
        if (status === "failed" || status === "live") replay();
      });
    };
    const unlisten = listen<TaskEvent[]>("task-events", ({ payload }) => {
      if (!alive) return;
      // An event from another process can follow our own later one, even in the next batch.
      const batch = payload.filter((e) => e.task === task && e.seq > confirmed.last).sort(bySeq);
      if (!batch.length) return;
      if (status === "live" && !spans.length) {
        const gap = batch.some((e, i) => e.seq > (batch[i - 1]?.seq ?? confirmed.last) + 1);
        if (!gap) {
          confirmed = append(confirmed, batch);
          return display(confirmed);
        }
        load("repairing");
      }
      // During a repair or after a failure, show new messages without advancing past the gap.
      buffer(batch);
      if (status === "loading") return;
      if (batch[0].seq <= shown.last) replay();
      else display(append(shown, batch));
    });
    const reload = () => load("loading");
    reload();
    // What a server's agent said while the connection to it was gone.
    const offConnected = onHostConnected((host) => {
      if (taskOn(task)?.host === host) reload();
    });
    if (__WEB__) window.addEventListener("duolo:reconnected", reload);
    return () => {
      alive = false;
      offConnected();
      if (__WEB__) window.removeEventListener("duolo:reconnected", reload);
      void unlisten.then((stop) => stop());
    };
  }, [task]);
  return timeline;
}
