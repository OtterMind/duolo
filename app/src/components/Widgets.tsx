import { GripHorizontal, PanelsTopLeft, X } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useT } from "../i18n";
import { usePluginWidgets } from "../lib/bundledPlugins";
import { WidgetContent } from "./WidgetContent";

type Point = { x: number; y: number };
const positionKey = "duolo.widgetPosition";

function savedPosition(): Point | null {
  try {
    const p = JSON.parse(localStorage.getItem(positionKey) ?? "null");
    return Number.isFinite(p?.x) && Number.isFinite(p?.y) ? p : null;
  } catch { return null; }
}

export function SidebarWidgets() {
  return <>{usePluginWidgets().filter((w) => w.placement === "dock:sidebar").map((widget) =>
    <section key={widget.id} className="widget-dock"><strong>{widget.label}</strong><WidgetContent widget={widget} /></section>,
  )}</>;
}

export function WidgetLauncher() {
  const t = useT();
  const widgets = usePluginWidgets();
  const shortcuts = useRef<HTMLDivElement>(null);
  const status = widgets.filter((w) => w.placement === "dock:statusbar");
  const [selected, setSelected] = useState<string | null>(null);
  const active = widgets.find((w) => w.id === selected);
  const [position, setPosition] = useState(savedPosition);
  const host = useRef<HTMLDivElement>(null);
  const drag = useRef<Point | null>(null);
  useEffect(() => {
    const toggle = (e: Event) => {
      const id = (e as CustomEvent<string>).detail;
      if (widgets.some((w) => w.id === id)) setSelected((old) => old === id ? null : id);
    };
    window.addEventListener("duolo:open-widget", toggle);
    return () => window.removeEventListener("duolo:open-widget", toggle);
  }, [widgets]);
  useEffect(() => { if (selected && !active) setSelected(null); }, [selected, active]);
  useLayoutEffect(() => {
    const row = shortcuts.current;
    if (!row) return;
    const buttons = Array.from(row.querySelectorAll("button"));
    // Keep intrinsic widths for remeasurement, but leave clipped shortcuts out of the tab order.
    // The launcher's picker always includes every widget.
    const fit = () => {
      const left = row.getBoundingClientRect().left;
      const clipped = buttons.map((button) => button.getBoundingClientRect().left < left);
      buttons.forEach((button, i) => { button.style.visibility = clipped[i] ? "hidden" : ""; });
    };
    const observer = new ResizeObserver(fit);
    observer.observe(row);
    buttons.forEach((button) => observer.observe(button));
    fit();
    return () => observer.disconnect();
  }, [widgets]);
  useLayoutEffect(() => {
    const el = host.current;
    if (!el) return;
    const fit = () => setPosition((old) => {
      const x = Math.max(4, Math.min(old?.x ?? Infinity, window.innerWidth - el.offsetWidth - 8));
      const y = Math.max(4, Math.min(old?.y ?? Infinity, window.innerHeight - el.offsetHeight - 8));
      return old?.x === x && old.y === y ? old : { x, y };
    });
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(el);
    window.addEventListener("resize", fit);
    return () => { observer.disconnect(); window.removeEventListener("resize", fit); };
  }, [active?.id]);

  if (!widgets.length) return null;
  return <>
    {status.length > 0 && <div className="widget-shortcuts" ref={shortcuts}>
      {status.map((w) =>
        <button className="btn small widget-status" key={w.id} title={w.label} onClick={() => setSelected(w.id)}>{w.label}</button>)}
    </div>}
    <button className="icon-btn widget-launcher" title={t("widgets.title")} aria-expanded={!!active}
      onClick={() => setSelected(active ? null : widgets[0].id)}><PanelsTopLeft size={15} /></button>
    {active && createPortal(<div ref={host} className="widget-float" role="region" aria-label={active.label}
      style={{ left: position?.x, top: position?.y }} onKeyDown={(e) => {
        if (e.key === "Escape") { e.stopPropagation(); setSelected(null); }
      }}>
      <div className="widget-head">
        <span className="widget-grip" onPointerDown={(e) => {
          if (e.button !== 0) return;
          const rect = host.current!.getBoundingClientRect();
          drag.current = { x: e.clientX - rect.left, y: e.clientY - rect.top };
          e.currentTarget.setPointerCapture(e.pointerId);
        }} onPointerMove={(e) => {
          const el = host.current;
          if (!drag.current || !el) return;
          setPosition({
            x: Math.max(4, Math.min(e.clientX - drag.current.x, window.innerWidth - el.offsetWidth - 4)),
            y: Math.max(4, Math.min(e.clientY - drag.current.y, window.innerHeight - el.offsetHeight - 4)),
          });
        }} onLostPointerCapture={() => {
          drag.current = null;
          const box = host.current?.getBoundingClientRect();
          if (box) localStorage.setItem(positionKey, JSON.stringify({ x: box.x, y: box.y }));
        }}><GripHorizontal size={16} /></span>
        <select aria-label={t("widgets.title")} value={active.id} onChange={(e) => setSelected(e.target.value)}>
          {widgets.map((w) => <option key={w.id} value={w.id}>{w.label}</option>)}
        </select>
        <button className="icon-btn" title={t("common.collapse")} onClick={() => setSelected(null)}><X size={14} /></button>
      </div>
      <WidgetContent key={active.id} widget={active} />
    </div>, document.body)}
  </>;
}
