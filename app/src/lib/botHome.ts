// 回到 Duolo Bot 的首页：对话顶部的按钮、⌘K 都走这里。bot 的对话页可能还没打开（⌘K 先打开 bot），
// 所以先记下请求，对话页打开时取走；已经打开的收到事件马上显示。

const EVENT = "duolo:bot-home";
let pending = false;

/** 请求显示 bot 首页。 */
export function requestBotHome() {
  pending = true;
  window.dispatchEvent(new Event(EVENT));
}

/** 对话页取走请求：有过请求返回 true，只取一次。 */
export function takeBotHomeRequest(): boolean {
  const had = pending;
  pending = false;
  return had;
}

/** 对话页打开期间，收到请求时调用 `show`。返回取消监听的函数。 */
export function onBotHomeRequest(show: () => void): () => void {
  const listener = () => {
    takeBotHomeRequest();
    show();
  };
  window.addEventListener(EVENT, listener);
  return () => window.removeEventListener(EVENT, listener);
}
