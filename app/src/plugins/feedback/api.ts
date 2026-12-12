// The feedback plugin's commands, for its window: everything goes to the plugin through the context Duolo hands
// the window (`command`), as for a third-party plugin's panel (docs/feedback.md).
import type { PanelContext } from "../../ui";

/** `repo`: where feedback goes (`owner/name`). `account`: the GitHub login of a signed-in `gh`, which sends the
 *  issue; without one the user sends it from GitHub's page in the browser. `about` is what every issue carries
 *  about this computer. */
export interface FeedbackStatus { repo: string; account: string | null; about: string }
/** `changed`: found filed by an earlier try of the submission, with the words as they were then. */
export interface FeedbackSent { number: number; url: string; changed: boolean }
export interface Issue { title: string; body: string }

const TITLE_CHARS = 80;
/** The longest new-issue address GitHub opens. */
const LINK_MAX = 8000;

/** The issue for what the user wrote: the first line as the title; the user's words first in the body, as they
 *  wrote them, then what Duolo adds, in English for the maintainers. */
export function issueFor(text: string, about: string): Issue {
  const first = [...(text.split("\n").find((line) => line.trim()) ?? "").trim()];
  const title = first.length > TITLE_CHARS ? `${first.slice(0, TITLE_CHARS - 1).join("")}…` : first.join("");
  return { title, body: `${text.trim()}\n\n---\n${about}\nSent from Duolo\n` };
}

/** GitHub's new-issue page with `issue` filled in; null when the address would be too long for GitHub to open. */
export function newIssueLink(repo: string, issue: Issue): string | null {
  const url = `https://github.com/${repo}/issues/new?${new URLSearchParams({ title: issue.title, body: issue.body })}`;
  return url.length > LINK_MAX ? null : url;
}

export function feedbackApi(ctx: PanelContext) {
  return {
    status: () => ctx.command<FeedbackStatus>("status"),
    /** `submission` makes it filed once: `key` is the same for every try, `again` says it was sent before. */
    submit: (issue: Issue, submission: { account: string; key: string; again: boolean }) =>
      ctx.command<FeedbackSent>("submit", { ...issue, ...submission }),
    /** In the user's browser (`url:open`). */
    open: (url: string) => ctx.call<void>("url/open", { url }),
  };
}
