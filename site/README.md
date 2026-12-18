# Headwires Firmware Download Site

Cloudflare Workers + Static Assets + R2 download site for ready-to-flash, no-SSH OpenWrt `*-sysupgrade.bin` images.

## Routes

- `GET /api/manifest.json` — Reads `manifest.json` from the `IMAGES` R2 bucket (falls back to a placeholder catalog when empty). Cached for 60s.
- `GET /downloads/<release>/<filename>` — Validates the path and streams `*-sysupgrade.bin` from R2 with `Cache-Control: public, max-age=31536000, immutable` and `ETag`.
- Everything else — Served from `public/` via Cloudflare Workers Static Assets (`env.ASSETS`).

## Local Development

```sh
cd site
npm install
npm run typecheck
npm run dev
```

Without objects in local R2, `/api/manifest.json` serves a preview catalog so the UI can be developed locally.

## Deployment

1. Create the R2 bucket once:

   ```sh
   npx wrangler r2 bucket create headwires-images
   ```

2. Deploy the Worker:

   ```sh
   npm run deploy
   ```

3. Configure GitHub Actions repository variables and secrets for `.github/workflows/images.yml` to publish built images automatically:
   - Variable: `R2_BUCKET` (e.g. `headwires-images`)
   - Secrets: `CF_ACCOUNT_ID`, `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY`
