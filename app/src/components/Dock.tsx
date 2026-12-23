// The panel docked at the right of the main window, beside the tasks: the window of the `app.dock` entry that is
// open (lib/dock.ts). Its button is at the bottom of the sidebar; the plugin's window closes it with `onDone`.
import { useEffect, useRef } from "react";
import { useEntries, useViews } from "../lib/bundledPlugins";
import { setDock, setDockWidth, useDockOpen, useDockWidth } from "../lib/dock";
import { startEdgeResize } from "../lib/paneResize";
import { panelContext } from "../lib/pluginContext";
import { WINDOWS } from "../plugins/views";

export function Dock() {
  const open = useDockOpen();
  const width = useDockWidth();
  const views = useViews();
  const entry = useEntries("app.dock").find((e) => e.id === open);
  const widthRef = useRef(width);
  widthRef.current = width;
  const stopDrag = useRef<(() => void) | null>(null);
  const view = entry?.panel.native;
  const Window = view ? WINDOWS.get(view) : undefined;
  const shown = !!(entry && view && Window && views.has(view));
  useEffect(() => {
    if (!shown) stopDrag.current?.();
  }, [shown]);
  useEffect(() => () => stopDrag.current?.(), []);
  // The plugin was turned off, or its window isn't in this build: nothing shows, and the choice is kept for when
  // it comes back.
  if (!entry || !view || !Window || !views.has(view)) return null;

  const startResize = (e: React.MouseEvent) => {
    const startWidth = widthRef.current;
    stopDrag.current?.();
    // It grows to the left: the dock is on the right.
    stopDrag.current = startEdgeResize(
      e,
      (dx) => setDockWidth(startWidth - dx, false),
      () => {
        stopDrag.current = null;
        setDockWidth(widthRef.current, true);
      },
    );
  };

  return (
    <aside className="dock" style={{ width }}>
      <div className="dock-resizer" onMouseDown={startResize} onDoubleClick={() => setDockWidth(null, true)} />
      <Window key={entry.id} ctx={panelContext(entry.plugin)} onDone={() => setDock(null)} />
    </aside>
  );
}
