import { defineConfig } from "vite";

// Set by `tauri android dev` if the device reaches this computer through the network.
const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  clearScreen: false,
  esbuild: { jsx: "automatic" },
  server: {
    host: host ?? "127.0.0.1",
    port: 1430,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**", "**/core/**"] },
    // The themes and the number formats are those of the desktop.
    fs: { allow: [".."] },
  },
  build: {
    target: ["es2021", "chrome105", "safari15"],
    assetsInlineLimit: 0,
  },
});
