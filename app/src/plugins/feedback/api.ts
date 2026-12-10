// The feedback plugin's commands, for its window: everything goes to the plugin through the context Duolo hands
// the window (`command/run`), as for a third-party plugin's panel (docs/feedback.md).
import type { PanelContext } from "../../ui";

/** How feedback can be sent now: with the user's `gh` (`account` is its GitHub login), by Duolo's feedback
 *  service, or not at all (`via` null). `problem` says why `gh` can't be used, in the user's language. `about` is
 *  what every issue carries about this computer. */
export type FeedbackVia = "gh" | "duolo";
export interface FeedbackStatus {
  via: FeedbackVia | null;
  account: string | null;
  problem: string | null;
  about: string;
}
export interface FeedbackSimilar { number: number; title: string; url: string; state: "open" | "closed" }
export interface FeedbackDraft { title: string; kind: "bug" | "feature" | null }
/** An issue sent (`mine`) or joined from this computer. */
export interface FeedbackReport { number: number; title: string; url: string; mine: boolean; at: number }
export type FeedbackState = "open" | "done" | "declined" | "duplicate";
/** `fixedIn`: the release that fixed it, when one has. */
export interface FeedbackMine extends FeedbackReport { state: FeedbackState | null; fixedIn: string | null }

export type FeedbackApi = ReturnType<typeof feedbackApi>;

export function feedbackApi(ctx: PanelContext) {
  return {
    status: () => ctx.command<FeedbackStatus>("status"),
    search: (via: FeedbackVia, text: string) => ctx.command<FeedbackSimilar[]>("search", { via, text }),
    draft: (text: string) => ctx.command<FeedbackDraft>("draft", { text }),
    /** `key` is the same for every try of one submission, so it is filed once. */
    submit: (via: FeedbackVia, text: string, draft: FeedbackDraft, key: string) =>
      ctx.command<FeedbackReport>("submit", { via, text, ...draft, key }),
    join: (via: FeedbackVia, issue: FeedbackSimilar) =>
      ctx.command<object>("join", { via, number: issue.number, title: issue.title, url: issue.url }),
    mine: (via: FeedbackVia) => ctx.command<FeedbackMine[]>("mine", { via }),
    open: (url: string) => ctx.openUrl(url),
  };
}
