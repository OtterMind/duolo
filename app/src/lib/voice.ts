import { useVoiceEnabled } from "./voiceSwitch";
// Voice input.
//
// - Press the voice shortcut (⌥Space / Alt+Space) and talk; ↵ sends it, the shortcut again inserts it without
//   sending, Esc discards it. Held down while talking, letting go inserts.
// - The microphone button next to the input and the menu item do the same as the shortcut.
// The shortcut, and ↵ / Esc while recording, are global hotkeys (`voice-key` events from
// crates/duolo-app/src/voice_key.rs), so they work with Duolo in the background too.
// 识别和整理都在 Duolo 服务器上（后端录音、上传，带上任务的热词和对话）；
// 文字插入当前任务 Agent 的输入框，或者新建任务面板的输入框。

import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";

import { api, isUnknownMethod, type AgentRef } from "./api";
import { isMac, modKey } from "./platform";

/** 文字插到哪里。 */
export type VoiceTarget =
  | { kind: "agent"; ref: AgentRef }
  /** 普通输入框（新建任务面板、聊天页）：插入（`submit` 时顺便发出去），以及把刚插入的文字换成另一段。 */
  | { kind: "text"; insert(text: string, submit: boolean): void; replace(old: string, next: string): void };

export type VoicePhase =
  | { kind: "idle" }
  | { kind: "starting" }
  | { kind: "connecting"; since: number }
  | { kind: "recording"; since: number }
  | { kind: "stopping" }
  | { kind: "processing" };

/** 输入块里显示的提示。 */
export type VoiceNotice = "silent";

/** 刚插入的一段文字，可以换回原话或撤销。 */
export interface Inserted {
  target: VoiceTarget;
  text: string;
  raw: string;
  /** 整理过时为 true，可以换回原话。 */
  organized: boolean;
}

export interface Voice {
  enabled: boolean;
  phase: VoicePhase;
  /** 正在录的这段文字要插到哪种地方。 */
  targetKind: VoiceTarget["kind"] | null;
  ready: boolean;
  /** 录音中目前听到的内容。 */
  heard: string;
  /** 最近的音量（0~1），用来画波形。 */
  levels: number[];
  notice: VoiceNotice | null;
  inserted: Inserted | null;
  /** The microphone button, the menu item or the shortcut: start, or insert what was said. */
  toggle(): void;
  /** 结束录音并插入；`submit` 为真时顺便发送。 */
  finish(submit: boolean): void;
  cancel(): void;
  /** 把刚插入的整理结果换回原话。 */
  revert(): void;
  /** 删掉刚插入的文字。 */
  undo(): void;
}

interface Options {
  ready: boolean;
  /** 开始录音时调用，决定文字插到哪里。没有可插入的地方时返回 null。 */
  target(): VoiceTarget | null;
  context: { project?: string; task?: string };
  /** 文字已经插入 Agent 的输入框（还没发送）。 */
  onInserted(ref: AgentRef, text: string): void;
  onError(err: unknown): void;
  /** 没有可以插入的地方（没有打开任务）。 */
  onNoTarget(): void;
}

/** The shortcut held this long counts as held down while talking: letting go inserts. */
const HOLD_MS = 400;
/** 录音状态和音量的刷新间隔。 */
const POLL_MS = 100;
/** 开始后这么久一直没有声音，就提示检查麦克风。 */
const SILENCE_MS = 3000;
/** 低于这个音量算没有声音。 */
const SILENCE_LEVEL = 0.12;
/** 波形保留的音量个数。 */
const LEVELS = 24;
/** 插入提示显示多久。 */
const INSERTED_MS = 5000;

export function useVoice(opts: Options): Voice {
  const enabled = useVoiceEnabled();
  const active = useRef(enabled);
  active.current = enabled;
  const generation = useRef(0);
  const pendingStart = useRef<Promise<void> | null>(null);
  const [phase, setPhase] = useState<VoicePhase>({ kind: "idle" });
  const [heard, setHeard] = useState("");
  const [levels, setLevels] = useState<number[]>([]);
  const [notice, setNotice] = useState<VoiceNotice | null>(null);
  const [inserted, setInserted] = useState<Inserted | null>(null);
  const optsRef = useRef(opts);
  optsRef.current = opts;
  const phaseRef = useRef(phase);
  phaseRef.current = phase;
  const targetRef = useRef<VoiceTarget | null>(null);
  const [targetKind, setTargetKind] = useState<VoiceTarget["kind"] | null>(null);
  const insertedRef = useRef(inserted);
  insertedRef.current = inserted;

  const start = useCallback(async () => {
    const { ready, target, onError, onNoTarget } = optsRef.current;
    if (!active.current || phaseRef.current.kind !== "idle") return;
    if (!ready) {
      // The message names the config file to edit, which only the backend knows.
      const config = await api.appInfo().then((info) => info.configFile, () => "config.toml");
      return onError({ code: "voiceNotConfigured", params: { config } });
    }
    const to = target();
    if (!to) return onNoTarget();
    const session = ++generation.current;
    targetRef.current = to;
    setTargetKind(to.kind);
    setHeard("");
    setLevels([]);
    setNotice(null);
    setInserted(null);
    phaseRef.current = { kind: "starting" };
    setPhase(phaseRef.current);
    const current = () => active.current && generation.current === session;
    try {
      const { context } = optsRef.current;
      if (isMac) {
        const permission = await api.requestSystemPermission("microphone");
        if (!current()) return;
        if (permission === "denied" || permission === "notDetermined") throw { code: "voicePermission" };
      }
      // Never let a late success from a cancelled start overlap a new recording.
      if (pendingStart.current) await pendingStart.current.catch(() => {});
      if (!current()) return;
      let since: number | undefined;
      const onCapture = (capturing: boolean) => {
        if (!current() || !isStarting(phaseRef.current.kind)) return;
        since = capturing ? Date.now() : undefined;
        phaseRef.current = since == null ? { kind: "starting" } : { kind: "connecting", since };
        setPhase(phaseRef.current);
      };
      const start = api.voiceStart(onCapture, to.kind === "agent" ? to.ref.task : undefined, context.project)
        .then(async () => {
          if (!current()) await api.voiceCancel();
        });
      pendingStart.current = start;
      try {
        await start;
      } finally {
        if (pendingStart.current === start) pendingStart.current = null;
      }
      if (!current() || !isStarting(phaseRef.current.kind)) return;
      phaseRef.current = { kind: "recording", since: since ?? Date.now() };
      setPhase(phaseRef.current);
    } catch (err) {
      // An early finish owns the pending start and reports its errors.
      if (!current() || !isStarting(phaseRef.current.kind)) return;
      phaseRef.current = { kind: "idle" };
      setPhase({ kind: "idle" });
      onError(err);
    }
  }, []);

  const cancel = useCallback(() => {
    generation.current++;
    if (phaseRef.current.kind === "recording" || phaseRef.current.kind === "stopping" || pendingStart.current) {
      void api.voiceCancel().catch(optsRef.current.onError);
    }
    phaseRef.current = { kind: "idle" };
    setPhase({ kind: "idle" });
    setNotice(null);
  }, []);

  useEffect(() => () => cancel(), [cancel]);

  useEffect(() => {
    if (!enabled) {
      cancel();
      setNotice(null);
      setInserted(null);
    }
  }, [enabled, cancel]);

  const finish = useCallback(async (submit: boolean) => {
    const kind = phaseRef.current.kind;
    if (kind === "starting") return cancel();
    if (kind !== "connecting" && kind !== "recording") return;
    const session = generation.current;
    const current = () => active.current && generation.current === session;
    const { onError, onInserted } = optsRef.current;
    setNotice(null);
    try {
      if (kind === "connecting") {
        // Stop the microphone now. The recorder becomes available only after
        // the handshake, so wait for both before requesting the transcript.
        phaseRef.current = { kind: "stopping" };
        setPhase(phaseRef.current);
        await Promise.all([api.voiceStopCapture(), pendingStart.current]);
        if (!current()) return;
      }
      phaseRef.current = { kind: "processing" };
      setPhase(phaseRef.current);
      const { raw, organized } = await api.voiceFinish();
      if (!current()) return;
      const to = targetRef.current;
      const text = (organized ?? raw).trim();
      if (!to || !text) return;
      if (to.kind === "agent") {
        // Sent the way typing it would be: into the input box and Enter, with no queue of Duolo's in between. An
        // older remote host doesn't know that: it gets it the way it did before.
        if (submit) {
          const sent = await api.sendDictated(to.ref, text).catch(async (err) => {
            if (!isUnknownMethod(err)) throw err;
            await api.sendText(to.ref, text, true);
            return true;
          });
          if (!sent) onError({ code: "voiceLeftUnsent" });
        } else {
          await api.sendText(to.ref, text, false);
        }
        onInserted(to.ref, text);
      } else {
        to.insert(text, submit);
      }
      if (!submit) setInserted({ target: to, text, raw: raw.trim(), organized: organized != null });
    } catch (err) {
      if (!current()) return;
      if (phaseRef.current.kind === "stopping") cancel();
      onError(err);
    } finally {
      if (generation.current === session) {
        phaseRef.current = { kind: "idle" };
        setPhase(phaseRef.current);
      }
    }
  }, [cancel]);

  const toggle = useCallback(() => {
    const p = phaseRef.current;
    if (p.kind === "idle") void start();
    else if (p.kind === "recording" || isStarting(p.kind)) finish(false);
  }, [start, finish]);

  // 把刚插入的文字换成另一段（空字符串就是删掉）。
  const replaceInserted = useCallback((next: string) => {
    const ins = insertedRef.current;
    if (!ins) return;
    if (ins.target.kind === "agent") {
      const erase = "\x7f".repeat([...ins.text].length);
      void api.write(ins.target.ref, erase + next).catch(optsRef.current.onError);
    } else {
      ins.target.replace(ins.text, next);
    }
    setInserted(next ? { ...ins, text: next, organized: false } : null);
  }, []);
  const revert = useCallback(() => {
    const ins = insertedRef.current;
    if (ins?.organized) replaceInserted(ins.raw);
  }, [replaceInserted]);
  const undo = useCallback(() => replaceInserted(""), [replaceInserted]);

  // 录音中：刷新听到的内容和音量，一直没有声音时提示。
  useEffect(() => {
    if (phase.kind !== "recording") return;
    const since = phase.since;
    let loud = false;
    const id = window.setInterval(() => {
      api.voiceStatus().then(({ text, level }) => {
        setHeard(text);
        if (level == null) return;
        if (level >= SILENCE_LEVEL || text) loud = true;
        setLevels((l) => [...l.slice(-(LEVELS - 1)), level]);
        if (!loud && Date.now() - since > SILENCE_MS) setNotice("silent");
        else if (loud) setNotice(null);
      }, () => {});
    }, POLL_MS);
    return () => window.clearInterval(id);
  }, [phase]);

  // While recording, in Duolo's window (also when the terminal has focus): Esc discards, ↵ sends. The backend takes
  // the same keys as global hotkeys when it can, so this is the fallback.
  useEffect(() => {
    if (phase.kind !== "recording" && phase.kind !== "stopping" && !isStarting(phase.kind)) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") cancel();
      else if (e.key === "Enter") finish(true);
      else return;
      e.preventDefault();
      e.stopPropagation();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [phase.kind, cancel, finish]);

  // 插入提示过一会儿自动消失；期间 ⌘Z 撤销。
  useEffect(() => {
    if (!inserted) return;
    const id = window.setTimeout(() => setInserted(null), INSERTED_MS);
    const onKey = (e: KeyboardEvent) => {
      if (modKey(e) && !e.shiftKey && e.key.toLowerCase() === "z" && inserted.target.kind === "agent") {
        e.preventDefault();
        e.stopPropagation();
        undo();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.clearTimeout(id);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [inserted, undo]);

  // The voice shortcut, and ↵ / Esc while recording.
  useEffect(() => {
    if (!enabled) return;
    const press: Press = { held: false, at: 0, started: false };
    const unlisten = listen<string>("voice-key", ({ payload }) => {
      const action = voiceKeyAction(payload, phaseRef.current.kind, press, Date.now());
      if (action === "start" || action === "insert") toggle();
      else if (action === "send") finish(true);
      else if (action === "discard") cancel();
    });
    return () => void unlisten.then((f) => f());
  }, [toggle, finish, cancel, enabled]);

  return {
    phase,
    targetKind,
    enabled,
    ready: enabled && opts.ready,
    heard,
    levels,
    notice,
    inserted,
    toggle,
    finish,
    cancel,
    revert,
    undo,
  };
}

// The start callback may update the UI only until a finish or discard takes over.
function isStarting(kind: VoicePhase["kind"]) {
  return kind === "starting" || kind === "connecting";
}

/** The voice shortcut between its down and up. */
export interface Press {
  held: boolean;
  at: number;
  /** This press started the recording. */
  started: boolean;
}

/**
 * What a `voice-key` event does: the shortcut starts a recording and inserts it on the next press (or on letting go
 * after holding it while talking); ↵ sends and Esc discards while recording.
 */
export function voiceKeyAction(
  key: string,
  phase: VoicePhase["kind"],
  press: Press,
  now: number,
): "start" | "insert" | "send" | "discard" | null {
  const recording = phase === "recording" || phase === "connecting";
  const starting = phase === "starting";
  switch (key) {
    case "down":
      // Key repeat while held.
      if (press.held) return null;
      Object.assign(press, { held: true, at: now, started: phase === "idle" });
      return phase === "idle" ? "start" : starting ? "discard" : recording ? "insert" : null;
    case "up":
      press.held = false;
      if (!press.started || now - press.at < HOLD_MS) return null;
      return starting ? "discard" : recording ? "insert" : null;
    case "enter":
      return starting ? "discard" : recording ? "send" : null;
    case "escape":
      return recording || starting || phase === "stopping" ? "discard" : null;
  }
  return null;
}
