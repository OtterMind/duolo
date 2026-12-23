// The UI kit built-in plugins may use (docs/builtin-plugins.md, step 4): presentational pieces that don't talk
// to the backend. Anything that does (a terminal, the merge and pull request dialogs, links in Markdown) comes
// from the panel's context instead, built for the plugin with its capabilities (`PanelContext`).
export { AgentIcon } from "../components/AgentIcon";
export { ImageViewer } from "../components/ImageViewer";
export { AgentList, Popover } from "../components/AgentMenu";
export { StatusIcon } from "../components/StatusIcon";
export { useNow } from "../lib/time";
export type { PanelContext, PluginWindowProps } from "./context";
export type { Reference, ContextChoice, PluginTaskProps, TaskSource } from "./context";
