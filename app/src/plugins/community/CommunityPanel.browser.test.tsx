import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { userEvent } from "@vitest/browser/context";
import { afterEach, expect, it } from "vitest";

import "../../styles.css";
import type { PanelContext } from "../../ui";
import type { Message, Status } from "./api";
import { CommunityPanel } from "./CommunityPanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

const ROOM = "6a2277c9-5d28-46bd-b114-f5c71f0667d8";

function message(seq: number, body: string, extra: Partial<Message> = {}): Message {
  return {
    id: `00000000-0000-4000-8000-${String(seq).padStart(12, "0")}`, seq, body, kind: "user", author: "alex",
    authorName: "Alex", authorAvatar: null, attachments: [], mine: false, deleted: false, replyTo: null, clientId: null,
    createdAt: new Date(Date.now() - (10 - seq) * 60_000).toISOString(), ...extra,
  };
}

/** An account on ReadmeX; its id is the name's unless given. */
function person(username: string, displayName: string | null = null, id = `id-${username}`): NonNullable<Status["user"]> {
  return { id, username, displayName, avatarUrl: null };
}

/** The plugin's side: a community with a few messages, signed in as `user` (joined) or as a guest. Records what
 *  was sent, read and opened; a sent message comes back on the next look for new ones. `on` changes how a command
 *  answers, for a test. */
function plugin(user: Status["user"], on: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  const sent: Record<string, string>[] = [];
  const read: number[] = [];
  const opened: string[] = [];
  const state = {
    user, community: "duolo", email: null as string | null, incoming: [] as Message[], latest: [] as Message[],
    browser: { state: "idle" } as { state: string; error?: string },
    providers: ["github", "google"],
    flow: 0,
  };
  state.latest = [
    message(1, "Welcome to Duolo's community 👋"),
    message(2, "Docs are at https://github.com/OtterMind/duolo, have a look."),
    message(3, "@Readmex what's new today?", { author: "sam", authorName: "Sam" }),
    message(4, "Three things stood out today: a new open model, an agent SDK and a coding benchmark.", { kind: "ai", author: null, authorName: "Readmex", replyTo: message(3, "").id }),
  ];
  const status = () => ({ user: state.user, community: state.community, origin: "https://readmex.ai", email: state.email });
  const answer = async (name: string, a: Record<string, unknown>): Promise<unknown> => {
    switch (name) {
      case "status":
        return status();
      case "sendCode":
        state.email = String(a.email);
        return null;
      case "signInWithCode":
        state.user = person(String(a.email).split("@")[0]);
        return status();
      case "browserSignIn":
        state.browser = { state: "waiting" };
        return { url: `https://readmex.ai/native-auth?platform=duolo&provider=${a.provider}`, flow: ++state.flow };
      case "browserState":
        return state.browser;
      case "providers":
        return { providers: state.providers };
      case "cancelSignIn": {
        if (a.flow !== undefined && a.flow !== state.flow) return { state: "idle" };
        const was = state.browser;
        state.browser = { state: "idle" };
        return was;
      }
      case "signOut":
        state.user = null;
        return status();
      case "setCommunity":
        state.community = String(a.community);
        return status();
      case "room": {
        const name = state.community[0].toUpperCase() + state.community.slice(1);
        return {
          room: { id: ROOM, title: name },
          community: { slug: state.community, name, iconUrl: null, members: 3, joined: !!state.user },
        };
      }
      case "messages": {
        if (a.after === undefined) {
          const last = state.latest[state.latest.length - 1]?.seq ?? 0;
          return { messages: state.latest, hasMore: false, cursor: last, canPost: !!state.user, ai: true };
        }
        const page = { messages: state.incoming, hasMore: false, cursor: Number(a.after) + state.incoming.length, canPost: !!state.user, ai: true };
        state.incoming = [];
        return page;
      }
      case "send":
        sent.push(a as Record<string, string>);
        state.incoming = [message(5, String(a.body), { mine: true, clientId: String(a.clientId), author: state.user?.username ?? "", authorName: state.user?.displayName ?? "" })];
        return { id: state.incoming[0].id, seq: 5 };
      case "read":
        read.push(Number(a.seq));
        return null;
      case "headlines":
        return { headlines: [
          { id: "1", title: "A new open model tops the coding charts", source: "TechRadar", url: "https://readmex.ai/story/a-new-open-model" },
          { id: "2", title: "Agents get a shared tool protocol", source: null, url: "https://readmex.ai/story/agents-protocol" },
          { id: "3", title: "A chip maker raises its forecast", source: "Bloomberg", url: "https://readmex.ai/story/chip-forecast" },
          { id: "4", title: "A browser ships an AI side panel", source: null, url: "https://readmex.ai/story/browser-panel" },
        ] };
      default:
        return undefined;
    }
  };
  const ctx: PanelContext = {
    plugin: "duolo.community",
    call: async (method: string, params: unknown) => {
      if (method === "url/open") opened.push((params as { url: string }).url);
      return undefined as never;
    },
    run: async () => undefined as never,
    command: async (name: string, args?: unknown) => {
      const a = (args ?? {}) as Record<string, unknown>;
      return ((await on[name]?.(a)) ?? (await answer(name, a))) as never;
    },
  };
  return { ctx, sent, read, opened, state };
}

/** What the plugin answers when ReadmeX no longer knows the session. */
const signedOut = { code: "plain", message: "Your ReadmeX sign-in has ended. Sign in again." };

async function show(ctx: PanelContext) {
  const host = document.body.appendChild(document.createElement("div"));
  host.className = "dock";
  host.style.cssText = "width: 380px; height: 640px; display: flex;";
  root = createRoot(host);
  await act(async () => root!.render(<CommunityPanel ctx={ctx} onDone={() => {}} />));
  // The panel opens on the tab it showed last, in an earlier test too.
  const chat = document.querySelector<HTMLButtonElement>(".community-tabs button")!;
  if (chat.getAttribute("aria-selected") !== "true") await userEvent.click(chat);
}

const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 50)));
const $ = <T extends Element = HTMLElement>(selector: string) => document.querySelector<T>(selector);
const buttons = (selector: string) => [...document.querySelectorAll<HTMLButtonElement>(selector)];
/** Looks for new messages now, as when the window comes back to the front. */
const lookNow = async () => {
  await act(async () => document.dispatchEvent(new Event("visibilitychange")));
  await settle();
};
const openSettings = () => userEvent.click(buttons(".community-head-actions button").find((b) => b.getAttribute("aria-expanded") !== null)!);
const openSignIn = () =>
  userEvent.click(buttons(".community-settings .btn").find((b) => b.textContent === "Sign in") ?? $<HTMLButtonElement>(".community-gate .btn")!);
/** Signs in with a code mailed to `email`. */
async function signIn(email: string) {
  await openSignIn();
  await userEvent.clear($("input[type=email]")!);
  await userEvent.type($("input[type=email]")!, email);
  await userEvent.click($<HTMLButtonElement>(".community-signin button[type=submit]")!);
  await settle();
  // Six digits sign in by themselves.
  await userEvent.type($("input[autocomplete=one-time-code]")!, "123456");
  await settle();
}
/** Waits for the panel to ask whether the browser came back. */
const browserLook = () => act(() => new Promise((resolve) => setTimeout(resolve, 1100)));

it("lets a guest read the group and asks them to sign in to write", async () => {
  const { ctx, opened } = plugin(null);
  await show(ctx);
  await settle();
  expect(document.body.textContent).toContain("Welcome to Duolo's community");
  expect(document.querySelector(".community-tab-name")?.textContent).toBe("Duolo");
  // The AI's answer quotes what it answers.
  expect(document.querySelector(".is-ai .community-quote")?.textContent).toContain("Sam");
  expect(document.querySelector("textarea")).toBeNull();
  expect(document.querySelector(".community-gate")?.textContent).toContain("Sign in");
  // A link in a message opens in the browser.
  const link = [...document.querySelectorAll<HTMLButtonElement>(".community-text .community-link")][0];
  await userEvent.click(link);
  expect(opened).toEqual(["https://github.com/OtterMind/duolo"]);

  await userEvent.click(document.querySelector<HTMLButtonElement>(".community-gate .btn")!);
  expect(document.querySelector(".community-signin")).not.toBeNull();
});

it("sends a message once and shows it when ReadmeX has it", async () => {
  const { ctx, sent } = plugin(person("me", "Me"));
  await show(ctx);
  await settle();
  const input = document.querySelector("textarea")!;
  await userEvent.type(input, "Hello from Duolo{Enter}");
  await settle();
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({ room: ROOM, body: "Hello from Duolo", replyTo: null });
  expect(sent[0].clientId).toMatch(/^[0-9a-f-]{36}$/);
  expect(input.value).toBe("");
  expect(document.querySelector(".is-pending")).toBeNull();
  expect([...document.querySelectorAll(".community-msg.mine")].map((m) => m.textContent)).toEqual([
    expect.stringContaining("Hello from Duolo"),
  ]);
});

it("lists the AI headlines and opens one on ReadmeX", async () => {
  const { ctx, opened } = plugin(null);
  await show(ctx);
  await userEvent.click(document.querySelectorAll<HTMLButtonElement>(".community-tabs button")[1]);
  await settle();
  const items = document.querySelectorAll<HTMLButtonElement>(".community-news-item");
  expect(items).toHaveLength(4);
  // The top three's numbers are red, each lighter than the one before; the rest aren't.
  const red = getComputedStyle(document.documentElement).getPropertyValue("--danger-rgb").trim();
  const ranks = [...document.querySelectorAll(".community-news-rank")].map((r) => getComputedStyle(r).color);
  expect(ranks[0]).toBe(`rgb(${red})`);
  expect(new Set(ranks.slice(0, 3)).size).toBe(3);
  expect(ranks[3]).not.toContain(red);
  await userEvent.click(items[0]);
  expect(opened).toEqual(["https://readmex.ai/story/a-new-open-model"]);
});

it("keeps a draft and an unsent message to their account", async () => {
  const fake = plugin(person("alice", "Alice"), {
    send: () => Promise.reject({ code: "plain", message: "ReadmeX couldn't do that" }),
  });
  await show(fake.ctx);
  await settle();
  await userEvent.type($("textarea")!, "Not ready yet{Enter}");
  await settle();
  expect($(".community-msg.is-failed")?.textContent).toContain("Not ready yet");
  await userEvent.type($("textarea")!, "Alice's private draft");

  // To the headlines and back: the failed one is still there to try again, and the draft.
  await userEvent.click(buttons(".community-tabs button")[1]);
  await settle();
  await userEvent.click(buttons(".community-tabs button")[0]);
  await settle();
  expect($(".community-msg.is-failed")?.textContent).toContain("Not ready yet");
  expect($<HTMLTextAreaElement>("textarea")!.value).toBe("Alice's private draft");

  // Alice signs out and Bob in: none of it is his.
  await openSettings();
  await userEvent.click(buttons(".community-settings .btn").find((b) => b.textContent === "Sign out")!);
  await settle();
  expect($(".community-gate")).not.toBeNull();
  await signIn("bob@example.com");
  expect($<HTMLTextAreaElement>("textarea")!.value).toBe("");
  expect($(".community-msg.is-pending")).toBeNull();
});

it("shows the sign-in again when the session ends while looking for messages", async () => {
  const fake = plugin(person("bob", "Bob"));
  await show(fake.ctx);
  await settle();
  expect($("textarea")).not.toBeNull();
  // ReadmeX forgot the session: the plugin dropped it and says so once; as a guest, reading works again.
  fake.state.user = null;
  let told = false;
  fake.ctx.command = ((orig) => async (name: string, args?: unknown) => {
    if (name === "messages" && !told) {
      told = true;
      throw signedOut;
    }
    return orig(name, args);
  })(fake.ctx.command) as PanelContext["command"];
  await lookNow();
  await settle();
  expect($("textarea")).toBeNull();
  expect($(".community-gate")?.textContent).toContain("Sign in");
});

it("reads new messages only once the list is back at the bottom", async () => {
  const fake = plugin(person("bob", "Bob"));
  fake.state.latest = Array.from({ length: 40 }, (_, i) => message(i + 1, `Message ${i + 1}`, { author: `u${i}` }));
  await show(fake.ctx);
  await settle();
  expect(fake.read).toEqual([40]);
  const list = $(".community-list")!;
  list.scrollTop = 0;
  await act(async () => list.dispatchEvent(new Event("scroll")));
  fake.state.incoming = [message(41, "While you were reading")];
  await lookNow();
  expect(document.body.textContent).toContain("While you were reading");
  expect(fake.read).toEqual([40]);
  list.scrollTop = list.scrollHeight;
  await act(async () => list.dispatchEvent(new Event("scroll")));
  await settle();
  expect(fake.read).toEqual([40, 41]);
});

it("names the community shown, not one it moved away from", async () => {
  let release = () => {};
  const late = new Promise<void>((resolve) => (release = resolve));
  const fake = plugin(null, {
    // The first community's messages come late.
    messages: async (a) => (a.after === undefined && fake.state.community === "duolo" ? late.then(() => undefined) : undefined),
  });
  await show(fake.ctx);
  await settle();
  await openSettings();
  const input = $<HTMLInputElement>(".community-settings input")!;
  await userEvent.clear(input);
  await userEvent.type(input, "agents{Enter}");
  await settle();
  expect($(".community-tab-name")?.textContent).toBe("Agents");
  await act(async () => release());
  await settle();
  expect($(".community-tab-name")?.textContent).toBe("Agents");
});

it("shows the sign-in again when marking read finds the session ended", async () => {
  const fake = plugin(person("bob", "Bob"), {
    read: () => {
      fake.state.user = null;
      throw signedOut;
    },
  });
  await show(fake.ctx);
  await settle();
  await settle();
  expect($("textarea")).toBeNull();
  expect($(".community-gate")?.textContent).toContain("Sign in");
});

it("keeps a sign-in being answered while the headlines show", async () => {
  let release = () => {};
  const answered = new Promise<void>((resolve) => (release = resolve));
  const fake = plugin(null, { signInWithCode: () => answered.then(() => undefined) });
  await show(fake.ctx);
  await settle();
  await signIn("bob@example.com");
  await userEvent.click(buttons(".community-tabs button")[1]);
  await settle();
  await userEvent.click(buttons(".community-tabs button")[0]);
  await settle();
  // Back to the form: still waiting, and it can't be cancelled or sent again.
  expect(buttons(".community-signin .btn").every((b) => b.disabled)).toBe(true);
  await act(async () => release());
  await settle();
  expect($("textarea")).not.toBeNull();
});

it("drops a message sent once ReadmeX has it, even off the latest page", async () => {
  const fake = plugin(person("bob", "Bob"), {
    // ReadmeX has it at 5; it isn't looked for before the panel moves away.
    send: (a) => {
      fake.sent.push(a as Record<string, string>);
      return { id: message(5, "").id, seq: 5 };
    },
  });
  await show(fake.ctx);
  await settle();
  await userEvent.type($("textarea")!, "Hello{Enter}");
  await settle();
  await userEvent.click(buttons(".community-tabs button")[1]);
  await settle();
  // Many more came meanwhile: the latest page starts after it.
  fake.state.latest = Array.from({ length: 5 }, (_, i) => message(i + 6, `Later ${i + 6}`));
  await userEvent.click(buttons(".community-tabs button")[0]);
  await settle();
  expect($(".community-msg.is-pending")).toBeNull();
});

it("stops loading pictures nobody can see", async () => {
  const asked: number[] = [];
  const picture = (seq: number) =>
    message(seq, "", { attachments: [{ id: `00000000-0000-4000-9000-${String(seq).padStart(12, "0")}`, name: "a.png", mime: "image/png", kind: "image", size: 9 }] });
  const fake = plugin(null, {
    attachment: async (a) => {
      asked.push(Number(a.part));
      await new Promise((resolve) => setTimeout(resolve, 30));
      return { mime: "image/png", parts: 3, data: "" };
    },
  });
  fake.state.latest = [picture(1), picture(2), picture(3)];
  await show(fake.ctx);
  await act(async () => new Promise((resolve) => setTimeout(resolve, 10)));
  act(() => root?.unmount());
  root = null;
  await act(async () => new Promise((resolve) => setTimeout(resolve, 200)));
  // The part being asked for when the panel closed, and nothing after it.
  expect(asked).toEqual([0]);
});

it("ignores who was signed in by the time a closed panel hears", async () => {
  let release = () => {};
  const late = new Promise<void>((resolve) => (release = resolve));
  const first = plugin(person("bob", "Bob"), { status: () => late.then(() => undefined) });
  await show(first.ctx);
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  const downloaded: string[] = [];
  const second = plugin(person("alice", "Alice"), {
    attachment: (a) => {
      downloaded.push(String(a.id));
      return { mime: "image/png", parts: 1, data: "" };
    },
  });
  const id = "00000000-0000-4000-9000-000000000101";
  second.state.latest = [message(1, "", { attachments: [{ id, name: "a.png", mime: "image/png", kind: "image", size: 9 }] })];
  await show(second.ctx);
  await settle();
  expect(downloaded).toEqual([id]);
  await act(async () => release());
  await settle();
  // Still Alice's: her picture isn't downloaded again.
  await userEvent.click(buttons(".community-tabs button")[1]);
  await settle();
  await userEvent.click(buttons(".community-tabs button")[0]);
  await settle();
  expect($(".community-picture")).not.toBeNull();
  expect(downloaded).toEqual([id]);
});

it("reads what came while the window was behind once it is in front", async () => {
  const fake = plugin(person("bob", "Bob"));
  let hidden = false;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  try {
    await show(fake.ctx);
    await settle();
    expect(fake.read).toEqual([4]);
    // One more look is on its way when the window goes behind; it brings a message.
    fake.state.incoming = [message(5, "While away")];
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      hidden = true;
    });
    await settle();
    expect(document.body.textContent).toContain("While away");
    expect(fake.read).toEqual([4]);
    hidden = false;
    await lookNow();
    expect(fake.read).toEqual([4, 5]);
  } finally {
    delete (document as { hidden?: boolean }).hidden;
  }
});

it("keeps a message that failed when the session ended, for the same account", async () => {
  const fake = plugin(person("bob", "Bob"), {
    send: () => {
      fake.state.user = null;
      throw signedOut;
    },
  });
  await show(fake.ctx);
  await settle();
  await userEvent.type($("textarea")!, "Still mine{Enter}");
  await settle();
  expect($(".community-gate")).not.toBeNull();
  await signIn("bob@example.com");
  expect($(".community-msg.is-failed")?.textContent).toContain("Still mine");
});

it("drops a message sent once ReadmeX says where it is, when that is in the list already", async () => {
  let release = () => {};
  const answered = new Promise<void>((resolve) => (release = resolve));
  const fake = plugin(person("dana", "Dana"), {
    send: async (a) => {
      fake.sent.push(a as Record<string, string>);
      await answered;
      return { id: message(5, "").id, seq: 5 };
    },
  });
  await show(fake.ctx);
  await settle();
  await userEvent.type($("textarea")!, "Hello{Enter}");
  await settle();
  // The panel opens again on a latest page that starts after it, and then ReadmeX answers.
  await userEvent.click(buttons(".community-tabs button")[1]);
  await settle();
  fake.state.latest = Array.from({ length: 5 }, (_, i) => message(i + 6, `Later ${i + 6}`));
  await userEvent.click(buttons(".community-tabs button")[0]);
  await settle();
  expect($(".community-msg.is-pending")).not.toBeNull();
  await act(async () => release());
  await settle();
  expect($(".community-msg.is-pending")).toBeNull();
});

it("shows a sign-in that ends after the panel closed and opened again", async () => {
  let release = () => {};
  const answered = new Promise<void>((resolve) => (release = resolve));
  const fake = plugin(null, { signInWithCode: () => answered.then(() => undefined) });
  await show(fake.ctx);
  await settle();
  await signIn("bob@example.com");
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  await show(fake.ctx);
  await settle();
  expect($("textarea")).toBeNull();
  await act(async () => release());
  await settle();
  expect($("textarea")).not.toBeNull();
});

it("shows a sign-in that ends after the community changed", async () => {
  let release = () => {};
  const answered = new Promise<void>((resolve) => (release = resolve));
  const fake = plugin(null, { signInWithCode: () => answered.then(() => undefined) });
  await show(fake.ctx);
  await settle();
  await signIn("bob@example.com");
  await openSettings();
  const input = $<HTMLInputElement>(".community-settings input")!;
  await userEvent.clear(input);
  await userEvent.type(input, "agents{Enter}");
  await settle();
  await act(async () => release());
  await settle();
  expect($(".community-tab-name")?.textContent).toBe("Agents");
  expect($("textarea")).not.toBeNull();
});

it("forgets only what the account that signed out wrote", async () => {
  const fake = plugin(person("carol", "Carol"), {
    send: () => {
      if (fake.state.user?.username !== "carol") return undefined;
      fake.state.user = null;
      throw signedOut;
    },
  });
  await show(fake.ctx);
  await settle();
  await userEvent.type($("textarea")!, "Carol unsent{Enter}");
  await settle();
  expect($(".community-gate")).not.toBeNull();
  // Alice signs in and out meanwhile.
  await signIn("alice@example.com");
  await openSettings();
  await userEvent.click(buttons(".community-settings .btn").find((b) => b.textContent === "Sign out")!);
  await settle();
  await signIn("carol@example.com");
  expect($(".community-msg.is-failed")?.textContent).toContain("Carol unsent");
});

it("reads who is signed in again when ReadmeX answers the session as a guest's", async () => {
  const fake = plugin(person("bob", "Bob"));
  await show(fake.ctx);
  await settle();
  expect($("textarea")).not.toBeNull();
  // The session ended; the group is public, so ReadmeX still answers, as to someone who can't write.
  fake.state.user = null;
  await lookNow();
  await settle();
  expect($("textarea")).toBeNull();
  expect($(".community-gate")?.textContent).toContain("Sign in");
});

it("keeps what one account wrote from another with the same name", async () => {
  const fake = plugin(person("bob", "Bob", "first"), {
    send: () => {
      fake.state.user = null;
      throw signedOut;
    },
    // That account was deleted, and someone else took the name.
    signInWithCode: () => {
      fake.state.user = person("bob", "New user", "second");
      return { user: fake.state.user, community: "duolo", origin: "https://readmex.ai" };
    },
  });
  await show(fake.ctx);
  await settle();
  await userEvent.type($("textarea")!, "Private failed text{Enter}");
  await settle();
  expect($(".community-gate")).not.toBeNull();
  await signIn("bob@example.com");
  expect($("textarea")).not.toBeNull();
  expect($(".community-msg.is-failed")).toBeNull();
});

it("shows no one signed in once a sign-out ends, after the panel closed and opened again", async () => {
  let release = () => {};
  const answered = new Promise<void>((resolve) => (release = resolve));
  const fake = plugin(person("bob", "Bob"), { signOut: () => answered.then(() => undefined) });
  await show(fake.ctx);
  await settle();
  await userEvent.type($("textarea")!, "Bob confidential draft");
  await openSettings();
  await userEvent.click(buttons(".community-settings .btn").find((b) => b.textContent === "Sign out")!);
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  await show(fake.ctx);
  await settle();
  await act(async () => release());
  await settle();
  expect($("textarea")).toBeNull();
  expect($(".community-gate")?.textContent).toContain("Sign in");
  // Bob signs in again: his draft went with the sign-out.
  await signIn("bob@example.com");
  expect($<HTMLTextAreaElement>("textarea")!.value).toBe("");
});

it("drops a message sent and deleted before it was seen", async () => {
  const fake = plugin(person("erin", "Erin"), {
    // Deleted on ReadmeX's site meanwhile: the next look brings only that.
    send: (a) => {
      fake.sent.push(a as Record<string, string>);
      fake.state.incoming = [message(5, "", { deleted: true, mine: true, clientId: String(a.clientId) })];
      return { id: message(5, "").id, seq: 5 };
    },
  });
  await show(fake.ctx);
  await settle();
  await userEvent.type($("textarea")!, "Gone soon{Enter}");
  await settle();
  await lookNow();
  expect($(".community-msg.is-pending")).toBeNull();
});

it("closes the sign-in form once someone is signed in, from an earlier panel's form", async () => {
  let release = () => {};
  const answered = new Promise<void>((resolve) => (release = resolve));
  const fake = plugin(null, { signInWithCode: (a) => (String(a.email).startsWith("bob") ? answered.then(() => undefined) : undefined) });
  await show(fake.ctx);
  await settle();
  await signIn("bob@example.com");
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  await show(fake.ctx);
  await settle();
  await userEvent.click($<HTMLButtonElement>(".community-gate .btn")!);
  await userEvent.type($("input[type=email]")!, "alice@example.com");
  await act(async () => release());
  await settle();
  expect($(".community-signin")).toBeNull();
  expect($("textarea")).not.toBeNull();
});

it("keeps a newer status over an older one that fails late", async () => {
  let release = () => {};
  const answered = new Promise<void>((resolve) => (release = resolve));
  let fail = () => {};
  const failed = new Promise<void>((_, reject) => (fail = () => reject({ code: "plain", message: "old status timed out" })));
  failed.catch(() => {});
  let asked = 0;
  const fake = plugin(person("bob", "Bob"), {
    signOut: () => answered.then(() => undefined),
    // The reopened panel's first look is slow, and fails.
    status: () => (++asked === 2 ? failed.then(() => undefined) : undefined),
  });
  await show(fake.ctx);
  await settle();
  await openSettings();
  await userEvent.click(buttons(".community-settings .btn").find((b) => b.textContent === "Sign out")!);
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  await show(fake.ctx);
  await act(async () => release());
  await settle();
  expect($(".community-gate")?.textContent).toContain("Sign in");
  await act(async () => fail());
  await settle();
  expect(document.body.textContent).not.toContain("old status timed out");
  expect($(".community-gate")?.textContent).toContain("Sign in");
});

it("doesn't keep the old community's draft when changing it fails after it was saved", async () => {
  const fake = plugin(person("finn", "Finn"), {
    setCommunity: (a) => {
      fake.state.community = String(a.community);
      throw { code: "plain", message: "ReadmeX didn't answer in time" };
    },
  });
  await show(fake.ctx);
  await settle();
  await userEvent.type($("textarea")!, "For Duolo only");
  await openSettings();
  const input = $<HTMLInputElement>(".community-settings input")!;
  await userEvent.clear(input);
  await userEvent.type(input, "agents{Enter}");
  await settle();
  await userEvent.click(buttons(".community-tabs button")[1]);
  await settle();
  await userEvent.click(buttons(".community-tabs button")[0]);
  await settle();
  expect($(".community-tab-name")?.textContent).toBe("Agents");
  expect($<HTMLTextAreaElement>("textarea")!.value).toBe("");
});

it("shows who is signed in when a sign-in fails after the session was kept", async () => {
  const fake = plugin(null, {
    signInWithCode: (a) => {
      fake.state.user = person(String(a.email).split("@")[0]);
      throw { code: "plain", message: "ReadmeX didn't answer in time" };
    },
  });
  await show(fake.ctx);
  await settle();
  await signIn("gus@example.com");
  await settle();
  expect($(".community-signin")).toBeNull();
  expect($("textarea")).not.toBeNull();
});

it("fills in the last email, mails a code and signs in with it", async () => {
  const fake = plugin(null, {
    signInWithCode: (a) => {
      if (a.code !== "246810") throw { code: "plain", message: "That code isn't right." };
      return undefined;
    },
  });
  fake.state.email = "hana@example.com";
  await show(fake.ctx);
  await settle();
  await openSignIn();
  expect($(".community-signin h3")?.textContent).toBe("Duolo community, powered by ReadmeX");
  expect($<HTMLInputElement>("input[type=email]")!.value).toBe("hana@example.com");
  expect($("input[type=password]")).toBeNull();
  await userEvent.click($<HTMLButtonElement>(".community-signin button[type=submit]")!);
  await settle();
  expect($(".community-signin")?.textContent).toContain("Code sent to hana@example.com");
  const code = () => $<HTMLInputElement>("input[autocomplete=one-time-code]")!;
  await userEvent.type(code(), "13579x1");
  await settle();
  expect($(".community-error")?.textContent).toBe("That code isn't right.");
  expect(code().value).toBe("");
  await userEvent.type(code(), "246810");
  await settle();
  expect($(".community-signin")).toBeNull();
  expect($("textarea")).not.toBeNull();
});

it("signs in with GitHub in the browser", async () => {
  const fake = plugin(null);
  await show(fake.ctx);
  await settle();
  await openSignIn();
  await userEvent.click(buttons(".community-providers button").find((b) => b.title === "Sign in with GitHub")!);
  await settle();
  expect(fake.opened).toEqual(["https://readmex.ai/native-auth?platform=duolo&provider=github"]);
  expect($(".community-signin")?.textContent).toContain("Continue in your browser");
  await browserLook();
  expect($(".community-signin")).not.toBeNull();
  // The browser comes back: the plugin kept the session.
  fake.state.user = person("ivy", "Ivy");
  fake.state.browser = { state: "done" };
  await browserLook();
  expect($(".community-signin")).toBeNull();
  expect($("textarea")).not.toBeNull();
});

it("goes back to the choices when the browser sign-in is cancelled or fails", async () => {
  const fake = plugin(null);
  await show(fake.ctx);
  await settle();
  await openSignIn();
  await userEvent.click(buttons(".community-providers button").find((b) => b.title === "Sign in with Google")!);
  await settle();
  await userEvent.click(buttons(".community-signin .btn").find((b) => b.textContent === "Cancel")!);
  await settle();
  expect(fake.state.browser).toEqual({ state: "idle" });
  expect($(".community-providers")).not.toBeNull();
  await userEvent.click(buttons(".community-providers button").find((b) => b.title === "Sign in with Google")!);
  await settle();
  fake.state.browser = { state: "failed", error: "Signing in in the browser wasn't finished. Try again." };
  await browserLook();
  expect($(".community-error")?.textContent).toBe("Signing in in the browser wasn't finished. Try again.");
  expect($(".community-providers")).not.toBeNull();
});

it("keeps waiting on the browser after the panel closed and opened again", async () => {
  const fake = plugin(null);
  await show(fake.ctx);
  await settle();
  await openSignIn();
  await userEvent.click(buttons(".community-providers button").find((b) => b.title === "Sign in with GitHub")!);
  await settle();
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  await show(fake.ctx);
  await settle();
  expect($(".community-signin")?.textContent).toContain("Continue in your browser");
  fake.state.user = person("jo", "Jo");
  fake.state.browser = { state: "done" };
  await browserLook();
  expect($("textarea")).not.toBeNull();
});

it("offers only the browser sign-ins ReadmeX has set up", async () => {
  const fake = plugin(null);
  fake.state.providers = ["google"];
  await show(fake.ctx);
  await settle();
  await openSignIn();
  await settle();
  expect(buttons(".community-providers button").map((b) => b.title)).toEqual(["Sign in with Google"]);
  // None at all: only the code.
  await userEvent.click(buttons(".community-signin .btn").find((b) => b.textContent === "Cancel")!);
  fake.state.providers = [];
  await openSignIn();
  await settle();
  expect($(".community-providers")).toBeNull();
  expect($(".community-or")).toBeNull();
  expect($("input[type=email]")).not.toBeNull();
});

it("cancels the browser sign-in when the browser can't be opened", async () => {
  const fake = plugin(null);
  fake.ctx.call = (async (method: string) => {
    if (method === "url/open") throw { code: "plain", message: "No browser to open the page in" };
    return undefined;
  }) as PanelContext["call"];
  await show(fake.ctx);
  await settle();
  await openSignIn();
  await settle();
  await userEvent.click(buttons(".community-providers button").find((b) => b.title === "Sign in with GitHub")!);
  await settle();
  expect($(".community-error")?.textContent).toBe("No browser to open the page in");
  expect(fake.state.browser).toEqual({ state: "idle" });
  expect($(".community-providers")).not.toBeNull();
});

it("joins the community shown, not one saved since, and doesn't take another's group", async () => {
  let release = () => {};
  const answered = new Promise<void>((resolve) => (release = resolve));
  const joined: string[] = [];
  const fake = plugin(person("kim", "Kim"), {
    room: () => {
      const name = fake.state.community[0].toUpperCase() + fake.state.community.slice(1);
      return {
        room: { id: ROOM, title: name },
        community: { slug: fake.state.community, name, iconUrl: null, members: 3, joined: joined.includes(fake.state.community) },
      };
    },
    join: (a) => {
      joined.push(String(a.community));
      return null;
    },
    // The change is saved; who is signed in is still being read.
    setCommunity: (a) => {
      fake.state.community = String(a.community);
      return answered.then(() => undefined);
    },
  });
  await show(fake.ctx);
  await settle();
  expect($(".community-gate")?.textContent).toContain("Join");
  await openSettings();
  const input = $<HTMLInputElement>(".community-settings input")!;
  await userEvent.clear(input);
  await userEvent.type(input, "agents{Enter}");
  await settle();
  await userEvent.click(buttons(".community-gate .btn").find((b) => b.textContent === "Join")!);
  await settle();
  expect(joined).toEqual(["duolo"]);
  // The plugin now opens Agents' group: the panel reads the status again and shows Agents, not joined.
  expect($(".community-tab-name")?.textContent).toBe("Agents");
  expect($("textarea")).toBeNull();
  await act(async () => release());
  await settle();
});

it("keeps the code sent while a new one is asked for, and when that fails", async () => {
  let sends = 0;
  const fake = plugin(null, {
    sendCode: () => {
      if (++sends > 1) throw { code: "plain", message: "Too many tries. Wait a moment and try again." };
      return undefined;
    },
  });
  await show(fake.ctx);
  await settle();
  await openSignIn();
  await userEvent.type($("input[type=email]")!, "lena@example.com");
  await userEvent.click($<HTMLButtonElement>(".community-signin button[type=submit]")!);
  await settle();
  expect($("input[autocomplete=one-time-code]")).not.toBeNull();
  // Resend: refused, but the first code still works.
  await userEvent.click($<HTMLButtonElement>(".community-signin button[type=submit]")!);
  await settle();
  expect($(".community-error")?.textContent).toBe("Too many tries. Wait a moment and try again.");
  expect($("input[autocomplete=one-time-code]")).not.toBeNull();
  await userEvent.type($("input[autocomplete=one-time-code]")!, "123456");
  await settle();
  expect($("textarea")).not.toBeNull();
});

it("shows who signed in when the browser sign-in is cancelled after it finished", async () => {
  const fake = plugin(null);
  await show(fake.ctx);
  await settle();
  await openSignIn();
  await settle();
  await userEvent.click(buttons(".community-providers button").find((b) => b.title === "Sign in with GitHub")!);
  await settle();
  // The browser came back before the panel asked; the user clicks Cancel.
  fake.state.user = person("noor", "Noor");
  fake.state.browser = { state: "done" };
  await userEvent.click(buttons(".community-signin .btn").find((b) => b.textContent === "Cancel")!);
  await settle();
  expect($(".community-signin")).toBeNull();
  expect($("textarea")).not.toBeNull();
});

it("opens a picture over the window, zooms it on a click and closes it", async () => {
  const fake = plugin(person("alice", "Alice"), { attachment: () => ({ mime: "image/png", parts: 1, data: "" }) });
  fake.state.latest = [
    message(1, "", { attachments: [{ id: "00000000-0000-4000-9000-000000000001", name: "a.png", mime: "image/png", kind: "image", size: 9 }] }),
  ];
  await show(fake.ctx);
  await settle();
  expect($(".image-viewer")).toBeNull();
  await userEvent.click($(".community-picture")!);
  await settle();
  const viewer = $(".image-viewer")!;
  expect(viewer).not.toBeNull();
  expect(viewer.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,");
  // A click on the picture itself zooms it and leaves the view open.
  await act(async () => viewer.querySelector("img")!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
  expect(viewer.className).toContain("is-zoomed");
  // A click outside it closes the view; so does Escape, once opened again.
  await act(async () => viewer.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
  expect($(".image-viewer")).toBeNull();
  await userEvent.click($(".community-picture")!);
  await settle();
  expect($(".image-viewer")).not.toBeNull();
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  expect($(".image-viewer")).toBeNull();
});

it("opens nothing for a browser sign-in cancelled while it starts", async () => {
  let release = () => {};
  const answered = new Promise<void>((resolve) => (release = resolve));
  const fake = plugin(null, { browserSignIn: () => answered.then(() => undefined) });
  await show(fake.ctx);
  await settle();
  await openSignIn();
  await settle();
  await userEvent.click(buttons(".community-providers button").find((b) => b.title === "Sign in with GitHub")!);
  await userEvent.click(buttons(".community-signin .btn").find((b) => b.textContent === "Cancel")!);
  await act(async () => release());
  await settle();
  expect(fake.opened).toEqual([]);
  expect(fake.state.browser).toEqual({ state: "idle" });
  expect($(".community-providers")).not.toBeNull();
});
