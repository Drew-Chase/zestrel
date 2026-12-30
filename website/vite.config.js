import tailwindcss from "@tailwindcss/vite";
import {readFileSync} from "node:fs";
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

const REPOSITORY = "https://github.com/Drew-Chase/zestrel";
// Every release publishes the page again, so the version of the workspace is the newest one.
const VERSION = readFileSync(new URL("../Cargo.toml", import.meta.url), "utf8").match(/^version = "(.+)"/m)[1];

/** Fills in the downloads while building, because the page can't look them up without scripts. */
const downloads = {
  name: "downloads",
  transformIndexHtml: {
    order: "pre",
    handler: html => html
      .replaceAll("%DOWNLOADS%", `${REPOSITORY}/releases/download/v${VERSION}/zestrel-v${VERSION}`)
      .replaceAll("%REPOSITORY%", REPOSITORY)
      .replaceAll("%VERSION%", VERSION),
  },
};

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
  plugins: [tailwindcss(), downloads, contentPolicy],
  server: {port: 3000, strictPort: true},
  build: {assetsInlineLimit: 0},
});
