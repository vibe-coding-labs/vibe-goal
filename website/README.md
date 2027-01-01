# vibe-goal website

Static product site for [vibe-goal](https://github.com/vibe-coding-labs/vibe-goal):
goal-driven autonomous execution for Claude Code. TypeScript + React, built with Vite.

## Develop

```bash
npm ci
npm run dev        # http://localhost:5173/vibe-goal/
```

## Checks

```bash
npm test                  # stars cache / GitHub badge unit tests (Vitest + jsdom)
npm run build             # tsc --noEmit + vite build + dist guards (no external hosts, content present)
npm run check:content     # the four story sections + bilingual copy are in the build
npm run verify            # starts a preview on localhost:4175, renders 1440 / 390 / 375, then stops it
```

The render check is driven by `scripts/serve-local.mjs`, the one place the preview port lives
(default 4175, overridable with `PREVIEW_PORT`). `npm run preview` uses the same port. It needs
Playwright's chromium (`npx playwright install chromium` once).

## GitHub badge

The badge sits flush against the top right edge of the viewport and links to the repository.
Star count comes from `https://api.github.com/repos/vibe-coding-labs/vibe-goal`:

- a successful response is cached in `localStorage` for **1 hour**, and no request is made while it is fresh;
- on rate limiting (`403` / `429`) or any network failure, the last cached value is shown and marked `cached`;
- with no cache at all, the star segment is hidden and only the repository icon remains.

All of that lives in `src/lib/github.ts` as pure functions with injected `fetch` / `storage` / `now`,
so the behaviour is unit tested without touching the network.

## Deploy

`.github/workflows/pages.yml` builds this directory and publishes `dist/` to GitHub Pages
(`https://vibe-coding-labs.github.io/vibe-goal/`). The Vite `base` is `/vibe-goal/` for that path.
