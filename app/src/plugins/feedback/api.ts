// The feedback plugin's commands, for its window: everything goes to the plugin through the context Duolo hands
// the window (`command`), as for a third-party plugin's panel (docs/feedback.md).
import type { PanelContext } from "../../ui";

/** `account`: the GitHub login of a signed-in `gh`, which sends the issue; without one the user sends it from
 *  GitHub's page in the browser. `about` is what every issue carries about this computer. */
export interface FeedbackStatus { account: string | null; about: string }
export interface FeedbackSent { number: number; url: string }

export function feedbackApi(ctx: PanelContext) {
  return {
    status: () => ctx.command<FeedbackStatus>("status"),
    submit: (text: string) => ctx.command<FeedbackSent>("submit", { text }),
    /** GitHub's new-issue page with `text` filled in. */
    link: (text: string) => ctx.command<{ url: string }>("link", { text }),
    open: (url: string) => ctx.openUrl(url),
  };
}
