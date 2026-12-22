---
title: Docs site maintenance
description: How this site is checked and deployed.
order: 7
category: Distribution
summary: The docs workspace, its checks and why only docs changes deploy it.
---

For maintainers. The site is a separate Astro and [ZueDocs](https://github.com/amxv/zuedocs) workspace in `docs/` with its own Bun lockfile. The rest of the repository is Rust and needs no JavaScript.

## Checks

```bash
just docs-install
just docs-dev
just docs-test
just docs-check
```

`docs-check` is enough before a commit. GitHub Actions makes the production build. `docs-test` checks the deployment rules below.

## Deployment

`.github/workflows/docs.yml` deploys to Vercel when a push to `main` changes `docs/**`, and never otherwise. `git.deploymentEnabled: false` in `docs/vercel.json` keeps Vercel from deploying every push as well, because each one counts against a daily quota. For the same reason `scripts/should-build.mjs` is not used as an ignored build step: Vercel counts those too.

The workflow builds the site inside `docs/` and copies the result to `.vercel/output` in the repository root, where it runs Vercel. The project's root directory is `docs`, and Vercel would look for `docs/docs` if it ran inside it.

The workflow needs the secret `VERCEL_TOKEN` and the variables `VERCEL_ORG_ID` and `VERCEL_PROJECT_ID`. Once `docs/` is linked to a Vercel project, `just vercel-provision` creates them, with a token that is limited to this project. Without them the deployment fails.
