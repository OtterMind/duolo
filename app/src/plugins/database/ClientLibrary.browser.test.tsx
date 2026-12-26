import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { PanelContext } from "../../ui";
import { Db } from "./DatabaseDialog";
import { AgentOfTask, ClientLibrary } from "./ClientLibrary";
import { databaseApi, type ClientStatus, type DatabaseDriver } from "./api";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const base: ClientStatus = {
  state: "missing",
  version: null,
  folder: null,
  error: "DPI-1047",
  install: { running: false, done: 0, total: 0, error: null },
  package: { version: "23.26.3", size: 136_025_314, url: "https://download.oracle.com/x.dmg" },
  setup: null,
  license: "https://example.com/license",
};
const oracle: DatabaseDriver = {
  kind: "oracle",
  name: "Oracle",
  defaultPort: 1521,
  tlsPort: null,
  parameter: ":1",
  quote: ['"', '"'],
  limit: "fetch",
  databaseOptional: false,
  client: "Oracle Instant Client",
  extensions: [],
  schemes: ["oracle"],
};

async function render(ctx: Record<string, unknown>, agent: { task: number; agent: number } | null = null) {
  const box = document.body.appendChild(document.createElement("div"));
  const root = createRoot(box);
  await act(async () =>
    root.render(
      <Db.Provider value={databaseApi(ctx as unknown as PanelContext)}>
        <AgentOfTask.Provider value={agent}>
          <ClientLibrary driver={oracle} />
        </AgentOfTask.Provider>
      </Db.Provider>,
    ),
  );
  return {
    box,
    async done() {
      await act(async () => root.unmount());
      box.remove();
    },
  };
}

it("downloads the client when it is missing, and shows the download's progress", async () => {
  let status = base;
  const command = vi.fn(async (name: string, args?: unknown) => {
    if (name === "installClient") {
      expect(args).toEqual({ kind: "oracle", from: "download" });
      status = { ...base, state: "installing", install: { running: true, done: 68_000_000, total: 136_000_000, error: null } };
    }
    return status;
  });
  const view = await render({ command });
  try {
    const download = Array.from(view.box.querySelectorAll<HTMLButtonElement>(".db-client button")).find((b) =>
      b.textContent?.includes("Download"),
    )!;
    expect(view.box.textContent).toContain("136 MB");
    await act(async () => download.click());
    expect(view.box.querySelector('[role="progressbar"]')!.getAttribute("aria-valuenow")).toBe("50");
  } finally {
    await view.done();
  }
});

it("hands the Linux setup command to the task's agent only when asked", async () => {
  const status = { ...base, setup: ["sudo dnf install -y libaio"] };
  const command = vi.fn(async () => status);
  const call = vi.fn(async () => null);
  const view = await render({ command, call }, { task: 7, agent: 0 });
  try {
    expect(view.box.querySelector("code")!.textContent).toBe("sudo dnf install -y libaio");
    expect(call).not.toHaveBeenCalled();
    const ask = view.box.querySelector<HTMLButtonElement>(".btn.primary")!;
    await act(async () => ask.click());
    expect(call).toHaveBeenCalledWith("message/send", {
      task: 7,
      agent: 0,
      text: expect.stringContaining("sudo dnf install -y libaio"),
    });
    expect(ask.disabled).toBe(true);
  } finally {
    await view.done();
  }
});

it("says nothing in a query view while the client is there", async () => {
  const command = vi.fn(async () => ({ ...base, state: "ready", version: "23.26.3.0.0", error: null }));
  const box = document.body.appendChild(document.createElement("div"));
  const root = createRoot(box);
  await act(async () =>
    root.render(
      <Db.Provider value={databaseApi({ command } as unknown as PanelContext)}>
        <ClientLibrary driver={oracle} quiet />
      </Db.Provider>,
    ),
  );
  expect(box.textContent).toBe("");
  await act(async () => root.unmount());
  box.remove();
});
