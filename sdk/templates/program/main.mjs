// The local SDK copy makes the generated plugin runnable offline.
import { definePlugin } from "./sdk/index.mjs";

export default definePlugin({
  activate(duolo) {
    duolo.commands.register("overview", () => duolo.overview());
    duolo.events.on("status", event => {
      duolo.log("info", JSON.stringify({ task: event.task, status: event.status }));
    });
  },
});
