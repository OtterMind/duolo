// How files are shown, kept per place that shows them (the Files tab, the notes page).

import { useState } from "react";

import type { DocumentView } from "./api";

type Kind = NonNullable<DocumentView["preview"]>;

export interface ViewerPrefs {
  treePosition: "right" | "left";
  wordWrap: boolean;
  showWhitespace: boolean;
  scrollPastEnd: boolean;
  /** Kinds of files last shown as source rather than previewed. */
  asSource: Kind[];
  /** Kinds of files last shown as source and preview side by side. */
  asBoth: Kind[];
}

// Version 2 moved the default tree position from right to left. Older saves stored "right" along with any other
// preference, so it says nothing about what the user chose and falls back to the new default.
const VERSION = 2;

const DEFAULTS: ViewerPrefs = {
  treePosition: "left",
  wordWrap: true,
  showWhitespace: false,
  scrollPastEnd: false,
  asSource: [],
  asBoth: [],
};

function load(key: string, defaults: ViewerPrefs): ViewerPrefs {
  try {
    const raw = JSON.parse(localStorage.getItem(key) ?? "null");
    if (!raw || typeof raw !== "object") return defaults;
    const flag = (name: "wordWrap" | "showWhitespace" | "scrollPastEnd") => (typeof raw[name] === "boolean" ? raw[name] : defaults[name]);
    return {
      treePosition: raw.version === VERSION && raw.treePosition === "right" ? "right" : "left",
      wordWrap: flag("wordWrap"),
      showWhitespace: flag("showWhitespace"),
      scrollPastEnd: flag("scrollPastEnd"),
      asSource: Array.isArray(raw.asSource) ? raw.asSource : defaults.asSource,
      asBoth: Array.isArray(raw.asBoth) ? raw.asBoth : defaults.asBoth,
    };
  } catch {
    return defaults;
  }
}

export function useViewerPrefs(key: string, defaults: Partial<ViewerPrefs> = {}) {
  const [prefs, setPrefs] = useState(() => load(key, { ...DEFAULTS, ...defaults }));
  const update = (patch: Partial<ViewerPrefs>) =>
    setPrefs((prev) => {
      const next = { ...prev, ...patch };
      try {
        localStorage.setItem(key, JSON.stringify({ ...next, version: VERSION }));
      } catch {
        // Storage unavailable (private mode or quota).
      }
      return next;
    });
  return [prefs, update] as const;
}
