// What a click on a file path (in a terminal, the chat or a previewed document) does: show it in the task's side panel,
// or open it in the system's default app. ⌘-click does the other one.

const KEY = "duolo.openFilesAside";

export function filesOpenAside(): boolean {
  try {
    return localStorage.getItem(KEY) !== "0";
  } catch {
    return true;
  }
}

export function setFilesOpenAside(on: boolean) {
  try {
    localStorage.setItem(KEY, on ? "1" : "0");
  } catch {
    // Storage unavailable: the default stays.
  }
}
