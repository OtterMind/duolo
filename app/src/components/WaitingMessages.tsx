import { useRef, useState } from "react";
import { ArrowUp, GripVertical, Pencil, X } from "lucide-react";

import { useT } from "../i18n";
import { api, type Agent, type WaitingMessage } from "../lib/api";
import { MessageImages } from "./Images";
import { hasContext, UserMessage } from "./TaskContext";

/**
 * What the user sent and the agent has not read yet, at the end of the chat: it reads some of them within its turn,
 * others once that ends, and none after the user stopped it, until they are sent from here or something else is said.
 */
export function WaitingMessages({
  task,
  agent,
  onEdit,
  onError,
}: {
  task: number;
  agent: Agent;
  /** The message was taken back, to go on writing it. */
  onEdit(message: WaitingMessage): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [busy, setBusy] = useState<number | null>(null);
  // The one being dragged, and the one it would go before (null: behind all).
  const [drag, setDrag] = useState<{ id: number; before: number | null } | null>(null);
  const rows = useRef(new Map<number, HTMLElement>());
  const waiting = agent.waiting ?? [];
  if (waiting.length === 0) return null;

  // Those the agent was handed already come first and stay where they are.
  const movable = waiting.filter((m) => m.movable);
  const ref = { task, agent: agent.id };
  const act = (message: WaitingMessage, action: () => Promise<unknown>) => {
    setBusy(message.id);
    action().catch(onError).finally(() => setBusy(null));
  };
  const move = (message: WaitingMessage, before: number | null) => {
    const at = movable.indexOf(message);
    if (before === message.id || before === (movable[at + 1]?.id ?? null)) return;
    act(message, () => api.moveWaiting(ref, message.id, before));
  };
  const dropAt = (y: number) =>
    movable.find((m) => {
      const box = rows.current.get(m.id)?.getBoundingClientRect();
      return box && y < box.top + box.height / 2;
    })?.id ?? null;
  // A question it asks is part of the turn that ends too.
  const busyTurn = agent.status === "running" || agent.status === "needs_input";
  const sendNow = busyTurn ? t("chat.sendNow", { agent: agent.name }) : t("chat.send");
  return (
    <>
      {waiting.map((message, i) => (
        <div
          key={message.id}
          ref={(el) => void (el ? rows.current.set(message.id, el) : rows.current.delete(message.id))}
          className={[
            "chat-waiting",
            drag?.id === message.id && "is-dragged",
            drag && drag.before === message.id && "is-before",
            drag && drag.before === null && i === waiting.length - 1 && "is-after",
          ].filter(Boolean).join(" ")}
        >
          <div className="chat-user">
            {message.images.length > 0 && <MessageImages images={message.images} />}
            <UserMessage text={message.text} />
          </div>
          <div className="chat-waiting-row">
            {movable.length > 1 && message.movable && (
              <button
                className="icon-btn chat-waiting-grip"
                title={t("chat.moveWaiting")}
                aria-label={t("chat.moveWaiting")}
                disabled={busy !== null}
                onPointerDown={(e) => {
                  if (e.button !== 0) return;
                  e.currentTarget.setPointerCapture(e.pointerId);
                  setDrag({ id: message.id, before: message.id });
                }}
                onPointerMove={(e) => drag && setDrag({ id: drag.id, before: dropAt(e.clientY) })}
                onPointerUp={() => {
                  setDrag(null);
                  if (drag) move(message, drag.before);
                }}
                onPointerCancel={() => setDrag(null)}
                onKeyDown={(e) => {
                  const at = movable.indexOf(message);
                  if (e.key === "ArrowUp" && at > 0) move(message, movable[at - 1].id);
                  else if (e.key === "ArrowDown" && at < movable.length - 1) move(message, movable[at + 2]?.id ?? null);
                  else return;
                  e.preventDefault();
                }}
              >
                <GripVertical size={13} strokeWidth={1.75} />
              </button>
            )}
            <span>{t(message.held ? "chat.held" : "chat.waiting", { agent: agent.name })}</span>
            <button
              className="icon-btn"
              title={sendNow}
              aria-label={sendNow}
              disabled={busy !== null}
              onClick={() => act(message, () => api.sendWaitingNow(ref, message.id))}
            >
              <ArrowUp size={13} strokeWidth={2} />
            </button>
            {/* With references to sessions, its text is not what was typed. */}
            {message.removable && !hasContext(message.text) && (
              <button
                className="icon-btn"
                title={t("chat.editWaiting")}
                aria-label={t("chat.editWaiting")}
                disabled={busy !== null}
                onClick={() =>
                  act(message, async () => {
                    // False when the agent had read it meanwhile: it is in the conversation then.
                    if (await api.withdrawWaiting(ref, message.id)) onEdit(message);
                  })
                }
              >
                <Pencil size={12} strokeWidth={1.75} />
              </button>
            )}
            {message.removable && (
              <button
                className="icon-btn"
                title={t("chat.removeWaiting")}
                aria-label={t("chat.removeWaiting")}
                disabled={busy !== null}
                onClick={() => act(message, () => api.withdrawWaiting(ref, message.id))}
              >
                <X size={13} strokeWidth={1.75} />
              </button>
            )}
          </div>
        </div>
      ))}
    </>
  );
}
