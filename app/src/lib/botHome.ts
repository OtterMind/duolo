// Back to Duolo Bot's home: the button at the top of the chat and ⌘K both come here. The bot's chat may not be open yet
// (⌘K opens the bot first), so the request is remembered and taken when it opens; an open chat shows it on the event.

const EVENT = "duolo:bot-home";
let pending = false;

/** Ask to show the bot's home. */
export function requestBotHome() {
  pending = true;
  window.dispatchEvent(new Event(EVENT));
}

/** The chat takes the request: true if there was one, taken only once. */
export function takeBotHomeRequest(): boolean {
  const had = pending;
  pending = false;
  return had;
}

/** While the chat is open, calls `show` on each request. Returns a function that stops listening. */
export function onBotHomeRequest(show: () => void): () => void {
  const listener = () => {
    takeBotHomeRequest();
    show();
  };
  window.addEventListener(EVENT, listener);
  return () => window.removeEventListener(EVENT, listener);
}
