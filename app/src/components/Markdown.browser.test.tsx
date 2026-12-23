import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { userEvent } from "@vitest/browser/context";
import "../styles.css";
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
    await Promise.resolve();
    expect(onError).toHaveBeenCalledWith("missing");
  } finally {
    unbind();
    act(() => root.unmount());
    host.remove();
    vi.restoreAllMocks();
  }
});

it("renders horizontal flowcharts and graph aliases beside sequences after their fences close", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const flow = "flowchart LR\n  A[开始] --> B[Step 1]\n  B --> C[结束]";
  const draft = ["~~~mermaid", flow].join("\n");
  const graph = "graph TD\nA{Ready?} -->|Yes| B[Done]";
  try {
    await act(async () => root.render(<Markdown text={draft} />));
    expect(host.querySelector("code")?.textContent?.trim()).toBe(flow);
    const text = [draft, "~~~", "", "~~~mermaid", graph, "~~~", "", "~~~mermaid", "sequenceDiagram", "A->>B: Hello", "~~~"].join("\n");
    await act(async () => root.render(<Markdown text={text} />));
    await act(vi.dynamicImportSettled);
    await vi.waitFor(() => expect(host.querySelectorAll("img")).toHaveLength(3), { timeout: 3000 });
    const [horizontal, vertical] = host.querySelectorAll("img");
    await Promise.all([horizontal.decode(), vertical.decode()]);
    expect(horizontal.naturalWidth).toBeGreaterThan(horizontal.naturalHeight);
    expect(vertical.naturalHeight).toBeGreaterThan(vertical.naturalWidth);
    const svg = decodeURIComponent(horizontal.src.split(",")[1]);
    expect(svg).toContain("开始");
    expect(svg).toContain("结束");
    await act(async () => userEvent.click(host.querySelector(".settings-segmented button")!));
    expect(host.querySelector("code")?.textContent?.trim()).toBe(flow);
    expect(vertical.clientWidth).toBeGreaterThan(0);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it("recognizes unlabelled flowcharts, preserves other code and keeps links inert", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const flow = 'flowchart LR\nA[Start] --> B[End]\nclick A "https://example.invalid"';
  const configured = "%%{init: { 'securityLevel': 'loose' }}%%\n" + flow;
  const broken = "flowchart LR\nA --> B[";
  const text = ["~~~text", flow, "~~~", "~~~mermaid", configured, "~~~", "~~~mermaid", broken, "~~~", "~~~", flow, "~~~"].join("\n");
  try {
    await act(async () => root.render(<Markdown text={text} />));
    await act(vi.dynamicImportSettled);
    await vi.waitFor(() => expect(host.querySelector(".md > :last-child img")).toBeTruthy());
    expect([...host.querySelectorAll("code")].map(el => el.textContent?.trim())).toEqual([flow, configured, broken]);
    const svg = decodeURIComponent(host.querySelector("img")!.src.split(",")[1]);
    const doc = new DOMParser().parseFromString(svg, "image/svg+xml");
    expect(doc.querySelector("text")).toBeTruthy();
    expect(doc.querySelector("a, script, image, foreignObject, [onclick], [onload]")).toBeNull();
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it.each([
  ["sequenceDiagram", Array(50).fill("A->>B: Example").join("\n")],
  ["flowchart LR", "A[Start] --> B[Step 1] --> C[Step 2] --> D[Step 3] --> E[Step 4] --> F[Step 5] --> G[Step 6] --> H[End]"],
])("fits a long %s, zooms it and exports the whole image as a PNG", async (header, body) => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const save = vi.spyOn(api, "exportDiagram").mockResolvedValue(undefined);
  const text = ["~~~mermaid", header, body, "~~~"].join("\n");
  try {
    await act(async () => root.render(<Markdown text={text} />));
    await act(vi.dynamicImportSettled);
    await vi.waitFor(() => expect(host.querySelector("img")?.naturalWidth).toBeGreaterThan(0));
    const image = host.querySelector("img")!;
    await act(async () => userEvent.click(image));
    const dialog = document.querySelector<HTMLElement>(".diagram-dialog")!;
    const enlarged = dialog.querySelector("img")!;
    await enlarged.decode();
    const viewport = dialog.querySelector<HTMLElement>(".diagram-viewport")!;
    const fit = enlarged.clientHeight;
    expect(fit).toBeLessThanOrEqual(viewport.clientHeight + 1);
    expect(enlarged.clientWidth).toBeLessThanOrEqual(viewport.clientWidth + 1);
    await act(async () => userEvent.click(dialog.querySelector('[title="Zoom in"]')!));
    expect(enlarged.clientHeight).toBeGreaterThan(fit);
    await act(async () => userEvent.click(dialog.querySelector('[title="Fit to window"]')!));
    expect(enlarged.clientHeight).toBe(fit);
    await act(async () => {
      await userEvent.click(dialog.querySelector('[title="Download PNG"]')!);
      await vi.waitFor(() => expect(save).toHaveBeenCalledOnce());
    });
    const bytes = save.mock.calls[0][0];
    expect([...bytes.slice(0, 8)]).toEqual([137, 80, 78, 71, 13, 10, 26, 10]);
    const png = new DataView(bytes.buffer);
    expect(png.getUint32(16)).toBe(image.naturalWidth * 2);
    expect(png.getUint32(20)).toBe(image.naturalHeight * 2);
    const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
    const ctx = document.createElement("canvas").getContext("2d")!;
    const sampleHeight = Math.min(bitmap.height, 150);
    ctx.drawImage(bitmap, 0, bitmap.height - sampleHeight, bitmap.width, sampleHeight, 0, 0, 300, 150);
    bitmap.close();
    const pixels = ctx.getImageData(0, 0, 300, 150).data;
    expect(new Set(new Uint32Array(pixels.buffer)).size).toBeGreaterThan(1);
    await act(async () => userEvent.keyboard("{Escape}"));
    expect(document.querySelector(".diagram-dialog")).toBeNull();
    expect(host.querySelector("img")).toBe(image);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.restoreAllMocks();
  }
});
