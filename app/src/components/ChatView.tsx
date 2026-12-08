import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { ArrowUp, ChevronDown, ChevronRight, FilePen, FileText, Globe, ImagePlus, Mic, Plus, RefreshCw, Search, Square, SquareTerminal, Trash2, Wrench } from "lucide-react";

import { errorMessage, useT } from "../i18n";
import { api, type Agent, type Task, type TaskEvent } from "../lib/api";
import { BotHome, type BotContext } from "./Bot";
import { onAskBot, takeBotDraft } from "../lib/botHome";
import { showBotPanel, useBotPanel } from "../lib/botPanel";
import { pendingItems } from "../lib/pending";
import { botAskShown } from "../lib/botAsk";
import { kbd } from "../lib/platform";
import { useTalkKey } from "../lib/voiceSwitch";
import type { Voice, VoiceTarget } from "../lib/voice";
import { pastedImages, useImageDraft } from "../lib/images";
import { DraftImages, MessageImages } from "./Images";
import { Markdown } from "./Markdown";
import { PermissionMenu, useLaunchSettings } from "./PermissionMenu";
import { RunningIcon } from "./StatusIcon";

interface Props {
  task: Task;
  agent: Agent;
  voice: Voice;
  /** 聊天页打开期间，语音文字插到输入框里。 */
  setVoiceTarget(target: VoiceTarget | null): void;
  /** Duolo Bot's chat: a plain chat; what waits for you is in its side panel, reached from the entry above the input. */
  bot?: BotContext;
  onError(err: unknown): void;
}

/** One thing on the timeline: words said, a tool used, a question asked, or what Duolo told the bot on its own. */
type Item = Extract<TaskEvent, { type: "message" | "tool" | "prompt" | "notice" }>;

/** What's drawn: an item, or notices back to back with the bot's answers until the user speaks, folded into one
 *  line (as on phones, mobile/contract/behavior.json `timeline`). */
type Entry = Item | { type: "notices"; seq: number; notices: string[]; replies: Item[] };

function fold(items: Item[]): Entry[] {
  const out: Entry[] = [];
  for (const item of items) {
    const last = out[out.length - 1];
    const group = last?.type === "notices" ? last : null;
    if (item.type === "notice") {
      if (group) group.notices.push(item.text);
      else out.push({ type: "notices", seq: item.seq, notices: [item.text], replies: [] });
    } else if (group && !(item.type === "message" && item.speaker === "user")) {
      group.replies.push(item);
    } else {
      out.push(item);
    }
  }
  return out;
}

/**
 * 聊天模式下的任务页：对话由 Duolo 自己画（事件流），下面是输入框。和终端里是同一个会话，可以随时切回去。
 * 正在写的话、在用的工具来自快照（`agent.draft`），写完后变成事件。
 */
export function ChatView({ task, agent, voice, setVoiceTarget, bot, onError }: Props) {
  const t = useT();
  const talkKey = useTalkKey();
  const { items, earlier } = useTimeline(task.id);
  const entries = useMemo(() => fold(items), [items]);
  const earlierEntries = useMemo(() => fold(earlier), [earlier]);
  // Duolo Bot's earlier conversations stay out of sight until asked for.
  const [showEarlier, setShowEarlier] = useState(false);
  const [text, setText] = useState("");
  const textRef = useRef(text);
  textRef.current = text;
  const input = useRef<HTMLTextAreaElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const [starting, setStarting] = useState(false);
  const panel = useBotPanel();
  const root = useRef<HTMLDivElement>(null);
  const pics = useImageDraft(onError, { zone: root });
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
  const ref = { task: task.id, agent: agent.id };
  const launchSettings = useLaunchSettings();
  const running = agent.status === "running";
  const ended = agent.status === "exited" || agent.status === "failed";

  const start = useCallback(async () => {
    setStarting(true);
    setFailure(null);
    try {
      await api.startAgent(ref);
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

  // 没有进程就启动（第一次带需求，之后接着上次的会话）。
  useEffect(() => {
    if (agent.status === "not_started" && !starting && !failure) void start();
  }, [agent.status, task.id, agent.id]);

  // 语音文字插到光标处；"插入并发送"时连同输入框里已有的一起发出去。
  useEffect(() => {
    setVoiceTarget({
      kind: "text",
      insert: (said, submit) => {
        const el = input.current;
        const at = el?.selectionStart ?? textRef.current.length;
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
  }, [items, agent.draft]);
  const onScroll = () => {
    const el = scroller.current;
    if (el) stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
  };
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

  // 输入框跟着内容长高，最多 8 行左右。
  useLayoutEffect(() => {
    const el = input.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 180)}px`;
  }, [text]);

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
    const images = pics.take();
    stick.current = true;
    setText("");
    if (!(await run({ type: "send_message", task: task.id, text: said, ...(images.length > 0 && { images }) }))) {
      // Back in the input, before what was written since.
      setText((now) => (now.trim() ? `${said}\n${now}` : said));
      pics.restore(images);
    }
  };
  // Voice's "insert and send": the words wait in the input until the images with them are saved.
  const sendWhenReady = useRef(false);
  useEffect(() => {
    if (!sendWhenReady.current || !pics.ready) return;
    sendWhenReady.current = false;
    void sendText(textRef.current);
  }, [pics.ready, text]);
  const pickImages = async () => {
    const picked = await openDialog({ multiple: true, filters: [{ name: t("chat.image"), extensions: ["png", "jpg", "jpeg", "webp", "gif"] }] });
    const paths = Array.isArray(picked) ? picked : typeof picked === "string" ? [picked] : [];
    if (paths.length > 0) pics.addPaths(paths);
    input.current?.focus();
  };
  const sendable = pics.ready && (!!text.trim() || pics.images.length > 0);
  const send = () => sendText(text);
  const stop = () => void run({ type: "interrupt", task: task.id });

  const onKey = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void send();
    } else if (e.key === "Escape" && running) {
      e.preventDefault();
      stop();
    }
  };

  // 还在等回答的问题：最后一个问题，而且 Agent 正在等。
  const lastPrompt = [...items].reverse().find((i) => i.type === "prompt");
  const asking = agent.status === "needs_input" && lastPrompt?.type === "prompt" ? lastPrompt : null;
  const draft = agent.draft;
  const recording = voice.phase.kind === "recording" && voice.targetKind === "text";
  // 还没和 bot 说过话：显示它是谁、能做什么。
  const welcome = bot && !items.some((i) => i.type === "message") && !draft?.text;
  const prefill = (value: string) => {
    setText(value);
    input.current?.focus();
  };
  // The one entry to what waits for you, while the panel is closed.
  const pending = bot ? pendingItems(bot.plans, bot.tasks, bot.ask).length : 0;

  return (
    <div className="chat" ref={root}>
      <div className="chat-scroll" ref={scroller} onScroll={onScroll}>
        <div className="chat-column">
          {earlier.length > 0 && !showEarlier && (
            <button className="link-btn chat-earlier" onClick={() => setShowEarlier(true)}>
              {t("bot.earlierConversations")}
            </button>
          )}
          {showEarlier && earlierEntries.map((entry) => <ChatEntry key={entry.seq} entry={entry} open={null} bot={!!bot} />)}
          {showEarlier && earlier.length > 0 && <div className="chat-divider">{t("bot.newConversation")}</div>}
          {bot && welcome && !showEarlier && (
            <BotHome bot={bot} onSend={(value) => void sendText(value)} onPrefill={prefill} onError={onError} />
          )}
          {!bot && items.length === 0 && !draft?.text && (
            <p className="chat-empty">
              {failure && !starting
                ? failure
                : starting || agent.status === "not_started"
                  ? t("task.starting", { agent: agent.name })
                  : t("chat.empty", { agent: agent.name })}
            </p>
          )}
          {entries.map((entry) => (
            <ChatEntry key={entry.seq} entry={entry} open={asking} bot={!!bot} />
          ))}
          {asking && (
            <div className="chat-ask">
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
          {agent.error && (
            <div className="chat-error">
              <div className="chat-error-title">{t("chat.agentError", { agent: agent.name })}</div>
              <div className="chat-error-detail">{agent.error}</div>
            </div>
          )}
        </div>
      </div>

      <div className="chat-composer" data-part="composer">
        {failure && !starting && agent.status === "not_started" && (
          <div className="chat-ended">
            <span>{failure}</span>
            <button className="btn" onClick={() => void start()}>
              {t("task.retryStart")}
            </button>
          </div>
        )}
        {ended && (
          <div className="chat-ended">
            <span>{t(agent.status === "failed" ? "task.agentFailed" : "task.agentExited", { agent: agent.name })}</span>
            <button className="btn" onClick={() => void start()} disabled={starting}>
              {t("task.resume")}
            </button>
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
        <DraftImages images={pics.images} onRemove={pics.remove} />
        <div className={`chat-input ${recording ? "is-recording" : ""}`} data-focus-home>
          {bot && (
            <button className="icon-btn chat-more" title={t("bot.panelCan")} aria-label={t("bot.panelCan")} onClick={() => showBotPanel("can")}>
              <Plus size={15} strokeWidth={1.9} />
            </button>
          )}
          <textarea
            ref={input}
            rows={1}
            value={recording ? voice.heard : text}
            placeholder={recording ? t("voice.listening") : bot ? t("bot.placeholder") : t("chat.placeholder", { agent: agent.name })}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={onKey}
            onPaste={(e) => {
              // Copied cells and file names come with a picture of themselves: the text is what was meant.
              const files = pastedImages(e.clipboardData);
              if (files.length === 0 || e.clipboardData.getData("text/plain").trim()) return;
              e.preventDefault();
              pics.addFiles(files);
            }}
            readOnly={recording}
          />
          <button className="icon-btn" title={t("chat.addImage")} aria-label={t("chat.addImage")} onClick={() => void pickImages()}>
            <ImagePlus size={15} strokeWidth={1.75} />
          </button>
          {launchSettings && (
            <PermissionMenu
              agent={agent.kind}
              surface="chat"
              chosen={task.permission}
              settings={launchSettings}
              up
              onPick={(p) => {
                api.setTaskPermission(task.id, p).catch(onError);
                input.current?.focus();
              }}
            />
          )}
          {voice.ready && (
            <button className={`icon-btn ${recording ? "is-on" : ""}`} title={t("voice.title", { key: talkKey })} onClick={voice.toggle}>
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
  );
}

/** `open`: the question still waiting, drawn on its own below. */
function ChatEntry({ entry, open, bot }: { entry: Entry; open: Item | null; bot: boolean }) {
  if (entry.type === "notices") return <Notices group={entry} open={open} bot={bot} />;
  return <ChatItem item={entry} open={entry === open} bot={bot} />;
}

/** What Duolo told the bot on its own, and the bot's answers, in one line; opened to read them. */
function Notices({ group, open, bot }: { group: Extract<Entry, { type: "notices" }>; open: Item | null; bot: boolean }) {
  const t = useT();
  const [shown, setShown] = useState(false);
  const latest = group.notices[group.notices.length - 1].split("\n")[0];
  return (
    <div className="chat-notices">
      <button className="chat-notices-head" aria-expanded={shown} onClick={() => setShown((s) => !s)}>
        <RefreshCw size={13} strokeWidth={1.75} className="chat-tool-icon" />
        <span className="chat-notices-count">{t("bot.notices", { n: group.notices.length })}</span>
        <span className="chat-notices-latest">{latest}</span>
        {shown ? <ChevronDown size={13} strokeWidth={1.75} /> : <ChevronRight size={13} strokeWidth={1.75} />}
      </button>
      {shown && (
        <div className="chat-notices-body">
          {group.notices.map((notice, i) => (
            <div key={i} className="chat-notice">
              {notice}
            </div>
          ))}
          {group.replies.map((item) => (
            <ChatItem key={item.seq} item={item} open={item === open} bot={bot} />
          ))}
        </div>
      )}
    </div>
  );
}

/** `bot`: in Duolo Bot's chat its options line is dropped; the question waits in its panel. */
function ChatItem({ item, open, bot }: { item: Item; open: boolean; bot: boolean }) {
  if (item.type === "notice") return null;
  if (item.type === "message") {
    return item.speaker === "user" ? (
      <div className="chat-user">
        {item.images && item.images.length > 0 && <MessageImages images={item.images} />}
        {item.text}
      </div>
    ) : (
      <div className="chat-agent">
        <Markdown text={bot ? botAskShown(item.text) : item.text} />
      </div>
    );
  }
  // 回答过的问题和用过的工具：一行带过。正在问的在下面单独画。
  if (item.type === "prompt" && open) return null;
  const tool = item.type === "tool" ? item.tool : item.question;
  const target = item.type === "tool" ? item.target : item.detail;
  return (
    <div className="chat-tool">
      <ToolIcon tool={tool} />
      <span className="chat-tool-name">{tool}</span>
      {target && <span className="chat-tool-target">{target}</span>}
    </div>
  );
}

function ToolIcon({ tool }: { tool: string }) {
  const props = { size: 13, strokeWidth: 1.75, className: "chat-tool-icon" };
  const name = tool.toLowerCase();
  if (name === "read") return <FileText {...props} />;
  if (name === "edit" || name === "write" || name === "move") return <FilePen {...props} />;
  if (name === "bash" || name === "shell") return <SquareTerminal {...props} />;
  if (name === "search" || name === "grep" || name === "glob") return <Search {...props} />;
  if (name === "fetch" || name === "websearch" || name === "webfetch") return <Globe {...props} />;
  if (name === "delete") return <Trash2 {...props} />;
  return <Wrench {...props} />;
}

/** 任务的对话：先取已有的事件，之后跟着后端推送的新事件。`items` is the current conversation; when Duolo Bot
 *  starts over (`conversation_started`), what came before moves to `earlier`. */
function useTimeline(task: number) {
  const [timeline, setTimeline] = useState<{ items: Item[]; earlier: Item[] }>({ items: [], earlier: [] });
  useEffect(() => {
    let alive = true;
    let last = 0;
    let buffered: TaskEvent[] = [];
    let loaded = false;
    const keep = (events: TaskEvent[]) => {
      const fresh = events.filter((e) => e.task === task && e.seq > last);
      if (fresh.length === 0) return;
      last = fresh[fresh.length - 1].seq;
      setTimeline((old) => {
        let { items, earlier } = old;
        for (const e of fresh) {
          if (e.type === "conversation_started") {
            earlier = [...earlier, ...items];
            items = [];
          } else if (e.type === "message" || e.type === "tool" || e.type === "prompt" || e.type === "notice") {
            items = [...items, e];
          }
        }
        return items === old.items && earlier === old.earlier ? old : { items, earlier };
      });
    };
    setTimeline({ items: [], earlier: [] });
    // 取已有事件期间推来的先攒着，取完再接上，不丢不重。
    const unlisten = listen<TaskEvent[]>("task-events", (e) => (loaded ? keep(e.payload) : buffered.push(...e.payload)));
    api.taskEvents(task, 0).then(
      (events) => {
        if (!alive) return;
        keep(events);
        loaded = true;
        keep(buffered);
        buffered = [];
      },
      () => (loaded = true),
    );
    return () => {
      alive = false;
      void unlisten.then((stop) => stop());
    };
  }, [task]);
  return timeline;
}
