import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { useT } from "../i18n";
import { api, type Agent, type Task } from "../lib/api";
import { useNow } from "../lib/time";
import { RecentConversation } from "./ChatView";
import { RunningIcon } from "./StatusIcon";

/** Most agents have drawn by then: showing this for a moment only would flicker. */
const SHOW_AFTER = 1;
/** Unusually long: say why it may be. */
const SLOW_AFTER = 10;
/** Enough to see where it was, light enough to draw while the agent starts. */
const RECENT = 30;

/**
 * Over the terminal of an agent that runs but has shown nothing yet (`since`, in milliseconds): that it is starting,
 * and the conversation as Duolo recorded it, so there is something to read however long the agent takes.
 */
export function StartingAgent({ task, agent, since }: { task: Task; agent: Agent; since: number }) {
  const t = useT();
  const [hidden, setHidden] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const seconds = Math.max(0, Math.floor(useNow(!hidden) - since / 1000));
  const shown = !hidden && seconds >= SHOW_AFTER;
  const slow = shown && seconds >= SLOW_AFTER;
  useEffect(() => {
    if (!slow) return;
    let alive = true;
    // An older host doesn't know: the general reason stays.
    api.firstStartPending({ task: task.id, agent: agent.id }).then((pending) => alive && setDownloading(pending), () => {});
    return () => {
      alive = false;
    };
  }, [slow, task.id, agent.id]);

  // The newest is at the bottom; what is read further up stays where it is.
  const scroller = useRef<HTMLDivElement>(null);
  const column = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!shown || !el || !column.current) return;
    let follow = true;
    const onScroll = () => (follow = el.scrollHeight - el.scrollTop - el.clientHeight < 40);
    const toEnd = () => {
      if (follow) el.scrollTop = el.scrollHeight;
    };
    toEnd();
    const observer = new ResizeObserver(toEnd);
    observer.observe(column.current);
    el.addEventListener("scroll", onScroll);
    return () => {
      observer.disconnect();
      el.removeEventListener("scroll", onScroll);
    };
  }, [shown]);

  if (!shown) return null;
  const label = t("task.starting", { agent: agent.name });
  return (
    <div className="agent-starting">
      <div className="chat-scroll" ref={scroller}>
        <div className="chat-column" ref={column}>
          <RecentConversation task={task} agent={agent.id} count={RECENT} />
        </div>
      </div>
      <div className="agent-starting-status">
        <RunningIcon label={label} />
        <div className="grow" role="status">
          <span>{label}</span>
          {slow && <p>{t(downloading ? "task.startDownloading" : "task.startSlow", { agent: agent.name })}</p>}
        </div>
        <time>{`${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`}</time>
        {slow && (
          <button className="btn" onClick={() => setHidden(true)}>
            {t("task.showTerminal")}
          </button>
        )}
      </div>
    </div>
  );
}
