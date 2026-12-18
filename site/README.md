# Headwires Firmware Download Site

Cloudflare Workers + Static Assets + R2 dynamic firmware catalog and on-demand OpenWrt `25.12.6` Attended Sysupgrade (ASU) builder for ready-to-flash, no-SSH `*-sysupgrade.bin` images.

## Architecture

1. **Multi-arch `.apk` package feed** (`.github/workflows/feed.yml` + `deploy/feed/build-feed.sh`):
   Cross-compiles `headwire` and builds signed OpenWrt `25.12.6` `.apk` packages + `packages.adb` index for `aarch64`, `armv7`, and `x86_64`, uploading `feed/<arch>/{*.apk,key.pub,packages.adb}` via `PUT /feed/<arch>/<file>` into the `IMAGES` R2 bucket.
2. **Dynamic OpenWrt 25.12.6 device catalog** (`GET /api/devices`):
   Merges OpenWrt's `.overview.json` and ASU's `/json/v1/overview.json`, filters to targets matching `aarch64_*`, `arm_*`, and `x86_64`, and caches the normalized list in R2 (`cache/devices-25.12.6.json`) for 6 hours.
3. **On-demand ASU build + R2 cache** (`POST /api/build`, `GET /api/build/:hash`):
   Checks R2 first (`images/25.12.6/<target>/<profile>/sysupgrade.json`). On cache miss, submits a stateless build request to `https://sysupgrade.openwrt.org/api/v1/build` pointing at `https://headwires.net/feed/<arch>/packages.adb` and `feed/<arch>/key.pub`, verifies the built image's SHA-256 via Web Crypto, and caches both the binary and metadata in R2 for instant subsequent downloads.

## Routes

- `GET /api/devices` — Returns `{ release, count, feed_arches, devices }` from the 6h R2-cached OpenWrt `25.12.6` catalog.
- `GET/HEAD /feed/<arch>/<file>` — Streams `feed/<arch>/<file>` (`packages.adb`, `*.apk`, `key.pub`) from R2 (`Cache-Control: public, max-age=300`).
- `PUT /feed/<arch>/<file>` — Authenticated upload (`Authorization: Bearer <FEED_UPLOAD_TOKEN>`, verified via Cloudflare Secrets Store binding `FEED_UPLOAD_TOKEN`) writing `feed/<arch>/<file>` to R2 (max 20 MiB).
- `POST /api/build` — Starts or returns a cached build for `{ target, profile }`. Returns `200` with download metadata on cache hit / immediate build, `202` with `request_hash` while ASU is building, or `503` if the architecture's package feed is not yet published.
- `GET /api/build/:hash?target=...&profile=...` — Polls ASU build status; on `200`, verifies SHA-256, stores the image in R2, and returns download metadata.
- `GET/HEAD /downloads/<release>/<target>/<subtarget>/<profile>/<filename>` — Streams cached `images/<release>/<target>/<subtarget>/<profile>/sysupgrade.bin` from R2 with `Cache-Control: public, max-age=31536000, immutable` and `ETag`.
- Everything else — Served from `public/` via Cloudflare Workers Static Assets (`env.ASSETS`).

## Local Development

```sh
cd site
npm install
npm run typecheck
npm run dev
```

## Deployment

1. Create the R2 bucket once:

   ```sh
   npx wrangler r2 bucket create headwires-images
   ```

2. Deploy the Worker:

   ```sh
   npm run deploy
   ```

3. Ensure the Cloudflare Secrets Store secret `headwires-feed-upload-token` (store `b05909cc85d54c9ca0b124bd2f557444`, bound as `FEED_UPLOAD_TOKEN` in `wrangler.toml`) is populated, and configure the GitHub Actions repository secret for `.github/workflows/feed.yml` to publish multi-arch `.apk` feeds automatically:
   - Secret: `FEED_UPLOAD_TOKEN` (matching `headwires-feed-upload-token`)
