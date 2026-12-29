import tailwindcss from "@tailwindcss/vite";
import {defineConfig} from "vite";

// The page has no scripts, so none may run.
const POLICY = [
  "default-src 'none'",
  "style-src 'self'",
  "img-src 'self' data:",
  "font-src 'self'",
  "base-uri 'none'",
  "form-action 'none'",
].join("; ");

/** Only for the built site, because the development server needs scripts. */
const contentPolicy = {
  name: "content-policy",
  apply: "build",
  transformIndexHtml: () => [{
    tag: "meta",
    attrs: {"http-equiv": "Content-Security-Policy", content: POLICY},
    injectTo: "head-prepend",
  }],
};

export default defineConfig({
  plugins: [tailwindcss(), contentPolicy],
  server: {port: 3000, strictPort: true},
  build: {assetsInlineLimit: 0},
});
