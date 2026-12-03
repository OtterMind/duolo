// 新任务一开始没有需求，Agent 直接打开等用户输入。这里从发给 Agent 的按键里还原出用户第一次提交的
// 那行文字，用来给任务起标题和分支名。只做近似还原：处理退格、粘贴和清行，忽略方向键等控制序列。

const PASTE_START = "\x1b[200~";
const PASTE_END = "\x1b[201~";

/**
 * 不计入内容的控制序列，按 ECMA-48 的格式整段去掉：
 * - 旧式鼠标事件 `ESC [ M` 加 3 个字节（要排在 CSI 前面，不然只去掉前半截）；
 * - CSI：方向键、功能键，还有 Agent 开着鼠标时终端发的鼠标事件 `ESC [ < 35 ; 2 ; 27 M`（参数里有 `<`）；
 * - OSC、DCS 这类带结束符的：终端对颜色查询之类的回答；
 * - SS3（`ESC O A`）和其余两个字节的。
 * 以前只认 `[0-9;?]` 的参数，鼠标事件剩下 `<35;2;27M` 被当成用户打的字，任务名就成了一串乱码。
 */
const CONTROL = /\x1b\[M[\s\S]{3}|\x1b\[[0-?]*[ -/]*[@-~]|\x1b[\]P^_][\s\S]*?(?:\x07|\x1b\\)|\x1bO[\s\S]|\x1b[\s\S]/g;

const buffers = new Map<number, string>();

/** 喂入发给 Agent 的数据；用户按下回车且这一行有内容时返回这一行。 */
export function feed(task: number, data: string): string | null {
  let line = buffers.get(task) ?? "";
  let text = data.split(PASTE_START).join("").split(PASTE_END).join("");
  text = text.replace(CONTROL, "");

  for (const ch of text) {
    if (ch === "\r" || ch === "\n") {
      const submitted = line.trim();
      line = "";
      // 斜杠命令（/model 等）不算需求。
      if (submitted && !submitted.startsWith("/")) {
        buffers.delete(task);
        return submitted;
      }
    } else if (ch === "\x7f" || ch === "\b") {
      line = Array.from(line).slice(0, -1).join("");
    } else if (ch === "\x03" || ch === "\x15") {
      line = ""; // ⌃C、⌃U 清空当前行
    } else if (ch >= " ") {
      line += ch;
    }
  }
  buffers.set(task, line);
  return null;
}

export function forget(task: number) {
  buffers.delete(task);
}
