import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// Vite configuration for the Tauri 2 frontend.
// `base: "./"` keeps asset URLs relative so the built bundle works from the
// `tauri://localhost` / `http://tauri.localhost` origins used on Windows.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  base: "./",
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: "0.0.0.0",
    // Allow the sandbox/preview proxy host (…e2b.app) alongside localhost.
    allowedHosts: [".e2b.app", ".localhost"],
  },
  preview: {
    port: 1420,
    strictPort: true,
    host: "0.0.0.0",
    allowedHosts: [".e2b.app", ".localhost"],
  },
  build: {
    target: "chrome105",
    minify: "esbuild",
    sourcemap: false,
    outDir: "dist",
    chunkSizeWarningLimit: 900,
  },
  test: {
    environment: "jsdom",
    globals: true,
    setupFiles: ["./src/test/setup.ts"],
    include: ["src/**/*.test.{ts,tsx}"],
    css: false,
  },
} as any);
