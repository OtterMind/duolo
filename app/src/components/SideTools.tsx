import { useLayoutEffect, useRef, useState } from "react";
import { Ellipsis, type LucideIcon } from "lucide-react";

import { useT } from "../i18n";
import { ContextMenu } from "./ContextMenu";

/** One icon in the row at the top of the sidebar. */
export interface SideTool {
  id: string;
  title: string;
  icon: LucideIcon;
  /** Its page, window or panel is open. Null for one that only does something. */
  on: boolean | null;
  /** Optional unread/pending count badge shown on the tool button. */
  badge?: number;
  run(): void;
}

/** As in VS Code's activity bar when it is at the top: 16px icons, 26px apart (`.side-tool`). */
export const TOOL_ICON = { size: 16, strokeWidth: 1.6 } as const;
const TOOL_WIDTH = 26;

/** The places the sidebar's top row leads to, packed from the left. Those that don't fit are under "More". */
export function SideTools({ tools }: { tools: SideTool[] }) {
  const t = useT();
  const row = useRef<HTMLDivElement>(null);
  const [room, setRoom] = useState(Infinity);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  // The menu closes itself on any mousedown outside it, this button's included, so by the click it is gone: whether
  // it was open is noted on pointerdown, which comes first. Else the click would open it again.
  const closing = useRef(false);

  useLayoutEffect(() => {
    const el = row.current;
    if (!el) return;
    const fit = () => {
      // A collapsed sidebar has no width: keep what fitted before.
      if (el.clientWidth > 0) setRoom(Math.floor(el.clientWidth / TOOL_WIDTH));
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const shown = tools.length <= room ? tools : tools.slice(0, Math.max(0, room - 1));
  const rest = tools.slice(shown.length);
  return (
    <div className="side-tools" ref={row}>
      {shown.map(({ id, title, icon: Icon, on, badge, run }) => (
        <button
          key={id}
          className={on ? "side-tool is-on" : "side-tool"}
          title={title}
          aria-label={title}
          aria-pressed={on ?? undefined}
          onClick={run}
        >
          <Icon {...TOOL_ICON} />
          {badge != null && badge > 0 && (
            <span className="side-tool-badge" aria-label={String(badge)}>
              {badge > 99 ? "99+" : badge}
            </span>
          )}
        </button>
      ))}
      {rest.length > 0 && (
        <button
          className={rest.some((tool) => tool.on) ? "side-tool is-on" : "side-tool"}
          title={t("common.more")}
          aria-label={t("common.more")}
          aria-haspopup="menu"
          aria-expanded={!!menu}
          onPointerDown={() => (closing.current = !!menu)}
          onClick={(e) => {
            const close = closing.current || !!menu;
            closing.current = false;
            if (close) return setMenu(null);
            const box = e.currentTarget.getBoundingClientRect();
            setMenu({ x: box.left, y: box.bottom });
          }}
        >
          <Ellipsis {...TOOL_ICON} />
          {rest.some((tool) => (tool.badge ?? 0) > 0) && <span className="side-tool-dot" />}
        </button>
      )}
      {menu && rest.length > 0 && (
        <ContextMenu
          at={menu}
          entries={rest.map((tool) => ({
            label: tool.badge && tool.badge > 0 ? `${tool.title} (${tool.badge})` : tool.title,
            run: tool.run,
          }))}
          onDismiss={() => setMenu(null)}
        />
      )}
    </div>
  );
}
