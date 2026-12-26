import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { api } from "../lib/api";
import { ErrorReportsNotice, ErrorReportSettings, LogsDialog } from "./ErrorReports";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLElement;
const show = (node: React.ReactNode) => act(async () => root.render(node));
const button = (text: string) => [...document.querySelectorAll("button")].find((b) => b.textContent === text)!;
const click = (text: string) => act(async () => button(text).click());

beforeEach(() => {
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  vi.spyOn(api, "sentDiagnostics").mockResolvedValue([]);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

it("tells about error reports only until answered", async () => {
  const state = vi.spyOn(api, "errorReports").mockResolvedValue("on");
  await show(<ErrorReportsNotice key="on" onError={vi.fn()} />);
  expect(host.querySelector(".reports-notice")).toBeNull();

  state.mockResolvedValue("untold");
  const told = vi.spyOn(api, "errorReportsTold").mockResolvedValue();
  await show(<ErrorReportsNotice key="untold" onError={vi.fn()} />);
  await click("OK");
  expect(told).toHaveBeenCalledOnce();
  expect(host.querySelector(".reports-notice")).toBeNull();
});

it("turns error reports off from the notice", async () => {
  vi.spyOn(api, "errorReports").mockResolvedValue("untold");
  const set = vi.spyOn(api, "setErrorReports").mockResolvedValue();
  await show(<ErrorReportsNotice onError={vi.fn()} />);
  await click("Turn off");
  expect(set).toHaveBeenCalledWith(false);
});

it("says why errors aren't reported when it isn't the user's choice", async () => {
  vi.spyOn(api, "errorReports").mockResolvedValue("environment");
  await show(<ErrorReportSettings onError={vi.fn()} />);
  expect(host.textContent).toContain("DO_NOT_TRACK");
  expect(host.querySelector<HTMLInputElement>(".switch")).toMatchObject({ checked: false, disabled: true });
});

it("sends the logs as the user left them and gives the number", async () => {
  vi.spyOn(api, "diagnostics").mockResolvedValue({ text: "line one\nline two", canSend: true });
  const send = vi.spyOn(api, "sendDiagnostics").mockResolvedValue("D-ABCDEFGHJK");
  const closed = vi.fn();
  await show(<LogsDialog onClose={closed} />);
  const area = document.querySelector("textarea")!;
  expect(area.value).toBe("line one\nline two");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, "line two");
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await click("Send");
  expect(send).toHaveBeenCalledWith("line two");
  expect(document.querySelector(".reports-dialog")!.textContent).toContain("D-ABCDEFGHJK");
  await click("Done");
  expect(closed).toHaveBeenCalledWith("D-ABCDEFGHJK");
});

it("only copies the logs where they can't be sent", async () => {
  vi.spyOn(api, "diagnostics").mockResolvedValue({ text: "a log", canSend: false });
  await show(<LogsDialog onClose={vi.fn()} />);
  expect(button("Send")).toBeUndefined();
  expect(button("Copy")).toBeTruthy();
});

it("leaves Esc to an input method while it composes", async () => {
  vi.spyOn(api, "diagnostics").mockResolvedValue({ text: "a log", canSend: true });
  const closed = vi.fn();
  await show(<LogsDialog onClose={closed} />);
  const esc = (isComposing: boolean) =>
    act(async () => {
      document.querySelector("textarea")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", isComposing, bubbles: true }));
    });
  await esc(true);
  expect(closed).not.toHaveBeenCalled();
  await esc(false);
  expect(closed).toHaveBeenCalledOnce();
});
