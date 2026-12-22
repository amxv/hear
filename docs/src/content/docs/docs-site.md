---
title: Docs site maintenance
description: How this site is checked and deployed.
order: 8
category: For maintainers
summary: The docs workspace, its checks and why only docs changes deploy it.
---

For maintainers. The site is a separate Astro and [ZueDocs](https://github.com/amxv/zuedocs) workspace in `docs/` with its own Bun lockfile. The rest of the repository is Rust and needs no JavaScript.

## Landing page

The home page has a layout and styles of its own in `docs/src/landing/` and shares only the theme choice with the docs. `score.ts` makes every sound on it. The build draws those sounds and measures them by the rules of the [command reference](/docs/command-reference#sound-quiet-and-clipping), and the browser plays the same samples. So a changed sound changes its drawing and its numbers too. Nothing on the page was recorded with hear, and the page says so.

Its commands and claims come from these docs. When a command, a requirement or a tested system changes, change the page as well. `docs/public/home-card.png` is the picture that shared links show. It is a screenshot of the page's top at 1200 by 630 pixels, made by hand.

Only the production build minifies the styles, and that can break them: it once merged `font-stretch` into a `font` shorthand that browsers then ignored, and the page lost its fonts. The build now fails on such a shorthand (`docs/scripts/check-fonts.mjs`). After a change of the styles, look at a production build too, not only at the dev server.

## Checks

```bash
just docs-install
just docs-dev
just docs-test
just docs-check
```

`docs-check` is enough before a commit, except after a change of the landing page's styles: then run `just docs-build` too. GitHub Actions makes the production build. `docs-test` checks the deployment rules below and the font check above.

## Deployment

`.github/workflows/docs.yml` deploys to Vercel when a push to `main` changes `docs/**`, and never otherwise. `git.deploymentEnabled: false` in `docs/vercel.json` keeps Vercel from deploying every push as well, because each one counts against a daily quota. Vercel's ignored build step is no way around that: it counts canceled builds too.

The workflow builds the site inside `docs/` and copies the result to `.vercel/output` in the repository root, where it runs Vercel. The project's root directory is `docs`, and Vercel would look for `docs/docs` if it ran inside it.

The site is the Vercel project `hear-docs`, served at [hear.ashray.xyz](https://hear.ashray.xyz). The workflow needs the secret `VERCEL_TOKEN`, a token limited to that project, and the variables `VERCEL_ORG_ID` and `VERCEL_PROJECT_ID`. Without them the deployment fails.
