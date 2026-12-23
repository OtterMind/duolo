import { createMermaid } from "@mermaid-js/mermaid-base";
import { cssColor } from "./terminals";

const mermaid = createMermaid();
mermaid.initialize({
  startOnLoad: false,
  securityLevel: "stricter",
  linkSchemes: [],
  imageLabels: false,
  fontFamily: "system-ui, sans-serif",
  flowchart: { useMaxWidth: false },
  sequence: { useMaxWidth: false },
});
// Concurrent WebKit imports can expose the render function before a module with top-level
// await finishes evaluating. Let all diagrams wait on the same registration inside the call.
const ready = mermaid.registerPlugins([
  { id: "sequence", loader: () => import("@mermaid-js/diagram-sequence") },
  { id: "flowchart", loader: () => import("@mermaid-js/diagram-flowchart") },
]);

/** Render a closed Mermaid block for the current theme. Invalid diagrams reject back to the code block. */
export async function renderDiagram(source: string, dark: boolean): Promise<string | undefined> {
  await ready;
  // Self-calls and messages spanning multiple participants put their text over lifelines.
  const { svg } = await mermaid.render("diagram", source, {
    config: { theme: dark ? "dark" : "default", themeVariables: { actorLineColor: cssColor("faint") } },
  });
  // Each SVG is an isolated image document: no active links, scripts, external loads or shared DOM ids.
  if (!svg.includes("<text")) return undefined;
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
}
