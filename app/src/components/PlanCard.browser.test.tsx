import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import type { Plan } from "../lib/api";
import { PlanCard } from "./PlanCard";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("expands PlanCard action preview to show complete untruncated destination and payload", async () => {
  const longDestination =
    "Ask LAN peer peer-remote-workspace-alpha-0123456789-destination-full-identifier";
  const longPayload =
    "Please inspect the authentication middleware, rate limiter configuration, webhook signature verification, and database connection pooling settings across every module without truncating after 120 characters.";

  const plan: Plan = {
    id: 42,
    title: "Ask peer about auth",
    createdAt: 1_700_000_000_000,
    items: [],
    automations: [],
    actions: [
      {
        kind: "lan.ask",
        title: longDestination,
        detail: longPayload,
        task: null,
        risk: "external",
        reason: "Confirm shared auth contract before implementing the client.",
        status: null,
        note: "",
      },
    ],
    direct: false,
    auto: false,
    agreement: null,
    conflicts: [],
    status: "proposed",
    decidedAt: null,
  };

  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);

  try {
    await act(async () =>
      root.render(
        <PlanCard
          plan={plan}
          tasks={[]}
          onOpenTask={vi.fn()}
          onRevise={vi.fn()}
          onSay={vi.fn()}
          onError={vi.fn()}
        />,
      ),
    );

    const toggle = container.querySelector<HTMLButtonElement>(".plan-detail-toggle")!;
    expect(toggle).not.toBeNull();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector(".plan-action-preview")).toBeNull();

    await act(async () => {
      toggle.click();
    });

    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    const preview = container.querySelector(".plan-action-preview")!;
    expect(preview).not.toBeNull();
    expect(preview.textContent).toContain(longDestination);
    expect(preview.textContent).toContain(longPayload);
    expect(preview.textContent).toContain("Confirm shared auth contract before implementing the client.");
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

it("shows @<peer>/<bot> in lan.ask approval summary when target bot is specified", async () => {
  const plan: Plan = {
    id: 43,
    title: "Ask peer bot",
    createdAt: 1_700_000_000_000,
    items: [],
    automations: [],
    actions: [
      {
        kind: "lan.ask",
        title: "Ask LAN peer @Workspace Beta/API Bot",
        detail: "What port does the local API server bind?",
        task: null,
        risk: "external",
        reason: "Need port before writing client config.",
        status: null,
        note: "",
      },
    ],
    direct: false,
    auto: false,
    agreement: null,
    conflicts: [],
    status: "proposed",
    decidedAt: null,
  };

  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);

  try {
    await act(async () =>
      root.render(
        <PlanCard
          plan={plan}
          tasks={[]}
          onOpenTask={vi.fn()}
          onRevise={vi.fn()}
          onSay={vi.fn()}
          onError={vi.fn()}
        />,
      ),
    );

    const summary = container.querySelector(".plan-item-title");
    expect(summary?.textContent).toContain("@Workspace Beta/API Bot");
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});
