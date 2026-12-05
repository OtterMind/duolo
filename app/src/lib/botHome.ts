// What Duolo Bot can do now lives in the "What it can do" tab of its side panel: ⌘K and the + by its input open it there.
import { showBotPanel } from "./botPanel";

/** Show what the bot can do (its home), in the side panel. */
export function requestBotHome() {
  showBotPanel("can");
}

const ASK = "duolo:ask-bot";
let draft: string | null = null;

/** Open Duolo Bot with `text` in its input, from anywhere (Settings → Plugins → "Make one with Duolo Bot"). */
export function askBot(text: string) {
  draft = text;
  window.dispatchEvent(new Event(ASK));
}

/** The bot's chat takes the draft: the text if there was one, taken only once. */
export function takeBotDraft(): string | null {
  const had = draft;
  draft = null;
  return had;
}

/** Calls `ask` on each `askBot`. Returns a function that stops listening. */
export function onAskBot(ask: () => void): () => void {
  window.addEventListener(ASK, ask);
  return () => window.removeEventListener(ASK, ask);
}
