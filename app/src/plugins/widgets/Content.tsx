import type { PluginWidget } from "../../lib/api";

export function WidgetContent({ widget }: { widget: PluginWidget }) {
  return <div className="widget-blocks">{widget.blocks.map((b, i) => {
    if (b.type === "code") return <pre key={i}>{b.text}</pre>;
    if (b.type === "heading") return <strong key={i}>{b.text}</strong>;
    return <p key={i}>{b.text}</p>;
  })}</div>;
}
