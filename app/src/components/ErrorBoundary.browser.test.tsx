import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { api } from "../lib/api";
import { ErrorBoundary } from "./ErrorBoundary";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let broken = true;
function Page() {
  if (broken) throw new SyntaxError("Invalid regular expression: invalid group specifier name");
  return <p className="page">fine</p>;
}

function Panes() {
  const [, rerender] = useState(0);
  return (
    <>
      <aside className="sidebar" onClick={() => rerender((n) => n + 1)}>sidebar</aside>
      <ErrorBoundary scope="pane">
        <Page />
      </ErrorBoundary>
    </>
  );
}

it("shows a task page that failed to render in place of it, logs it, and keeps the rest of the window", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const log = vi.spyOn(api, "log").mockImplementation(() => {});
  const record = vi.spyOn(api, "uiError").mockImplementation(() => {});
  // React reports a caught render error to the console as well.
  const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
  try {
    act(() => root.render(<Panes />));
    expect(host.querySelector(".sidebar")).not.toBeNull();
    const alert = host.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain("invalid group specifier name");
    expect(log).toHaveBeenCalledWith(expect.stringContaining("render (pane): SyntaxError"));
    expect(log.mock.calls[0][0]).toContain("Page");
    const [recorded] = record.mock.calls[0];
    expect(recorded).toMatchObject({ source: "pane", name: "SyntaxError" });
    expect(recorded.components[0]).toMatchObject({ name: "Page" });
    expect(JSON.stringify(recorded)).not.toContain("invalid group");

    broken = false;
    act(() => alert!.querySelector("button")!.click());
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(host.querySelector(".page")?.textContent).toBe("fine");
  } finally {
    act(() => root.unmount());
    host.remove();
    log.mockRestore();
    record.mockRestore();
    quiet.mockRestore();
  }
});
