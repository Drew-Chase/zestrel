import tailwindcss from "@tailwindcss/vite";
import {marked} from "marked";
import {readFileSync} from "node:fs";
import {defineConfig} from "vite";

const read = path => readFileSync(new URL(path, import.meta.url), "utf8").replaceAll("\r\n", "\n");

/** What every page shares, and what is kept elsewhere in the repository. */
const parts = api => ({
  name: "parts",
  transformIndexHtml: {
    order: "pre",
    handler: (html, {path}) => {
      const page = path.replace("index.html", "");
      return html
        .replace("<!--head-->", () => read("src/parts/head.html"))
        .replace("<!--header-->", () => read("src/parts/header.html").replace(`href="${page}" class="nav"`, '$& aria-current="page"'))
        .replace("<!--footer-->", () => read("src/parts/footer.html"))
        .replace("<!--latency-->", () => marked.parse(read("../docs/latency.md")))
        .replaceAll("%API%", api);
    },
  },
  // zestrel.app/install.sh is the script that is also in every release.
  generateBundle() {
    this.emitFile({type: "asset", fileName: "install.sh", source: read("../installer.sh")});
  },
});

/** Only for the built site, because the development server needs more. */
const contentPolicy = api => ({
  name: "content-policy",
  apply: "build",
  transformIndexHtml: () => [{
    tag: "meta",
    attrs: {
      "http-equiv": "Content-Security-Policy",
      content: [
        "default-src 'none'",
        "script-src 'self'",
        `connect-src ${api}`,
        "style-src 'self'",
        "img-src 'self' data:",
        "font-src 'self'",
        "base-uri 'none'",
        "form-action 'none'",
      ].join("; "),
    },
    injectTo: "head-prepend",
  }],
});

export default defineConfig(({command}) => {
  const api = process.env.ZESTREL_API ?? (command === "build" ? "https://api.zestrel.app" : "http://localhost:8090");
  return {
    plugins: [tailwindcss(), parts(api), contentPolicy(api)],
    define: {__API__: JSON.stringify(api)},
    server: {port: 3000, strictPort: true},
    build: {
      target: "es2022",
      assetsInlineLimit: 0,
      modulePreload: {polyfill: false},
      rolldownOptions: {
        input: ["index.html", "download/index.html", "changelog/index.html", "latency/index.html"],
      },
    },
  };
});
