// What Duolo Bot can do now lives in the "What it can do" tab of its side panel: ⌘K and the + by its input open it there.
import { showBotPanel } from "./botPanel";

/** Show what the bot can do (its home), in the side panel. */
export function requestBotHome() {
  showBotPanel("can");
}

export interface AskBotOptions {
  /** Never auto-send in terminal mode; only prefill and focus the composer for human review. */
  prefillOnly?: boolean;
  /** Optional status cue displayed above the prefilled composer. */
  cue?: string;
}

export interface PendingBotAsk {
  text: string;
  prefillOnly: boolean;
  cue?: string;
}

const ASK = "duolo:ask-bot";
let pending: PendingBotAsk | null = null;

/** Open Duolo Bot with `text` in its input, from anywhere (Settings → Plugins → "Make one with Duolo Bot"). */
export function askBot(text: string, options?: AskBotOptions) {
  pending = {
    text,
    prefillOnly: Boolean(options?.prefillOnly),
    cue: options?.cue,
  };
  window.dispatchEvent(new Event(ASK));
}

/** Returns the pending bot ask without consuming it. */
export function peekBotAsk(): PendingBotAsk | null {
  return pending;
}

/** The bot's chat takes the pending ask once, including prefill-only metadata and visual cue. */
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
