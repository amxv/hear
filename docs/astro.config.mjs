import { defineConfig } from "astro/config";
import zuedocs from "zuedocs/astro";
import { fontCheck } from "./scripts/check-fonts.mjs";

export default defineConfig({
  output: "static",
  site: "https://hear.ashray.xyz",
  integrations: [zuedocs(), fontCheck()],
  vite: {
    build: {
      // ZueDocs lazy-loads Mermaid only for diagram pages. Mermaid's generated
      // parser is a single ~650 kB module, so it cannot be split further.
      chunkSizeWarningLimit: 700
    }
  }
});
