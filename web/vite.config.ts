import path from "node:path";
import tailwindcss from "@tailwindcss/vite";
import { tanstackRouter } from "@tanstack/router-plugin/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// Dev loop: `make serve` (mek on 127.0.0.1:8080) + `bun run dev` (Vite on :5173). API, probes and
// the WebSocket are proxied to mek. MEK_API=https://127.0.0.1:8443 for `mek serve --self-signed`
// (`secure: false` accepts the dev certificate).
const target = process.env["MEK_API"] ?? "http://127.0.0.1:8080";
const upstream = { target, changeOrigin: false, secure: false };

export default defineConfig({
	plugins: [tanstackRouter({ target: "react", autoCodeSplitting: true }), react(), tailwindcss()],
	resolve: { alias: { "@": path.resolve(import.meta.dirname, "src") } },
	server: {
		proxy: {
			"/api": upstream,
			"/healthz": upstream,
			"/readyz": upstream,
			"/metrics": upstream,
			"/ws": { ...upstream, ws: true },
		},
	},
	// No production sourcemaps: everything in dist/ is embedded in the mek binary. `bun run dev` has maps.
	build: { target: "es2022", sourcemap: false },
});
