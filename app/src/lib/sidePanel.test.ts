import { describe, expect, it } from "vitest";

import {
  closeFiles,
  closeTab,
  dockTerminalToBottom,
  initialSidePanelState,
  isShellTab,
  keepFile,
  openFileTab,
  openTab,
  pickFile,
  pluginActionId,
  pluginTabId,
  reconcileShellTabs,
  renameFiles,
  resolveTerminalTab,
  shellAgentId,
  shellTabId,
  toggleExpand,
  togglePanel,
  toggleTab,
  undockTerminalToSide,
} from "./sidePanel";

describe("sidePanel state", () => {
  it("opens, switches, and closes tabs down to the empty launcher state", () => {
    let s = initialSidePanelState();
    expect(s).toEqual({ open: false, expanded: false, tabs: [], active: null, terminalDocked: false });

    s = openTab(s, "changes");
    expect(s.open).toBe(true);
    expect(s.tabs).toEqual(["changes"]);
    expect(s.active).toBe("changes");

    s = openTab(s, "files");
    expect(s.tabs).toEqual(["changes", "files"]);
    expect(s.active).toBe("files");

    // Re-opening an already open tab keeps tab order and activates it.
    s = openTab(s, "changes");
    expect(s.tabs).toEqual(["changes", "files"]);
    expect(s.active).toBe("changes");

    // Closing the active tab activates its neighbor; closing the last tab shows empty launcher.
    s = closeTab(s, "changes");
    expect(s.tabs).toEqual(["files"]);
    expect(s.active).toBe("files");

    s = closeTab(s, "files");
    expect(s.open).toBe(true);
    expect(s.tabs).toEqual([]);
    expect(s.active).toBeNull();
  });

  it("toggles a tab closed when already active and reopens without losing other tabs", () => {
    let s = openTab(openTab(initialSidePanelState(), "changes"), "files");
    s = toggleTab(s, "files");
    expect(s.open).toBe(false);
    expect(s.tabs).toEqual(["changes", "files"]);

    s = togglePanel(s);
    expect(s.open).toBe(true);
    expect(s.active).toBe("files");
  });

  it("docks multiple shell tabs to bottom and undocks back as top-level tabs", () => {
    let s = openTab(openTab(openTab(initialSidePanelState(), "changes"), shellTabId(1)), shellTabId(2));
    expect(isShellTab(shellTabId(1))).toBe(true);
    expect(shellAgentId(shellTabId(2))).toBe(2);

    s = dockTerminalToBottom(s);
    expect(s.terminalDocked).toBe(true);
    expect(s.tabs).toEqual(["changes"]);
    expect(s.active).toBe("changes");

    s = undockTerminalToSide(s, [1, 2], 1);
    expect(s.terminalDocked).toBe(false);
    expect(s.tabs).toEqual(["changes", "shell:1", "shell:2"]);
    expect(s.active).toBe("shell:1");
  });

  it("reconciles pending terminal placeholder and closed shell tabs", () => {
    let s = openTab(initialSidePanelState(), "terminal");
    s = reconcileShellTabs(s, [7]);
    expect(s.tabs).toEqual(["shell:7"]);
    expect(s.active).toBe("shell:7");

    s = openTab(s, shellTabId(8));
    s = reconcileShellTabs(s, [7]);
    expect(s.tabs).toEqual(["shell:7"]);
    expect(s.active).toBe("shell:7");
  });

  it("promotes pending terminal placeholder on success and removes it on failure", () => {
    const pending = openTab(openTab(initialSidePanelState(), "files"), "terminal");
    const ok = resolveTerminalTab(pending, 42);
    expect(ok.tabs).toEqual(["files", "shell:42"]);
    expect(ok.active).toBe("shell:42");

    const failed = resolveTerminalTab(pending, undefined);
    expect(failed.tabs).toEqual(["files"]);
    expect(failed.active).toBe("files");
  });

  it("toggles width expansion and round-trips plugin tab ids", () => {
    const s = toggleExpand(initialSidePanelState());
    expect(s.expanded).toBe(true);
    expect(toggleExpand(s).expanded).toBe(false);

    const pid = pluginTabId("duolo.database:open");
    expect(pluginActionId(pid)).toBe("duolo.database:open");
    expect(pluginActionId("changes")).toBeNull();
  });

  it("gives each opened file a tab, replacing the one only passed through", () => {
    let s = pickFile(openTab(initialSidePanelState(), "files"), "a.ts");
    s = pickFile(s, "b.ts");
    expect(s.files).toEqual(["b.ts"]);
    s = keepFile(s, "b.ts");
    s = openFileTab(s, "src/c.ts", 4);
    expect(s.files).toEqual(["b.ts", "src/c.ts"]);
    expect(s.passing).toBe("src/c.ts");
    // Back to one that stays: the passing one is still there.
    s = pickFile(s, "b.ts");
    expect(s.files).toEqual(["b.ts", "src/c.ts"]);
    s = pickFile(s, "d.ts");
    expect(s.files).toEqual(["b.ts", "d.ts"]);
  });

  it("closes the tabs of a file or folder and shows the neighbor, and follows a rename", () => {
    let s = openTab(initialSidePanelState(), "files");
    for (const path of ["a.ts", "src/b.ts", "src/c.ts", "srcs.ts"]) s = keepFile(pickFile(s, path), path);
    s = renameFiles(pickFile(s, "src/c.ts"), "src", "lib");
    expect(s.files).toEqual(["a.ts", "lib/b.ts", "lib/c.ts", "srcs.ts"]);
    expect(s.file?.path).toBe("lib/c.ts");
    s = closeFiles(s, "lib");
    expect(s.files).toEqual(["a.ts", "srcs.ts"]);
    expect(s.file?.path).toBe("srcs.ts");
    s = closeFiles(closeFiles(s, "srcs.ts"), "a.ts");
    expect(s.files).toEqual([]);
    expect(s.file).toBeNull();
  });
});
