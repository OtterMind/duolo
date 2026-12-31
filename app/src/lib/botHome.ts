// What Duolo Bot can do now lives in the "What it can do" tab of its side panel: ⌘K and the + by its input open it there.
import { showBotPanel } from "./botPanel";

/** Show what the bot can do (its home), in the side panel. */
export function requestBotHome() {
  showBotPanel("can");
}

export interface PendingBotAsk {
  text: string;
  prefillOnly: boolean;
  cue?: string;
}

const ASK = "duolo:ask-bot";
let pending: PendingBotAsk | null = null;

/** Open Duolo Bot with `text` in its input, from anywhere (Settings → Plugins → "Make one with Duolo Bot"). */
export function askBot(text: string) {
  pending = {
    text,
    prefillOnly: false,
  };
  window.dispatchEvent(new Event(ASK));
}

/** Open Duolo Bot in chat mode and prefill `text` for human review without auto-sending in terminal mode. */
export function prefillBot(text: string, cue?: string) {
  pending = {
    text,
    prefillOnly: true,
    cue,
  };
  window.dispatchEvent(new Event(ASK));
}

export function peekBotAsk(): PendingBotAsk | null {
  return pending;
}

export function takeBotAsk(): PendingBotAsk | null {
  const had = pending;
  pending = null;
  return had;
}

/** The bot's chat takes the draft: the text if there was one, taken only once. */
export function takeBotDraft(): string | null {
  return takeBotAsk()?.text ?? null;
}

/** Calls `ask` on each `askBot`. Returns a function that stops listening. */
export function onAskBot(ask: () => void): () => void {
  window.addEventListener(ASK, ask);
  return () => window.removeEventListener(ASK, ask);
}
