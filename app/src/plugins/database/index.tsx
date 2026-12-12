import type { PluginWindowProps } from "../../ui";
import { DatabaseDialog } from "./DatabaseDialog";

/** The windows this plugin draws, by the names its manifest gives them (`plugins/views.tsx`). */
export const views = {
  // For a project, from its menu or one of its tasks.
  database: ({ ctx, project, task, onDone }: PluginWindowProps) =>
    project ? <DatabaseDialog ctx={ctx} project={project} initialTask={task ?? null} onDone={onDone} /> : null,
};
