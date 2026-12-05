import { useState } from "react";
import { History, X } from "lucide-react";

import { useI18n } from "../i18n";
import { api, type Task } from "../lib/api";

/** 关掉过的提示（任务编号:事件编号），只记在这台电脑上。 */
const KEY = "duolo.freshSession.dismissed";

function dismissed(): string[] {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(saved) ? saved.filter((s): s is string => typeof s === "string") : [];
  } catch {
    return [];
  }
}

function dismiss(id: string) {
  try {
    // 只留最近的一些，不越攒越多。
    localStorage.setItem(KEY, JSON.stringify([...dismissed(), id].slice(-100)));
  } catch {
    // 记不住只是下次打开还显示。
  }
}

/** 额度用完换账号时上下文太大、开了新会话接着做：任务顶部提示一句，可以改为接回原会话。 */
export function FreshSessionBar({ task, onError }: { task: Task; onError(err: unknown): void }) {
  const { t, locale } = useI18n();
  const fresh = task.freshSession;
  const id = fresh ? `${task.id}:${fresh.seq}` : "";
  const [closed, setClosed] = useState(() => dismissed());
  const [busy, setBusy] = useState(false);
  if (!fresh || closed.includes(id)) return null;

  const tokens = new Intl.NumberFormat(locale, { notation: "compact", maximumFractionDigits: 1 }).format(fresh.tokens);
  const percent = fresh.window > 0 ? Math.round((fresh.tokens / fresh.window) * 100) : 0;
  const resume = () => {
    setBusy(true);
    api.resumeEarlierSession(task.id).catch(onError).finally(() => setBusy(false));
  };

  return (
    <div className="fresh-session" role="status">
      <History size={14} strokeWidth={1.75} className="dim" />
      <span className="grow">{t("freshSession.notice", { tokens, percent })}</span>
      <button className="btn small" onClick={resume} disabled={busy}>
        {t("freshSession.resume")}
      </button>
      <button
        className="icon-btn"
        title={t("freshSession.dismiss")}
        onClick={() => {
          dismiss(id);
          setClosed((c) => [...c, id]);
        }}
      >
        <X size={14} strokeWidth={1.75} />
      </button>
    </div>
  );
}
