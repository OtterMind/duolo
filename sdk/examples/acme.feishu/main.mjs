import { definePlugin } from "@duolo/plugin";

export default definePlugin({
  activate(duolo) {
    async function post(text) {
      const webhook = await duolo.storage.get("webhook") ?? process.env.DUOLO_FEISHU_WEBHOOK;
      if (!webhook) {
        duolo.log("info", "webhookMissing");
        return;
      }
      const url = new URL(webhook);
      if (url.origin !== "https://open.feishu.cn" || !url.pathname.startsWith("/open-apis/bot/v2/hook/")) {
        throw new Error("invalidWebhook");
      }
      const response = await fetch(url, {
        method: "POST", redirect: "error", signal: AbortSignal.timeout(10000),
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ msg_type: "text", content: { text } }),
      });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      if ((await response.json()).code !== 0) throw new Error("webhookRejected");
    }
    duolo.commands.register("send-test", () => post(duolo.plugin));
    duolo.events.on("status", async event => {
      if (event.status !== "idle") return;
      const overview = await duolo.overview();
      const task = overview.tasks?.find(task => task.id === event.task);
      if (task) await post(task.title);
    });
  },
});
