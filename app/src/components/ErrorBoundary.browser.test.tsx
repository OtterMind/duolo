import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { api } from "../lib/api";
import { ErrorBoundary } from "./ErrorBoundary";
import { guardPlugin } from "./PluginGuard";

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

it("keeps a plugin's error in the plugin's own window, which can be closed", () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const log = vi.spyOn(api, "log").mockImplementation(() => {});
  const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
  const Broken = (_: { onDone(): void }) => {
    throw new Error("plugin bug");
  };
  const Window = guardPlugin(Broken, (p) => p.onDone);
  const Detail = guardPlugin(Broken);
  const onDone = vi.fn();
  try {
    act(() =>
      root.render(
        <ErrorBoundary scope="window">
          <main>Duolo</main>
          <Window onDone={onDone} />
          <Detail onDone={onDone} />
        </ErrorBoundary>,
      ),
    );
    expect(host.querySelector("main")?.textContent).toBe("Duolo");
    const alerts = host.querySelectorAll(".crashed");
    expect(alerts, "a detail of Duolo's own page just disappears").toHaveLength(1);
    expect(alerts[0].classList).toContain("is-plugin");
    expect(alerts[0].textContent).toContain("plugin bug");
    expect(log).toHaveBeenCalledWith(expect.stringContaining("render (plugin): Error: plugin bug"));
    act(() => alerts[0].querySelector<HTMLButtonElement>("button:last-child")!.click());
    expect(onDone).toHaveBeenCalledOnce();
  } finally {
    act(() => root.unmount());
    host.remove();
    log.mockRestore();
    quiet.mockRestore();
  }
});
