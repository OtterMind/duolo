// The feedback plugin's commands, for its window: everything goes to the plugin through the context Duolo hands
// the window (`command/run`), as for a third-party plugin's panel (docs/feedback.md).
import type { PanelContext } from "../../ui";

/** Whether feedback can be sent now: `account` is the GitHub login `gh` uses; otherwise `problem` is an
 *  `error.*` key. `about` is what every issue carries about this computer. */
export interface FeedbackStatus {
  account: string | null;
  problem: "ghMissing" | "ghSignedOut" | null;
  about: string;
}
export interface FeedbackSimilar { number: number; title: string; url: string; state: "open" | "closed" }
export interface FeedbackDraft { title: string; kind: "bug" | "feature" | null }
/** An issue sent (`mine`) or joined from this computer. */
export interface FeedbackReport { number: number; title: string; url: string; mine: boolean; at: number }
export type FeedbackState = "open" | "done" | "declined" | "duplicate";
export interface FeedbackMine extends FeedbackReport { state: FeedbackState | null }

export type FeedbackApi = ReturnType<typeof feedbackApi>;

export function feedbackApi(ctx: PanelContext) {
  return {
    status: () => ctx.command<FeedbackStatus>("status"),
    search: (text: string) => ctx.command<FeedbackSimilar[]>("search", { text }),
    draft: (text: string) => ctx.command<FeedbackDraft>("draft", { text }),
    submit: (text: string, draft: FeedbackDraft) => ctx.command<FeedbackReport>("submit", { text, ...draft }),
    join: (issue: FeedbackSimilar) => ctx.command<object>("join", { number: issue.number, title: issue.title, url: issue.url }),
    mine: () => ctx.command<FeedbackMine[]>("mine"),
    open: (url: string) => ctx.openUrl(url),
  };
}
