import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri 开发模式固定连 1420 端口。
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  // 语言包在仓库根目录的 locales/，开发服务器要允许读取上一级目录。
  server: { port: 1420, strictPort: true, fs: { allow: [".."] } },
  // 本地应用，不需要按体积拆包。
  // Source maps give the places in error records back their source (docs/error-reporting.md). "hidden": the scripts
  // don't name them; scripts/move-sourcemaps.mjs takes them out of dist, which is built into the app whole.
  build: { target: "safari15", outDir: "dist", emptyOutDir: true, chunkSizeWarningLimit: 2000, sourcemap: "hidden" },
});
