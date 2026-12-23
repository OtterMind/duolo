import { SquareTerminal } from "lucide-react";

import { pluginOf } from "../lib/plugins";

function svgDataUrl(svg: string): string {
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

/** Agent icon: renders multicolor logo when available, otherwise monochrome mask or initial letter. */
export function AgentIcon({ kind, size = 14, title }: { kind: string; size?: number; title?: string }) {
  // Built-in terminal (not an AI agent).
  if (kind === "shell") {
    return (
      <span className="agent-icon" role="img" aria-label={title} title={title} style={{ width: size, height: size }}>
        <SquareTerminal size={size} strokeWidth={1.75} />
      </span>
    );
  }
  const plugin = pluginOf(kind);
  if (plugin?.logo) {
    return (
      <img
        className="agent-icon agent-logo"
        src={svgDataUrl(plugin.logo)}
        width={size}
        height={size}
        alt={title ?? ""}
        title={title}
        draggable={false}
      />
    );
  }
  if (!plugin?.icon) {
    return (
      <span className="agent-icon agent-letter" style={{ width: size, height: size }} title={title}>
        {kind.slice(0, 1).toUpperCase()}
      </span>
    );
  }
  // Use CSS mask instead of inline SVG so theme colors apply and SVG scripts never execute.
  const mask = `url("${svgDataUrl(plugin.icon)}") center / contain no-repeat`;
  return (
    <span
      className="agent-icon agent-mask"
      role="img"
      aria-label={title}
      title={title}
      style={{ width: size, height: size, mask, WebkitMask: mask, backgroundColor: plugin.color ?? "currentColor" }}
    />
  );
}
