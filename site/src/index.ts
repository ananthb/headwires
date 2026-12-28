interface RateLimitBinding {
  limit(options: { key: string }): Promise<{ success: boolean }>;
}

export interface Env {
  IMAGES: R2Bucket;
  ASSETS: Fetcher;
  FEED_UPLOAD_TOKEN?: { get(): Promise<string> };
  COSIGN_SIGN_TOKEN?: { get(): Promise<string> };
  TURNSTILE_SITE_KEY?: string;
  TURNSTILE_SECRET_KEY?: { get(): Promise<string> };
  DOWNLOAD_SIGNING_SECRET?: { get(): Promise<string> };
  BUILD_LIMITER?: RateLimitBinding;
  DOWNLOAD_LIMITER?: RateLimitBinding;
  ASU_BASE?: string;
}

const OPENWRT_RELEASE = "25.12.6";
const OPENWRT_BRANCH = "25.12";
// Bump whenever the ASU build payload or feed package set changes in a way that invalidates cached R2 images.
const BUILD_SCHEMA_VERSION = 3;
const UPSTREAM_ASU_OVERVIEW = "https://sysupgrade.openwrt.org/json/v1/overview.json";
const DEFAULT_ASU_BASE = "https://asu.headwires.net";
const DOWNLOADS_BASE = `https://downloads.openwrt.org/releases/${OPENWRT_RELEASE}`;
const CATALOG_CACHE_KEY = `cache/devices-${OPENWRT_RELEASE}.json`;
const CATALOG_TTL_MS = 6 * 60 * 60 * 1000;
const COSIGN_PUB_CACHE_KEY = "cache/cosign.pub";
const COSIGN_PUB_TTL_MS = 6 * 60 * 60 * 1000;
const TURNSTILE_VERIFY_URL = "https://challenges.cloudflare.com/turnstile/v0/siteverify";
const TURNSTILE_EXPECTED_HOSTNAME = "headwires.net";
const DOWNLOAD_TOKEN_TTL_SEC = 300;

const FEED_ARCHES = ["aarch64", "armv7", "x86_64"] as const;
type FeedArch = (typeof FEED_ARCHES)[number];

const HEADWIRES_PACKAGES = [
  "-dropbear",
  "-luci",
  "-uhttpd",
  "-rpcd",
  "-wpad-basic-mbedtls",
  "-odhcpd-ipv6only",
  "wpad-openssl",
  "ustp",
  "lldpd",
  "usteer",
  "dnsmasq",
  "odhcpd",
  "firewall4",
  "umdns",
  "headwire",
  "headwire-base",
];

const FEATURE_PACKAGES: Record<string, readonly string[]> = {
  controller: ["headwire-head"],
  tailscale: ["tailscale"],
  multiwan: [
    "mwan3",
    "modemmanager",
    "kmod-usb-net-cdc-mbim",
    "kmod-usb-net-qmi-wwan",
    "kmod-usb-serial-option",
    "sqm-scripts",
  ],
};

function normalizeFeatures(input: unknown): string[] {
  if (!Array.isArray(input)) return [];
  const seen = new Set<string>();
  for (const item of input) {
    if (typeof item !== "string") continue;
    const key = item.trim();
    if (Object.prototype.hasOwnProperty.call(FEATURE_PACKAGES, key)) {
      seen.add(key);
    }
  }
  return Array.from(seen).sort();
}

function parseFeaturesParam(param: string | null): string[] {
  if (!param) return [];
  return normalizeFeatures(param.split(","));
}

interface OverviewTitle {
  vendor?: string;
  model?: string;
  variant?: string;
  title?: string;
}

interface OverviewProfile {
  id: string;
  target: string;
  titles?: OverviewTitle[];
}

interface DownloadsOverview {
  profiles?: OverviewProfile[];
}

interface AsuOverview {
  branches?: Record<
    string,
    {
      targets?: Record<string, string>;
    }
  >;
}

interface DeviceEntry {
  id: string;
  target: string;
  arch: FeedArch;
  openwrt_arch: string;
  vendor: string;
  model: string;
  title: string;
}

interface CatalogCache {
  release: string;
  fetched_at: number;
  devices: DeviceEntry[];
}

interface AsuImage {
  name: string;
  sha256: string;
  type: string;
  filesystem?: string;
}

interface AsuBuildResponse {
  request_hash?: string;
  detail?: string;
  imagebuilder_status?: string;
  queue_position?: number;
  stderr?: string;
  stdout?: string;
  bin_dir?: string;
  images?: AsuImage[];
}

interface CachedBuildMeta {
  download_url: string;
  bundle_url?: string;
  filename: string;
  sha256: string;
  size: number;
  stock_openwrt_url: string;
  built_at: string;
  features?: string[];
  feed_rev?: string;
  build_schema?: number;
}

const FEED_PATH_RE = /^\/feed\/(aarch64|armv7|x86_64)\/([A-Za-z0-9._-]+)$/;
const FEED_VERSIONED_PATH_RE =
  /^\/feed\/(aarch64|armv7|x86_64)\/v\/([a-z0-9]{6,32})\/([A-Za-z0-9._-]+)$/;
const MAX_FEED_UPLOAD_BYTES = 20 * 1024 * 1024;
const BUILD_POLL_RE = /^\/api\/build\/([0-9a-f]{16,64})$/;
const DOWNLOAD_PATH_RE =
  /^\/downloads\/([A-Za-z0-9._-]{1,32})\/([A-Za-z0-9_-]{1,64})\/([A-Za-z0-9_-]{1,64})\/([A-Za-z0-9._-]{1,128}(?:--[a-z0-9-]+)?)\/([A-Za-z0-9._-]{1,200})$/;

function getAsuBase(env: Env): string {
  return (env.ASU_BASE || DEFAULT_ASU_BASE).replace(/\/+$/, "");
}

function mapOpenWrtArch(openwrtArch: string): FeedArch | null {
  if (openwrtArch.startsWith("aarch64_")) return "aarch64";
  if (openwrtArch.startsWith("arm_")) return "armv7";
  if (openwrtArch === "x86_64") return "x86_64";
  return null;
}

function jsonResponse(
  data: unknown,
  status = 200,
  extraHeaders?: Record<string, string>,
): Response {
  const headers = new Headers({
    "Content-Type": "application/json; charset=utf-8",
    "X-Content-Type-Options": "nosniff",
    ...extraHeaders,
  });
  return new Response(JSON.stringify(data), { status, headers });
}

function timingSafeEqual(a: string, b: string): boolean {
  const enc = new TextEncoder();
  const aBytes = enc.encode(a);
  const bBytes = enc.encode(b);
  const maxLen = Math.max(aBytes.length, bBytes.length);
  let diff = aBytes.length ^ bBytes.length;
  for (let i = 0; i < maxLen; i++) {
    diff |= (aBytes[i] ?? 0) ^ (bBytes[i] ?? 0);
  }
  return diff === 0;
}

function clientIp(request: Request): string {
  return request.headers.get("CF-Connecting-IP")?.trim() || "unknown";
}

async function checkRateLimit(
  limiter: RateLimitBinding | undefined,
  key: string,
): Promise<boolean> {
  if (!limiter) return true;
  const { success } = await limiter.limit({ key });
  return success;
}

function base64UrlEncode(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i++) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

async function computeDownloadHmac(secret: string, message: string): Promise<string> {
  const enc = new TextEncoder();
  const key = await crypto.subtle.importKey(
    "raw",
    enc.encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const sig = await crypto.subtle.sign("HMAC", key, enc.encode(message));
  return base64UrlEncode(new Uint8Array(sig));
}

async function signDownloadToken(
  secret: string,
  pathname: string,
  expSec: number,
): Promise<string> {
  const sig = await computeDownloadHmac(secret, `${pathname}:${expSec}`);
  return `${expSec}.${sig}`;
}

async function verifyDownloadToken(
  secret: string,
  pathname: string,
  rawToken: string,
): Promise<boolean> {
  const dot = rawToken.indexOf(".");
  if (dot <= 0 || dot === rawToken.length - 1) return false;
  const expStr = rawToken.slice(0, dot);
  const sig = rawToken.slice(dot + 1);
  if (!/^\d+$/.test(expStr)) return false;
  const expSec = Number(expStr);
  if (!Number.isSafeInteger(expSec)) return false;
  if (expSec < Math.floor(Date.now() / 1000)) return false;
  const expectedSig = await computeDownloadHmac(secret, `${pathname}:${expSec}`);
  return timingSafeEqual(sig, expectedSig);
}

interface TurnstileVerifyResponse {
  success?: boolean;
  hostname?: string;
}

async function verifyTurnstile(
  env: Env,
  token: string,
  remoteIp: string,
): Promise<{ ok: boolean; error?: string }> {
  if (!env.TURNSTILE_SECRET_KEY) {
    return { ok: true };
  }
  if (!token) {
    return { ok: false, error: "Missing verification token" };
  }

  let secret: string;
  try {
    secret = (await env.TURNSTILE_SECRET_KEY.get()).trim();
  } catch {
    return { ok: false, error: "Failed to read verification secret" };
  }
  if (!secret) {
    return { ok: false, error: "Verification secret is empty" };
  }

  let resp: Response;
  try {
    resp = await fetch(TURNSTILE_VERIFY_URL, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json",
      },
      body: JSON.stringify({
        secret,
        response: token,
        ...(remoteIp && remoteIp !== "unknown" ? { remoteip: remoteIp } : {}),
      }),
    });
  } catch {
    return { ok: false, error: "Failed to reach verification service" };
  }

  if (!resp.ok) {
    return { ok: false, error: `Verification service error (HTTP ${resp.status})` };
  }

  let data: TurnstileVerifyResponse;
  try {
    data = (await resp.json()) as TurnstileVerifyResponse;
  } catch {
    return { ok: false, error: "Invalid verification service response" };
  }

  if (data.success !== true) {
    return { ok: false, error: "Turnstile verification failed" };
  }
  if (data.hostname && data.hostname !== TURNSTILE_EXPECTED_HOSTNAME) {
    return { ok: false, error: "Turnstile hostname mismatch" };
  }
  return { ok: true };
}

function normalizeTitle(profile: OverviewProfile): {
  vendor: string;
  model: string;
  title: string;
} {
  const first = profile.titles?.[0];
  if (!first) {
    return { vendor: "Generic", model: profile.id, title: profile.id };
  }

  if (first.title && !first.model) {
    const title = first.title.trim();
    const vendor = first.vendor?.trim() || "Generic";
    return { vendor, model: title, title };
  }

  const vendor = first.vendor?.trim() || "Generic";
  const baseModel = (first.model || profile.id).trim();
  const variant = first.variant?.trim();
  const model = variant ? `${baseModel} (${variant})` : baseModel;
  const title = first.vendor ? `${vendor} ${model}` : model;
  return { vendor, model, title };
}

async function loadCatalog(env: Env): Promise<CatalogCache> {
  const cachedObj = await env.IMAGES.get(CATALOG_CACHE_KEY);
  if (cachedObj) {
    try {
      const parsed = (await cachedObj.json()) as CatalogCache;
      if (
        parsed &&
        parsed.release === OPENWRT_RELEASE &&
        Array.isArray(parsed.devices) &&
        typeof parsed.fetched_at === "number" &&
        Date.now() - parsed.fetched_at < CATALOG_TTL_MS
      ) {
        return parsed;
      }
    } catch {
      // Fall through and refresh cache if corrupt.
    }
  }

  const [downloadsResp, asuResp] = await Promise.all([
    fetch(`${DOWNLOADS_BASE}/.overview.json`, {
      headers: { Accept: "application/json" },
    }),
    fetch(UPSTREAM_ASU_OVERVIEW, {
      headers: { Accept: "application/json" },
    }),
  ]);

  if (!downloadsResp.ok) {
    throw new Error(`Failed to fetch OpenWrt overview (${downloadsResp.status})`);
  }
  if (!asuResp.ok) {
    throw new Error(`Failed to fetch ASU overview (${asuResp.status})`);
  }

  const downloadsOverview = (await downloadsResp.json()) as DownloadsOverview;
  const asuOverview = (await asuResp.json()) as AsuOverview;

  const targetArchMap = asuOverview.branches?.[OPENWRT_BRANCH]?.targets ?? {};
  const seen = new Set<string>();
  const devices: DeviceEntry[] = [];

  for (const profile of downloadsOverview.profiles ?? []) {
    if (!profile.id || !profile.target) continue;
    const openwrtArch = targetArchMap[profile.target];
    if (!openwrtArch) continue;

    const arch = mapOpenWrtArch(openwrtArch);
    if (!arch) continue;

    const dedupeKey = `${profile.target}:${profile.id}`;
    if (seen.has(dedupeKey)) continue;
    seen.add(dedupeKey);

    const { vendor, model, title } = normalizeTitle(profile);
    devices.push({
      id: profile.id,
      target: profile.target,
      arch,
      openwrt_arch: openwrtArch,
      vendor,
      model,
      title,
    });
  }

  devices.sort((a, b) => {
    const v = a.vendor.localeCompare(b.vendor, "en", { sensitivity: "base" });
    if (v !== 0) return v;
    return a.model.localeCompare(b.model, "en", { sensitivity: "base" });
  });

  const catalog: CatalogCache = {
    release: OPENWRT_RELEASE,
    fetched_at: Date.now(),
    devices,
  };

  await env.IMAGES.put(CATALOG_CACHE_KEY, JSON.stringify(catalog), {
    httpMetadata: { contentType: "application/json; charset=utf-8" },
  });

  return catalog;
}

async function getAvailableFeedArches(env: Env): Promise<FeedArch[]> {
  const checks = await Promise.all(
    FEED_ARCHES.map(async (arch) => {
      const head = await env.IMAGES.head(`feed/${arch}/packages.adb`);
      return head ? arch : null;
    }),
  );
  return checks.filter((arch): arch is FeedArch => arch !== null);
}

async function handleDevices(request: Request, env: Env): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "GET, HEAD" },
    });
  }

  try {
    const [catalog, feedArches] = await Promise.all([
      loadCatalog(env),
      getAvailableFeedArches(env),
    ]);

    const payload = {
      release: OPENWRT_RELEASE,
      count: catalog.devices.length,
      feed_arches: feedArches,
      turnstile_site_key: env.TURNSTILE_SITE_KEY || null,
      devices: catalog.devices,
    };

    if (request.method === "HEAD") {
      return new Response(null, {
        status: 200,
        headers: {
          "Content-Type": "application/json; charset=utf-8",
          "Cache-Control": "public, max-age=300",
          "X-Content-Type-Options": "nosniff",
        },
      });
    }

    return jsonResponse(payload, 200, {
      "Cache-Control": "public, max-age=300",
    });
  } catch (err) {
    const message = err instanceof Error ? err.message : "Failed to load device catalog";
    return jsonResponse({ error: message }, 502);
  }
}

async function handleFeedPut(
  request: Request,
  env: Env,
  key: string,
  contentType: string,
): Promise<Response> {
  if (!env.FEED_UPLOAD_TOKEN) {
    return jsonResponse(
      { error: "Feed upload token binding is not configured" },
      503,
    );
  }

  let expectedToken: string;
  try {
    expectedToken = (await env.FEED_UPLOAD_TOKEN.get()).trim();
  } catch {
    return jsonResponse(
      { error: "Failed to read feed upload token from Secrets Store" },
      503,
    );
  }
  if (!expectedToken) {
    return jsonResponse({ error: "Feed upload token is empty" }, 503);
  }

  const authHeader = request.headers.get("Authorization") ?? "";
  const bearerMatch = /^Bearer\s+(.+)$/i.exec(authHeader.trim());
  if (!bearerMatch || !timingSafeEqual(bearerMatch[1].trim(), expectedToken)) {
    return jsonResponse({ error: "Unauthorized" }, 401, {
      "WWW-Authenticate": "Bearer",
    });
  }

  if (!request.body) {
    return jsonResponse({ error: "Empty request body" }, 400);
  }

  const contentLengthHeader = request.headers.get("Content-Length");
  if (contentLengthHeader !== null) {
    const parsedLength = Number(contentLengthHeader);
    if (!Number.isFinite(parsedLength) || parsedLength < 0) {
      return jsonResponse({ error: "Invalid Content-Length header" }, 400);
    }
    if (parsedLength === 0) {
      return jsonResponse({ error: "Empty request body" }, 400);
    }
    if (parsedLength > MAX_FEED_UPLOAD_BYTES) {
      return jsonResponse({ error: "Payload exceeds 20 MiB limit" }, 413);
    }
  }

  const body = await request.arrayBuffer();
  if (body.byteLength === 0) {
    return jsonResponse({ error: "Empty request body" }, 400);
  }
  if (body.byteLength > MAX_FEED_UPLOAD_BYTES) {
    return jsonResponse({ error: "Payload exceeds 20 MiB limit" }, 413);
  }

  const object = await env.IMAGES.put(key, body, {
    httpMetadata: { contentType },
  });
  const size = object ? object.size : body.byteLength;

  return jsonResponse({ ok: true, key, size }, 200);
}

function feedRevisionFromObject(obj: R2Object | null): string | null {
  if (!obj) return null;
  const cleaned = (obj.etag || obj.httpEtag || "")
    .replace(/[^a-zA-Z0-9]/g, "")
    .toLowerCase();
  if (cleaned.length >= 6) {
    return cleaned.slice(0, 16);
  }
  return obj.uploaded ? obj.uploaded.getTime().toString(36) : null;
}

async function getFeedRevision(env: Env, arch: FeedArch): Promise<string | null> {
  const head = await env.IMAGES.head(`feed/${arch}/packages.adb`);
  return feedRevisionFromObject(head);
}

async function handleFeed(
  request: Request,
  env: Env,
  pathname: string,
): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD" && request.method !== "PUT") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "GET, HEAD, PUT" },
    });
  }

  if (pathname.includes("..") || pathname.includes("\\")) {
    return request.method === "PUT"
      ? jsonResponse({ error: "Invalid feed path" }, 400)
      : new Response("Bad Request", { status: 400 });
  }

  let arch: string;
  let file: string;
  let versioned = false;

  const versionedMatch = FEED_VERSIONED_PATH_RE.exec(pathname);
  if (versionedMatch) {
    if (request.method === "PUT") {
      return new Response("Method Not Allowed", {
        status: 405,
        headers: { Allow: "GET, HEAD" },
      });
    }
    arch = versionedMatch[1];
    file = versionedMatch[3];
    versioned = true;
  } else {
    const match = FEED_PATH_RE.exec(pathname);
    if (!match) {
      return request.method === "PUT"
        ? jsonResponse({ error: "Invalid feed arch or filename" }, 400)
        : new Response("Not Found", { status: 404 });
    }
    arch = match[1];
    file = match[2];
  }

  if (file.includes("..")) {
    return request.method === "PUT"
      ? jsonResponse({ error: "Invalid feed filename" }, 400)
      : new Response("Bad Request", { status: 400 });
  }

  const key = `feed/${arch}/${file}`;
  const contentType = file.endsWith(".json")
    ? "application/json; charset=utf-8"
    : file.endsWith(".pub")
      ? "text/plain; charset=utf-8"
      : "application/octet-stream";
  const cacheControl = versioned ? "public, max-age=3600" : "no-cache";

  if (request.method === "PUT") {
    return handleFeedPut(request, env, key, contentType);
  }

  if (request.method === "HEAD") {
    const head = await env.IMAGES.head(key);
    if (!head) {
      return new Response("Not Found", { status: 404 });
    }
    return new Response(null, {
      status: 200,
      headers: {
        "Content-Type": contentType,
        "Content-Length": String(head.size),
        "Cache-Control": cacheControl,
        ETag: head.httpEtag,
        "X-Content-Type-Options": "nosniff",
      },
    });
  }

  const object = await env.IMAGES.get(key);
  if (!object) {
    return new Response("Not Found", { status: 404 });
  }

  return new Response(object.body, {
    status: 200,
    headers: {
      "Content-Type": contentType,
      "Content-Length": String(object.size),
      "Cache-Control": cacheControl,
      ETag: object.httpEtag,
      "X-Content-Type-Options": "nosniff",
    },
  });
}

function pickPreferSquashfs(candidates: AsuImage[]): AsuImage | null {
  if (candidates.length === 0) return null;
  const squashfs = candidates.find(
    (img) => img.filesystem === "squashfs" || img.name.includes("squashfs"),
  );
  return squashfs ?? candidates[0];
}

function selectSysupgradeImage(images: AsuImage[]): AsuImage | null {
  const tiers: Array<(img: AsuImage) => boolean> = [
    (img) =>
      img.type === "sysupgrade" ||
      img.type.includes("sysupgrade") ||
      img.name.includes("sysupgrade"),
    (img) => img.type === "combined-efi" || img.name.includes("combined-efi"),
    (img) => img.type === "combined" || img.name.includes("combined"),
    (img) =>
      img.type === "sdcard" ||
      img.type.includes("sdcard") ||
      img.name.includes("sdcard"),
    (img) =>
      img.type === "factory" ||
      img.type.includes("factory") ||
      img.name.includes("factory"),
    (img) =>
      img.type !== "rootfs" &&
      img.type !== "kernel" &&
      !img.name.endsWith("-rootfs.tar.gz") &&
      !img.name.endsWith("-rootfs.img.gz"),
  ];

  for (const matches of tiers) {
    const picked = pickPreferSquashfs(images.filter(matches));
    if (picked) return picked;
  }

  return null;
}

async function sha256Hex(buf: ArrayBuffer): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", buf);
  const bytes = new Uint8Array(digest);
  let hex = "";
  for (let i = 0; i < bytes.length; i++) {
    hex += bytes[i].toString(16).padStart(2, "0");
  }
  return hex;
}

function profileWithFeatures(profile: string, features: string[]): string {
  if (features.length === 0) return profile;
  return `${profile}--${features.join("-")}`;
}

function cosignPubHeaders(size: number): Headers {
  return new Headers({
    "Content-Type": "text/plain; charset=utf-8",
    "Content-Length": String(size),
    "Cache-Control": "public, max-age=3600",
    "X-Content-Type-Options": "nosniff",
  });
}

async function handleCosignPub(request: Request, env: Env): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "GET, HEAD" },
    });
  }

  const cachedObj = await env.IMAGES.get(COSIGN_PUB_CACHE_KEY);
  if (
    cachedObj &&
    cachedObj.uploaded &&
    Date.now() - cachedObj.uploaded.getTime() < COSIGN_PUB_TTL_MS
  ) {
    const cachedText = await cachedObj.text();
    if (cachedText.includes("-----BEGIN PUBLIC KEY-----")) {
      const size = new TextEncoder().encode(cachedText).byteLength;
      return new Response(request.method === "HEAD" ? null : cachedText, {
        status: 200,
        headers: cosignPubHeaders(size),
      });
    }
  }

  const asuBase = getAsuBase(env);
  let pubResp: Response;
  try {
    pubResp = await fetch(`${asuBase}/cosign.pub`, {
      headers: { Accept: "text/plain" },
    });
  } catch (err) {
    const message =
      err instanceof Error ? err.message : "Failed to fetch cosign public key";
    return jsonResponse({ error: message }, 502);
  }

  if (!pubResp.ok) {
    return jsonResponse(
      { error: `Failed to fetch cosign public key (HTTP ${pubResp.status})` },
      502,
    );
  }

  const pubKey = await pubResp.text();
  if (!pubKey.includes("-----BEGIN PUBLIC KEY-----")) {
    return jsonResponse(
      { error: "Upstream cosign public key is invalid" },
      502,
    );
  }

  await env.IMAGES.put(COSIGN_PUB_CACHE_KEY, pubKey, {
    httpMetadata: { contentType: "text/plain; charset=utf-8" },
  });

  const size = new TextEncoder().encode(pubKey).byteLength;
  return new Response(request.method === "HEAD" ? null : pubKey, {
    status: 200,
    headers: cosignPubHeaders(size),
  });
}

function buildCacheKeys(
  target: string,
  profile: string,
  features: string[],
): {
  profileSegment: string;
  binKey: string;
  bundleKey: string;
  metaKey: string;
} {
  const profileSegment = profileWithFeatures(profile, features);
  const prefix = `images/${OPENWRT_RELEASE}/${target}/${profileSegment}`;
  return {
    profileSegment,
    binKey: `${prefix}/sysupgrade.bin`,
    bundleKey: `${prefix}/sysupgrade.sigstore.json`,
    metaKey: `${prefix}/sysupgrade.json`,
  };
}

function isCachedBuildFresh(
  meta: CachedBuildMeta,
  feedRev: string,
  env: Env,
): boolean {
  if (!meta || meta.feed_rev !== feedRev) return false;
  if (meta.build_schema !== BUILD_SCHEMA_VERSION) return false;
  if (
    env.COSIGN_SIGN_TOKEN &&
    !(typeof meta.bundle_url === "string" && meta.bundle_url.length > 0)
  ) {
    return false;
  }
  return true;
}

function headwiresFilename(name: string): string {
  if (name.startsWith("openwrt-")) {
    return `headwires-${name.slice("openwrt-".length)}`;
  }
  if (name.startsWith("headwires-")) {
    return name;
  }
  return `headwires-${name}`;
}

function rewriteDownloadUrlFilename(url: string, newFilename: string): string {
  const qIdx = url.indexOf("?");
  const pathname = qIdx >= 0 ? url.slice(0, qIdx) : url;
  const query = qIdx >= 0 ? url.slice(qIdx) : "";
  const slashIdx = pathname.lastIndexOf("/");
  if (slashIdx < 0) return url;
  return `${pathname.slice(0, slashIdx + 1)}${newFilename}${query}`;
}

function normalizeCachedMeta(meta: CachedBuildMeta): CachedBuildMeta {
  const filename = headwiresFilename(meta.filename);
  const download_url = rewriteDownloadUrlFilename(meta.download_url, filename);
  const bundle_url =
    typeof meta.bundle_url === "string" && meta.bundle_url.length > 0
      ? rewriteDownloadUrlFilename(meta.bundle_url, `${filename}.sigstore.json`)
      : meta.bundle_url;
  return {
    ...meta,
    filename,
    download_url,
    ...(bundle_url !== undefined ? { bundle_url } : {}),
  };
}

async function ingestAsuBuild(
  env: Env,
  target: string,
  profile: string,
  features: string[],
  feedRev: string,
  asuJson: AsuBuildResponse,
): Promise<CachedBuildMeta> {
  if (!asuJson.bin_dir || !Array.isArray(asuJson.images)) {
    throw new Error("ASU build response is missing bin_dir or images");
  }

  const img = selectSysupgradeImage(asuJson.images);
  if (!img) {
    throw new Error(`No flashable image returned by ASU for ${target}/${profile}`);
  }

  if (img.name.includes("/") || img.name.includes("..") || !/^[A-Za-z0-9._-]+$/.test(img.name)) {
    throw new Error(`Unexpected ASU image filename: ${img.name}`);
  }

  const asuBase = getAsuBase(env);
  const imageUrl = `${asuBase}/store/${asuJson.bin_dir}/${img.name}`;
  const imgResp = await fetch(imageUrl);
  if (!imgResp.ok) {
    throw new Error(`Failed to download built image from ASU (${imgResp.status})`);
  }

  const buf = await imgResp.arrayBuffer();
  const actualSha256 = await sha256Hex(buf);
  const expectedSha256 = img.sha256.toLowerCase();

  if (actualSha256 !== expectedSha256) {
    throw new Error(
      `SHA-256 mismatch for ${img.name}: expected ${expectedSha256}, got ${actualSha256}`,
    );
  }

  let signToken = "";
  if (env.COSIGN_SIGN_TOKEN) {
    try {
      signToken = (await env.COSIGN_SIGN_TOKEN.get()).trim();
    } catch {
      throw new Error("Failed to read signing token from Secrets Store");
    }
  }

  let bundleText: string | null = null;
  if (signToken) {
    const signResp = await fetch(`${asuBase}/sign`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${signToken}`,
        "Content-Type": "application/json",
        Accept: "application/json",
      },
      body: JSON.stringify({
        bin_dir: asuJson.bin_dir,
        filename: img.name,
        expected_sha256: actualSha256,
      }),
    });
    if (!signResp.ok) {
      throw new Error(`Failed to sign image (HTTP ${signResp.status})`);
    }
    const rawBundle = await signResp.text();
    if (!rawBundle.trim()) {
      throw new Error("Signing service returned an empty Sigstore bundle");
    }
    let parsedBundle: unknown;
    try {
      parsedBundle = JSON.parse(rawBundle);
    } catch {
      throw new Error("Signing service returned invalid Sigstore bundle JSON");
    }
    if (
      !parsedBundle ||
      typeof parsedBundle !== "object" ||
      Array.isArray(parsedBundle) ||
      Object.keys(parsedBundle).length === 0
    ) {
      throw new Error("Signing service returned an empty Sigstore bundle");
    }
    bundleText = rawBundle;
  }

  const { profileSegment, binKey, bundleKey, metaKey } = buildCacheKeys(
    target,
    profile,
    features,
  );
  const publicFilename = headwiresFilename(img.name);
  const meta: CachedBuildMeta = {
    download_url: `/downloads/${OPENWRT_RELEASE}/${target}/${profileSegment}/${publicFilename}?v=${actualSha256.slice(0, 12)}`,
    ...(bundleText !== null
      ? {
          bundle_url: `/downloads/${OPENWRT_RELEASE}/${target}/${profileSegment}/${publicFilename}.sigstore.json?v=${actualSha256.slice(0, 12)}`,
        }
      : {}),
    filename: publicFilename,
    sha256: actualSha256,
    size: buf.byteLength,
    stock_openwrt_url: `${DOWNLOADS_BASE}/targets/${target}/`,
    built_at: new Date().toISOString(),
    features,
    feed_rev: feedRev,
    build_schema: BUILD_SCHEMA_VERSION,
  };

  const puts: Promise<unknown>[] = [
    env.IMAGES.put(binKey, buf, {
      httpMetadata: { contentType: "application/octet-stream" },
    }),
  ];
  if (bundleText !== null) {
    puts.push(
      env.IMAGES.put(bundleKey, bundleText, {
        httpMetadata: { contentType: "application/json; charset=utf-8" },
      }),
    );
  }
  await Promise.all(puts);
  await env.IMAGES.put(metaKey, JSON.stringify(meta), {
    httpMetadata: { contentType: "application/json; charset=utf-8" },
  });

  return meta;
}

async function handleBuildStart(request: Request, env: Env): Promise<Response> {
  if (request.method !== "POST") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "POST" },
    });
  }

  const allowed = await checkRateLimit(env.BUILD_LIMITER, `build:${clientIp(request)}`);
  if (!allowed) {
    return jsonResponse(
      { error: "Too many build requests. Please wait a minute and try again." },
      429,
      { "Retry-After": "60" },
    );
  }

  let body: { target?: unknown; profile?: unknown; features?: unknown };
  try {
    body = (await request.json()) as {
      target?: unknown;
      profile?: unknown;
      features?: unknown;
    };
  } catch {
    return jsonResponse({ error: "Invalid JSON request body" }, 400);
  }

  const target = typeof body.target === "string" ? body.target.trim() : "";
  const profile = typeof body.profile === "string" ? body.profile.trim() : "";
  if (!target || !profile) {
    return jsonResponse({ error: "Both target and profile are required" }, 400);
  }
  const features = normalizeFeatures(body.features);

  let catalog: CatalogCache;
  try {
    catalog = await loadCatalog(env);
  } catch (err) {
    const message = err instanceof Error ? err.message : "Failed to load device catalog";
    return jsonResponse({ error: message }, 502);
  }

  const device = catalog.devices.find(
    (d) => d.target === target && d.id === profile,
  );
  if (!device) {
    return jsonResponse(
      { error: `Unsupported device ${target}/${profile} for OpenWrt ${OPENWRT_RELEASE}` },
      400,
    );
  }

  const { metaKey } = buildCacheKeys(target, profile, features);
  const [cachedMetaObj, keyObj, adbHead] = await Promise.all([
    env.IMAGES.get(metaKey),
    env.IMAGES.get(`feed/${device.arch}/key.pub`),
    env.IMAGES.head(`feed/${device.arch}/packages.adb`),
  ]);

  const feedRev = feedRevisionFromObject(adbHead);
  if (!keyObj || !feedRev) {
    return jsonResponse(
      {
        error: `Headwires package feed for ${device.arch} is not published yet; run the feed workflow first`,
      },
      503,
    );
  }

  if (cachedMetaObj) {
    try {
      const cachedMeta = normalizeCachedMeta(
        (await cachedMetaObj.json()) as CachedBuildMeta,
      );
      if (isCachedBuildFresh(cachedMeta, feedRev, env)) {
        return jsonResponse({
          status: "ready",
          cached: true,
          ...cachedMeta,
          features,
        });
      }
    } catch {
      // Ignore corrupt cache metadata and rebuild.
    }
  }

  const pubKey = (await keyObj.text()).trim();
  if (!pubKey) {
    return jsonResponse(
      {
        error: `Headwires package feed key for ${device.arch} is empty; republish the feed`,
      },
      503,
    );
  }

  const packages = [
    ...HEADWIRES_PACKAGES,
    ...features.flatMap((f) => FEATURE_PACKAGES[f] ?? []),
  ];

  const asuPayload = {
    version: OPENWRT_RELEASE,
    target,
    profile,
    // Keep diff_packages: false so OpenWrt ImageBuilder preserves the profile's
    // DEFAULT_PACKAGES and DEVICE_PACKAGES and only applies our additions/removals.
    // (In openwrt/asu, diff_packages: true auto-negates every default package not
    // explicitly listed in `packages`.)
    diff_packages: false,
    packages,
    repositories: {
      headwires: `https://headwires.net/feed/${device.arch}/v/${feedRev}/packages.adb`,
    },
    repositories_mode: "append",
    repository_keys: [pubKey],
  };

  const asuBase = getAsuBase(env);
  let asuResp: Response;
  try {
    asuResp = await fetch(`${asuBase}/api/v1/build`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json",
      },
      body: JSON.stringify(asuPayload),
    });
  } catch (err) {
    const message = err instanceof Error ? err.message : "Failed to reach OpenWrt ASU";
    return jsonResponse({ error: message }, 502);
  }

  let asuJson: AsuBuildResponse = {};
  try {
    asuJson = (await asuResp.json()) as AsuBuildResponse;
  } catch {
    // Non-JSON response handled below.
  }

  if (asuResp.status === 202) {
    return jsonResponse(
      {
        status: "building",
        request_hash: asuJson.request_hash ?? "",
        target,
        profile,
        features,
        detail: asuJson.detail ?? "Queued on OpenWrt Attended Sysupgrade",
        ...(typeof asuJson.imagebuilder_status === "string" &&
        asuJson.imagebuilder_status.length > 0
          ? { imagebuilder_status: asuJson.imagebuilder_status }
          : {}),
        ...(typeof asuJson.queue_position === "number" &&
        Number.isFinite(asuJson.queue_position)
          ? { queue_position: asuJson.queue_position }
          : {}),
      },
      202,
    );
  }

  if (asuResp.status === 200) {
    try {
      const meta = await ingestAsuBuild(env, target, profile, features, feedRev, asuJson);
      return jsonResponse({
        status: "ready",
        cached: false,
        ...meta,
        features,
      });
    } catch (err) {
      const message = err instanceof Error ? err.message : "Failed to ingest built image";
      return jsonResponse({ error: message }, 502);
    }
  }

  const status = asuResp.status >= 400 && asuResp.status < 500 ? asuResp.status : 502;
  return jsonResponse(
    {
      error: asuJson.detail || `OpenWrt ASU build failed (HTTP ${asuResp.status})`,
      stderr: asuJson.stderr ? asuJson.stderr.slice(-1000) : undefined,
    },
    status,
  );
}

async function handleBuildPoll(
  request: Request,
  env: Env,
  hash: string,
  url: URL,
): Promise<Response> {
  if (request.method !== "GET") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "GET" },
    });
  }

  const target = (url.searchParams.get("target") ?? "").trim();
  const profile = (url.searchParams.get("profile") ?? "").trim();
  if (!target || !profile) {
    return jsonResponse({ error: "Query parameters target and profile are required" }, 400);
  }
  const features = parseFeaturesParam(url.searchParams.get("features"));

  let catalog: CatalogCache;
  try {
    catalog = await loadCatalog(env);
  } catch (err) {
    const message = err instanceof Error ? err.message : "Failed to load device catalog";
    return jsonResponse({ error: message }, 502);
  }

  const device = catalog.devices.find(
    (d) => d.target === target && d.id === profile,
  );
  if (!device) {
    return jsonResponse(
      { error: `Unsupported device ${target}/${profile} for OpenWrt ${OPENWRT_RELEASE}` },
      400,
    );
  }

  const { metaKey } = buildCacheKeys(target, profile, features);
  const [cachedMetaObj, feedRev] = await Promise.all([
    env.IMAGES.get(metaKey),
    getFeedRevision(env, device.arch),
  ]);
  if (cachedMetaObj && feedRev) {
    try {
      const cachedMeta = normalizeCachedMeta(
        (await cachedMetaObj.json()) as CachedBuildMeta,
      );
      if (isCachedBuildFresh(cachedMeta, feedRev, env)) {
        return jsonResponse({
          status: "ready",
          cached: true,
          ...cachedMeta,
          features,
        });
      }
    } catch {
      // Ignore corrupt cache metadata and poll ASU.
    }
  }

  const asuBase = getAsuBase(env);
  let asuResp: Response;
  try {
    asuResp = await fetch(`${asuBase}/api/v1/build/${hash}`, {
      headers: { Accept: "application/json" },
    });
  } catch (err) {
    const message = err instanceof Error ? err.message : "Failed to poll OpenWrt ASU";
    return jsonResponse({ error: message }, 502);
  }

  let asuJson: AsuBuildResponse = {};
  try {
    asuJson = (await asuResp.json()) as AsuBuildResponse;
  } catch {
    // Non-JSON response handled below.
  }

  if (asuResp.status === 202) {
    return jsonResponse(
      {
        status: "building",
        request_hash: hash,
        target,
        profile,
        features,
        detail: asuJson.detail ?? "Building image on OpenWrt ASU…",
        ...(typeof asuJson.imagebuilder_status === "string" &&
        asuJson.imagebuilder_status.length > 0
          ? { imagebuilder_status: asuJson.imagebuilder_status }
          : {}),
        ...(typeof asuJson.queue_position === "number" &&
        Number.isFinite(asuJson.queue_position)
          ? { queue_position: asuJson.queue_position }
          : {}),
      },
      202,
    );
  }

  if (asuResp.status === 200) {
    try {
      const meta = await ingestAsuBuild(
        env,
        target,
        profile,
        features,
        feedRev ?? "",
        asuJson,
      );
      return jsonResponse({
        status: "ready",
        cached: false,
        ...meta,
        features,
      });
    } catch (err) {
      const message = err instanceof Error ? err.message : "Failed to ingest built image";
      return jsonResponse({ error: message }, 502);
    }
  }

  const status = asuResp.status >= 400 && asuResp.status < 500 ? asuResp.status : 502;
  return jsonResponse(
    {
      error: asuJson.detail || `OpenWrt ASU build failed (HTTP ${asuResp.status})`,
      stderr: asuJson.stderr ? asuJson.stderr.slice(-1000) : undefined,
    },
    status,
  );
}

function parseFeaturesFromSegment(segment: string, profile: string): string[] {
  if (segment === profile) return [];
  const prefix = `${profile}--`;
  if (!segment.startsWith(prefix)) return [];
  return normalizeFeatures(segment.slice(prefix.length).split("-"));
}

async function handleCachedBuilds(
  request: Request,
  env: Env,
  url: URL,
): Promise<Response> {
  if (request.method !== "GET") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "GET" },
    });
  }

  const target = (url.searchParams.get("target") ?? "").trim();
  const profile = (url.searchParams.get("profile") ?? "").trim();
  if (!target || !profile) {
    return jsonResponse(
      { error: "Query parameters target and profile are required" },
      400,
    );
  }

  let catalog: CatalogCache;
  try {
    catalog = await loadCatalog(env);
  } catch (err) {
    const message =
      err instanceof Error ? err.message : "Failed to load device catalog";
    return jsonResponse({ error: message }, 502);
  }

  const device = catalog.devices.find(
    (d) => d.target === target && d.id === profile,
  );
  if (!device) {
    return jsonResponse(
      {
        error: `Unsupported device ${target}/${profile} for OpenWrt ${OPENWRT_RELEASE}`,
      },
      400,
    );
  }

  const currentFeedRev = await getFeedRevision(env, device.arch);
  if (!currentFeedRev) {
    return jsonResponse(
      {
        target,
        profile,
        cached: [],
      },
      200,
      {
        "Cache-Control": "no-store",
      },
    );
  }

  const basePrefix = `images/${OPENWRT_RELEASE}/${target}/`;
  const listPrefix = `${basePrefix}${profile}`;
  const matching: Array<{ key: string; segment: string }> = [];

  let cursor: string | undefined;
  do {
    const listed = await env.IMAGES.list({ prefix: listPrefix, cursor });
    for (const obj of listed.objects) {
      if (!obj.key.startsWith(basePrefix) || !obj.key.endsWith("/sysupgrade.json")) {
        continue;
      }
      const segment = obj.key.slice(
        basePrefix.length,
        obj.key.length - "/sysupgrade.json".length,
      );
      if (segment.includes("/")) continue;
      if (segment !== profile && !segment.startsWith(`${profile}--`)) {
        continue;
      }
      matching.push({ key: obj.key, segment });
    }
    cursor = listed.truncated ? listed.cursor : undefined;
  } while (cursor);

  const entries = await Promise.all(
    matching.map(async ({ key, segment }) => {
      const obj = await env.IMAGES.get(key);
      if (!obj) return null;
      try {
        const rawMeta = (await obj.json()) as CachedBuildMeta;
        if (
          !isCachedBuildFresh(rawMeta, currentFeedRev, env) ||
          typeof rawMeta.download_url !== "string" ||
          typeof rawMeta.filename !== "string" ||
          typeof rawMeta.sha256 !== "string" ||
          typeof rawMeta.size !== "number"
        ) {
          return null;
        }
        const meta = normalizeCachedMeta(rawMeta);
        const features = Array.isArray(meta.features)
          ? normalizeFeatures(meta.features)
          : parseFeaturesFromSegment(segment, profile);
        return {
          features,
          download_url: meta.download_url,
          ...(typeof meta.bundle_url === "string" && meta.bundle_url.length > 0
            ? { bundle_url: meta.bundle_url }
            : {}),
          filename: meta.filename,
          sha256: meta.sha256,
          size: meta.size,
          stock_openwrt_url:
            typeof meta.stock_openwrt_url === "string"
              ? meta.stock_openwrt_url
              : `${DOWNLOADS_BASE}/targets/${target}/`,
          built_at: typeof meta.built_at === "string" ? meta.built_at : "",
        };
      } catch {
        return null;
      }
    }),
  );

  const cached = entries
    .filter((entry): entry is NonNullable<typeof entry> => entry !== null)
    .sort((a, b) => {
      if (a.features.length !== b.features.length) {
        return a.features.length - b.features.length;
      }
      return a.features.join(",").localeCompare(b.features.join(","));
    });

  return jsonResponse(
    {
      target,
      profile,
      cached,
    },
    200,
    {
      "Cache-Control": "no-store",
    },
  );
}

function downloadHeaders(
  filename: string,
  size: number,
  httpEtag: string,
  contentType = "application/octet-stream",
  cacheControl = "public, max-age=31536000, immutable",
): Headers {
  return new Headers({
    "Content-Type": contentType,
    "Content-Disposition": `attachment; filename="${filename}"`,
    "Content-Length": String(size),
    "Cache-Control": cacheControl,
    ETag: httpEtag,
    "X-Content-Type-Options": "nosniff",
  });
}

async function handleDownloadToken(request: Request, env: Env): Promise<Response> {
  if (request.method !== "POST") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "POST" },
    });
  }

  const allowed = await checkRateLimit(
    env.DOWNLOAD_LIMITER,
    `dl-tok:${clientIp(request)}`,
  );
  if (!allowed) {
    return jsonResponse(
      { error: "Too many download requests. Please wait a minute and try again." },
      429,
      { "Retry-After": "60", "Cache-Control": "no-store" },
    );
  }

  let body: { download_url?: unknown; turnstile_token?: unknown };
  try {
    body = (await request.json()) as {
      download_url?: unknown;
      turnstile_token?: unknown;
    };
  } catch {
    return jsonResponse({ error: "Invalid JSON request body" }, 400, {
      "Cache-Control": "no-store",
    });
  }

  const rawDownloadUrl =
    typeof body.download_url === "string" ? body.download_url.trim() : "";
  const turnstileToken =
    typeof body.turnstile_token === "string" ? body.turnstile_token.trim() : "";

  if (!rawDownloadUrl) {
    return jsonResponse({ error: "download_url is required" }, 400, {
      "Cache-Control": "no-store",
    });
  }

  let parsedUrl: URL;
  try {
    parsedUrl = new URL(rawDownloadUrl, "https://headwires.net");
  } catch {
    return jsonResponse({ error: "Invalid download_url" }, 400, {
      "Cache-Control": "no-store",
    });
  }

  if (
    parsedUrl.origin !== "https://headwires.net" ||
    parsedUrl.pathname.includes("..") ||
    parsedUrl.pathname.includes("\\") ||
    !DOWNLOAD_PATH_RE.test(parsedUrl.pathname) ||
    parsedUrl.pathname.endsWith(".sigstore.json")
  ) {
    return jsonResponse({ error: "Invalid download_url" }, 400, {
      "Cache-Control": "no-store",
    });
  }

  const verification = await verifyTurnstile(env, turnstileToken, clientIp(request));
  if (!verification.ok) {
    return jsonResponse(
      { error: "Verification failed. Please complete the challenge and try again." },
      403,
      { "Cache-Control": "no-store" },
    );
  }

  if (!env.DOWNLOAD_SIGNING_SECRET) {
    return jsonResponse({ url: rawDownloadUrl }, 200, {
      "Cache-Control": "no-store",
    });
  }

  let secret: string;
  try {
    secret = (await env.DOWNLOAD_SIGNING_SECRET.get()).trim();
  } catch {
    return jsonResponse(
      { error: "Failed to read download signing secret" },
      503,
      { "Cache-Control": "no-store" },
    );
  }
  if (!secret) {
    return jsonResponse(
      { error: "Download signing secret is empty" },
      503,
      { "Cache-Control": "no-store" },
    );
  }

  const expSec = Math.floor(Date.now() / 1000) + DOWNLOAD_TOKEN_TTL_SEC;
  const token = await signDownloadToken(secret, parsedUrl.pathname, expSec);
  parsedUrl.searchParams.set("dl", token);
  const signedUrl = `${parsedUrl.pathname}${parsedUrl.search}`;

  return jsonResponse({ url: signedUrl }, 200, {
    "Cache-Control": "no-store",
  });
}

async function handleDownload(
  request: Request,
  env: Env,
  pathname: string,
  url: URL,
): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "GET, HEAD" },
    });
  }

  const allowed = await checkRateLimit(
    env.DOWNLOAD_LIMITER,
    `dl:${clientIp(request)}`,
  );
  if (!allowed) {
    return new Response(
      "Too many download requests. Please wait a minute and try again.",
      {
        status: 429,
        headers: {
          "Content-Type": "text/plain; charset=utf-8",
          "Retry-After": "60",
          "Cache-Control": "no-store",
          "X-Content-Type-Options": "nosniff",
        },
      },
    );
  }

  if (pathname.includes("..") || pathname.includes("\\")) {
    return new Response("Bad Request", { status: 400 });
  }

  const match = DOWNLOAD_PATH_RE.exec(pathname);
  if (!match) {
    return new Response("Not Found", { status: 404 });
  }

  const [, release, target, subtarget, profile, filename] = match;
  if (
    release.includes("..") ||
    target.includes("..") ||
    subtarget.includes("..") ||
    profile.includes("..") ||
    filename.includes("..")
  ) {
    return new Response("Bad Request", { status: 400 });
  }

  const isBundle = filename.endsWith(".sigstore.json");
  const isGated = !isBundle && Boolean(env.DOWNLOAD_SIGNING_SECRET);

  if (isGated && env.DOWNLOAD_SIGNING_SECRET) {
    let secret: string;
    try {
      secret = (await env.DOWNLOAD_SIGNING_SECRET.get()).trim();
    } catch {
      return new Response("Download service temporarily unavailable.", {
        status: 503,
        headers: {
          "Content-Type": "text/plain; charset=utf-8",
          "Cache-Control": "no-store",
          "X-Content-Type-Options": "nosniff",
        },
      });
    }
    if (!secret) {
      return new Response("Download service temporarily unavailable.", {
        status: 503,
        headers: {
          "Content-Type": "text/plain; charset=utf-8",
          "Cache-Control": "no-store",
          "X-Content-Type-Options": "nosniff",
        },
      });
    }
    const dlToken = url.searchParams.get("dl") ?? "";
    const valid = await verifyDownloadToken(secret, pathname, dlToken);
    if (!valid) {
      return new Response(
        "Download verification required or expired. Please download from https://headwires.net.",
        {
          status: 403,
          headers: {
            "Content-Type": "text/plain; charset=utf-8",
            "Cache-Control": "no-store",
            "X-Content-Type-Options": "nosniff",
          },
        },
      );
    }
  }

  const key = isBundle
    ? `images/${release}/${target}/${subtarget}/${profile}/sysupgrade.sigstore.json`
    : `images/${release}/${target}/${subtarget}/${profile}/sysupgrade.bin`;
  const contentType = isBundle
    ? "application/json; charset=utf-8"
    : "application/octet-stream";
  const cacheControl = isGated
    ? "private, no-store"
    : "public, max-age=31536000, immutable";

  if (request.method === "HEAD") {
    const head = await env.IMAGES.head(key);
    if (!head) {
      return new Response("Not Found", { status: 404 });
    }
    return new Response(null, {
      status: 200,
      headers: downloadHeaders(
        filename,
        head.size,
        head.httpEtag,
        contentType,
        cacheControl,
      ),
    });
  }

  const object = await env.IMAGES.get(key);
  if (!object) {
    return new Response("Not Found", { status: 404 });
  }

  return new Response(object.body, {
    status: 200,
    headers: downloadHeaders(
      filename,
      object.size,
      object.httpEtag,
      contentType,
      cacheControl,
    ),
  });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    const { pathname } = url;

    if (pathname === "/cosign.pub") {
      return handleCosignPub(request, env);
    }

    if (pathname === "/api/devices") {
      return handleDevices(request, env);
    }

    if (pathname === "/api/cached") {
      return handleCachedBuilds(request, env, url);
    }

    if (pathname === "/api/build") {
      return handleBuildStart(request, env);
    }

    if (pathname === "/api/download-token") {
      return handleDownloadToken(request, env);
    }

    const pollMatch = BUILD_POLL_RE.exec(pathname);
    if (pollMatch) {
      return handleBuildPoll(request, env, pollMatch[1], url);
    }

    if (pathname.startsWith("/feed/")) {
      return handleFeed(request, env, pathname);
    }

    if (pathname.startsWith("/downloads/")) {
      return handleDownload(request, env, pathname, url);
    }

    if (
      (request.method === "GET" || request.method === "HEAD") &&
      pathname.startsWith("/device/")
    ) {
      return env.ASSETS.fetch(new Request(new URL("/", request.url), request));
    }

    return env.ASSETS.fetch(request);
  },
} satisfies ExportedHandler<Env>;
