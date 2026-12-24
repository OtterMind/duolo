import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type AccountUsage, type AgentAccount } from "../lib/api";
import { AccountPicker } from "./AccountPicker";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const account = (id: string, email: string, chosen = false): AgentAccount => ({
  id,
  source: id === "" ? "default" : "duolo",
  email,
  signedIn: true,
  chosen,
});

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  clearMocks();
  vi.restoreAllMocks();
});

async function render(accounts: AgentAccount[], value: string | null) {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentAccounts").mockResolvedValue(accounts);
  vi.spyOn(api, "agentUsage").mockResolvedValue([]);
  const picks: (string | null)[] = [];
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root!.render(<AccountPicker agent="toy" value={value} onPick={(id) => picks.push(id)} />));
  return picks;
}

describe("AccountPicker", () => {
  it("is left out with only one account", async () => {
    await render([account("", "a@x.dev", true)], null);
    expect(document.querySelector(".account-picker")).toBeNull();
  });

  it("starts on Auto and picks an account or Auto", async () => {
    const picks = await render([account("", "a@x.dev", true), account("/acc/2", "b@x.dev")], null);
    const chip = document.querySelector<HTMLButtonElement>(".account-picker .chip")!;
    expect(chip.textContent).toContain("Auto");
    act(() => chip.click());
    const items = [...document.querySelectorAll<HTMLButtonElement>(".account-picker .menu-item")];
    expect(items.map((i) => i.textContent)).toEqual([
      expect.stringContaining("a@x.dev"),
      expect.stringContaining("a@x.dev"),
      expect.stringContaining("b@x.dev"),
    ]);
    act(() => items[2].click());
    act(() => document.querySelector<HTMLButtonElement>(".account-picker .chip")!.click());
    act(() => document.querySelectorAll<HTMLButtonElement>(".account-picker .menu-item")[0].click());
    expect(picks).toEqual(["/acc/2", null]);
  });

  it("offers none of the previous agent's accounts while the new one's are read", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    let answer: (list: AgentAccount[]) => void = () => {};
    vi.spyOn(api, "agentAccounts").mockImplementation((agent) =>
      agent === "alpha"
        ? Promise.resolve([account("", "a@x.dev", true), account("/acc/alpha/2", "b@x.dev")])
        : new Promise((resolve) => (answer = resolve)),
    );
    vi.spyOn(api, "agentUsage").mockResolvedValue([]);
    const picks: (string | null)[] = [];
    const show = (agent: string) => root!.render(<AccountPicker agent={agent} value={null} onPick={(id) => picks.push(id)} />);
    root = createRoot(document.body.appendChild(document.createElement("div")));
    await act(async () => show("alpha"));
    expect(document.querySelector(".account-picker")).not.toBeNull();
    await act(async () => show("beta"));
    expect(document.querySelector(".account-picker")).toBeNull();
    await act(async () => answer([account("", "c@x.dev", true), account("/acc/beta/2", "d@x.dev")]));
    act(() => document.querySelector<HTMLButtonElement>(".account-picker .chip")!.click());
    act(() => document.querySelectorAll<HTMLButtonElement>(".account-picker .menu-item")[2].click());
    expect(picks).toEqual(["/acc/beta/2"]);
  });

  it("shows none of the previous agent's usage next to the new one's accounts", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const used = (agent: string, percent: number): AccountUsage => ({
      agent,
      account: "",
      source: "default",
      email: "",
      plan: null,
      renewsAt: null,
      windows: [{ minutes: 300, model: null, percent, resetsAt: null, level: "normal", runsOutAt: null }],
      extra: null,
      resetCredits: null,
      checkedAt: 1,
      problem: null,
    });
    vi.spyOn(api, "agentAccounts").mockResolvedValue([account("", "a@x.dev", true), account("/acc/2", "b@x.dev")]);
    let answer: (rows: AccountUsage[]) => void = () => {};
    vi.spyOn(api, "agentUsage").mockImplementation((agent) =>
      agent === "alpha" ? Promise.resolve([used("alpha", 97)]) : new Promise((resolve) => (answer = resolve)),
    );
    const show = (agent: string) => root!.render(<AccountPicker agent={agent} value={null} onPick={() => {}} />);
    root = createRoot(document.body.appendChild(document.createElement("div")));
    await act(async () => show("alpha"));
    await act(async () => show("beta"));
    act(() => document.querySelector<HTMLButtonElement>(".account-picker .chip")!.click());
    const menu = () => document.querySelector(".account-picker .menu-list")!.textContent;
    expect(menu()).not.toContain("97%");
    await act(async () => answer([used("beta", 3)]));
    expect(menu()).toContain("3%");
  });

  it("names the chosen account", async () => {
    await render([account("", "a@x.dev", true), account("/acc/2", "b@x.dev")], "/acc/2");
    expect(document.querySelector(".account-picker .chip")!.textContent).toContain("b@x.dev");
  });

  it("deduplicates shared model prefixes and prevents long quota text from crushing the email", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    vi.spyOn(api, "agentAccounts").mockResolvedValue([
      account("", "alice.developer.longname@company.example.com", true),
      account("/acc/2", "bob.architect.longname@company.example.com"),
    ]);
    const rows: AccountUsage[] = [
      {
        agent: "pool-windows",
        account: "",
        source: "default",
        email: "alice.developer.longname@company.example.com",
        plan: null,
        renewsAt: null,
        windows: [
          { minutes: 300, model: "Claude & GPT", percent: 27, resetsAt: null, level: "normal", runsOutAt: null },
          { minutes: 10080, model: "Claude & GPT", percent: 19, resetsAt: null, level: "normal", runsOutAt: null },
        ],
        extra: null,
        resetCredits: null,
        checkedAt: 1,
        problem: null,
      },
      {
        agent: "pool-windows",
        account: "/acc/2",
        source: "duolo",
        email: "bob.architect.longname@company.example.com",
        plan: null,
        renewsAt: null,
        windows: [
          { minutes: 1440, model: "2.5 Flash Lite", percent: 42, resetsAt: null, level: "normal", runsOutAt: null },
          { minutes: 10080, model: "3.1 Pro", percent: 68, resetsAt: null, level: "normal", runsOutAt: null },
        ],
        extra: null,
        resetCredits: null,
        checkedAt: 1,
        problem: null,
      },
    ];
    vi.spyOn(api, "agentUsage").mockResolvedValue(rows);
    root = createRoot(document.body.appendChild(document.createElement("div")));
    await act(async () => root!.render(<AccountPicker agent="pool-windows" value={null} onPick={() => {}} />));
    act(() => document.querySelector<HTMLButtonElement>(".account-picker .chip")!.click());

    const items = [...document.querySelectorAll<HTMLButtonElement>(".account-picker .account-picker-item")];
    expect(items).toHaveLength(2);
    const firstUsage = items[0].querySelector<HTMLElement>(".account-picker-usage")!;
    expect(firstUsage.textContent).toBe("Claude & GPT 5h 27% · 7d 19%");
    expect(firstUsage.title).toBe("Claude & GPT 5h 27% · 7d 19%");

    const secondUsage = items[1].querySelector<HTMLElement>(".account-picker-usage")!;
    expect(secondUsage.textContent).toBe("2.5 Flash Lite 1d 42% · 3.1 Pro 7d 68%");
    expect(secondUsage.title).toBe("2.5 Flash Lite 1d 42% · 3.1 Pro 7d 68%");

    for (const item of items) {
      const itemRect = item.getBoundingClientRect();
      const nameRect = item.querySelector<HTMLElement>(".account-picker-name")!.getBoundingClientRect();
      const usageRect = item.querySelector<HTMLElement>(".account-picker-usage")!.getBoundingClientRect();
      expect(nameRect.width).toBeGreaterThan(80);
      expect(nameRect.right).toBeLessThanOrEqual(usageRect.left + 0.5);
      expect(usageRect.right).toBeLessThanOrEqual(itemRect.right + 0.5);
    }
  });
});
