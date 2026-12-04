import { definePlugin } from "@duolo/plugin";

// One shared note. The user lets a task read or write it by running "Allow this task to read / write the
// note" from that task (⌘K); agents then use the two tools.
const NOTE = "note";

export default definePlugin({
  activate(duolo) {
    async function allow(task, level) {
      if (task == null) return;
      const found = (await duolo.overview()).tasks.find((t) => t.id === task);
      if (found) await duolo.grants.set({ project: found.project, task, resource: NOTE, level });
    }
    duolo.commands.register("allow-read", ({ task }) => allow(task, "read"));
    duolo.commands.register("allow-write", ({ task }) => allow(task, "write"));

    duolo.tools.register("notes_read", async ({ grants }) => {
      if (!grants[NOTE]) throw new Error("This task may not read the note. Run “Allow this task to read the note” in it.");
      return (await duolo.storage.get(NOTE)) ?? "";
    });
    duolo.tools.register("notes_append", async ({ grants, arguments: { line } }) => {
      if (grants[NOTE] !== "write") throw new Error("This task may not change the note. Run “Allow this task to write the note” in it.");
      const text = ((await duolo.storage.get(NOTE)) ?? "") + `${line}\n`;
      await duolo.storage.set(NOTE, text);
      return text;
    });
  },
});
