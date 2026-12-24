// Runs before each browser test file (vitest.workspace.ts).
import { userEvent } from "@vitest/browser/context";

/** Vitest 2 lets a click or a fill take one second, with no setting for it: too little on a busy machine, where the
 *  first one on a page can take longer. */
const timeout = 10_000;

const { click, dblClick, fill, hover } = userEvent;
userEvent.click = (element, options) => click.call(userEvent, element, { timeout, ...options });
userEvent.dblClick = (element, options) => dblClick.call(userEvent, element, { timeout, ...options });
userEvent.fill = (element, text, options) => fill.call(userEvent, element, text, { timeout, ...options });
userEvent.hover = (element, options) => hover.call(userEvent, element, { timeout, ...options });
