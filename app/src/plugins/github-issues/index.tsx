import type { ComponentProps, ComponentType } from "react";
import { IssueActions } from "./IssueActions";
import { IssueMenu, looksLikeIssueLink } from "./IssueMenu";

/** What the new task window and a task's header show of this plugin (`plugins/views.tsx`). */
export const issues: {
  IssueMenu: ComponentType<ComponentProps<typeof IssueMenu>>;
  IssueActions: ComponentType<ComponentProps<typeof IssueActions>>;
  looksLikeIssueLink(text: string): boolean;
} = { IssueMenu, IssueActions, looksLikeIssueLink };
