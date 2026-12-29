import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import type { Check } from "../lib/api";
import { EnvLine } from "./Empty";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const check = (name: string, more: Partial<Check> = {}) =>
  ({ kind: "agent", agent: name, name, command: name, ok: false, version: "", minimum: "", app: "", ...more }) as Check;

it("says on the start page why an agent can't be used, also when another one can", () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const shown = (env: Check[]) => {
    act(() => root.render(<EnvLine env={env} />));
    return host.textContent ?? "";
  };
  const broken = check("lost", { broken: true });
  const old = check("aged", { version: "1.0.0", minimum: "2.0.0" });
  try {
    expect(shown([broken, check("gone")])).toContain("lost is installed but can't be run · gone not found");
    const text = shown([check("fine", { ok: true, version: "3.0.0" }), broken, old, check("gone")]);
    expect(text).toContain("lost is installed but can't be run · aged 1.0.0, too old (needs 2.0.0 or later)");
    expect(text).not.toContain("gone");
    expect(text).not.toContain("not found");
  } finally {
    act(() => root.unmount());
    host.remove();
  }
});
