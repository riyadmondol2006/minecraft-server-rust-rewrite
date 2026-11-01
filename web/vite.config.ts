import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Dev: `npm run dev` proxies the API to a panel started with `--tls off --bind 127.0.0.1:8602`.
export default defineConfig({
  plugins: [react()],
  build: { outDir: "dist", sourcemap: false, chunkSizeWarningLimit: 900 },
  server: {
    port: 8603,
    proxy: {
      "/api": { target: "http://127.0.0.1:8602", ws: true, changeOrigin: false },
    },
  },
});
