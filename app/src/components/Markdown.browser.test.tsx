import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { api } from "../lib/api";
import { bindDocuments } from "../lib/documentLinks";
import { Markdown } from "./Markdown";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("opens chat documents in the current task without navigating the WebView", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const task = { worktree: "/work/task" };
  const onError = vi.fn();
  const unbind = bindDocuments(host, task, onError);
  const open = vi.spyOn(api, "openDocument").mockResolvedValue(undefined);
  const web = vi.spyOn(api, "openUrl").mockResolvedValue(undefined);
  const terminal = vi.spyOn(api, "openTerminal").mockResolvedValue(undefined);
  try {
    const text = [
      "[查看 iOS 效果](/tmp/duolo204-previews/iOS.png)",
      "![Preview](file:///tmp/preview%20one.jpg)",
      "[Page](./dist/index.html)",
      "[Guide](docs/README.md#start)",
      "[![Preview](thumb.png)](full.png)",
      "[Web](https://example.com/)",
      "[Unsupported](javascript:alert)",
      "[Share](file://server/a.png)",
    ].join("\n\n");
    act(() => root.render(<Markdown text={text} />));
    expect(host.querySelector("img")).toBeNull();
    const buttons = host.querySelectorAll("button");
    for (const button of buttons) button.click();
    expect(open.mock.calls).toEqual([
      ["/tmp/duolo204-previews/iOS.png", task], ["/tmp/preview one.jpg", task],
      ["./dist/index.html", task], ["docs/README.md", task],
      ["full.png", task],
    ]);
    expect(host.querySelector("button button, a button")).toBeNull();
    expect(host.querySelectorAll("a")).toHaveLength(1);
    host.querySelector("a")!.click();
    expect(web).toHaveBeenCalledWith("https://example.com/");
    expect(terminal).not.toHaveBeenCalled();
    open.mockRejectedValueOnce("missing");
    buttons[0].click();
    await vi.waitFor(() => expect(onError).toHaveBeenCalledWith("missing"));
  } finally {
    unbind();
    act(() => root.unmount());
    host.remove();
    vi.restoreAllMocks();
  }
});
