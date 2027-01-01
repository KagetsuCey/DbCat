import path from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      "@": path.resolve(import.meta.dirname, "./src"),
    },
  },
  build: {
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            {
              name: "vendor-react",
              test: /node_modules[\\/](react|react-dom|scheduler|zustand)[\\/]/,
            },
            {
              name: "vendor-codemirror",
              test: /node_modules[\\/](@codemirror|@lezer|codemirror|style-mod|w3c-keyname|crelt)[\\/]/,
            },
            {
              name: "vendor-sql-formatter",
              test: /node_modules[\\/]sql-formatter[\\/]/,
            },
            {
              name: "vendor-virtual",
              test: /node_modules[\\/]@tanstack[\\/]react-virtual[\\/]/,
            },
          ],
        },
      },
    },
  },
  clearScreen: false,
  server: {
    port: 34210,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});
