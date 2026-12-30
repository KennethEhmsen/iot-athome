import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { VitePWA } from "vite-plugin-pwa";

declare const process: { env: Record<string, string | undefined> };

// The dev Keycloak on another port than 8080 (deploy/compose/keycloak/README.md).
// Vite prefers this over the value in `.env.development`.
const keycloakPort = process.env.IOT_KEYCLOAK_PORT;
if (keycloakPort && process.env.NODE_ENV !== "production") {
  process.env.VITE_OIDC_AUTHORITY ??= `http://localhost:${keycloakPort}/realms/iotathome`;
}

// https://vite.dev/config/
export default defineConfig({
  plugins: [
    react(),
    VitePWA({
      registerType: "autoUpdate",
      includeAssets: ["favicon.svg", "apple-touch-icon.png", "logo-dark.svg", "icons/*.svg"],
      manifest: {
        name: "IoT-AtHome",
        short_name: "IoT-AtHome",
        description: "IoT-AtHome Command Central",
        theme_color: "#0f172a",
        background_color: "#0f172a",
        display: "standalone",
        icons: [
          { src: "/icon-any-192.png", sizes: "192x192", type: "image/png", purpose: "any" },
          { src: "/icon-any-512.png", sizes: "512x512", type: "image/png", purpose: "any" },
          {
            src: "/icon-maskable-512.png",
            sizes: "512x512",
            type: "image/png",
            purpose: "maskable",
          },
        ],
      },
      workbox: {
        // Panels are offline-first (design §6.7). Cache shell + known API GETs.
        navigateFallback: "/index.html",
        // Behind Envoy these share the panel's address but are not the panel.
        navigateFallbackDenylist: [/^\/realms\//, /^\/resources\//, /^\/api\//, /^\/stream/],
        runtimeCaching: [
          {
            urlPattern: /\/api\/v1\/devices/,
            // Not StaleWhileRevalidate: a device just put in a room would be
            // missing there until the page is loaded once more.
            handler: "NetworkFirst",
            options: { cacheName: "api-devices" },
          },
        ],
      },
    }),
  ],
  server: {
    port: 5173,
    host: "127.0.0.1",
    strictPort: true,
    proxy: {
      "/api": { target: "http://127.0.0.1:8081", changeOrigin: true },
      "/stream": {
        target: "ws://127.0.0.1:8081",
        ws: true,
        changeOrigin: true,
      },
    },
  },
});
