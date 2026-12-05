import { describe, expect, it } from "vitest";

import behavior from "../../../mobile/contract/behavior.json";
import { botAskShown } from "./botAsk";

// The same cases the computer's parser and the phones test (mobile/contract/behavior.json, `botAsk`).
describe("botAskShown", () => {
  for (const c of behavior.botAsk.cases) {
    it(c.name, () => expect(botAskShown(c.text)).toBe(c.shown));
  }
});
