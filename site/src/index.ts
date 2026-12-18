export interface Env {
  IMAGES: R2Bucket;
  ASSETS: Fetcher;
}

interface DeviceManifestEntry {
  id: string;
  name: string;
  vendor: string;
  target: string;
  subtarget: string;
  profile: string;
  filename: string;
  url_path: string;
  sha256: string;
  size: number;
  stock_openwrt_url: string;
}

interface ImageManifest {
  release: string;
  openwrt_release: string;
  built_at: string;
  placeholder?: boolean;
  devices: DeviceManifestEntry[];
}

const PLACEHOLDER_MANIFEST: ImageManifest = {
  release: "0.1.0-dev",
  openwrt_release: "25.12.5",
  built_at: "1970-01-01T00:00:00Z",
  placeholder: true,
  devices: [
    {
      id: "glinet_gl-mt3000",
      name: "GL.iNet Beryl AX (GL-MT3000)",
      vendor: "GL.iNet",
      target: "mediatek",
      subtarget: "filogic",
      profile: "glinet_gl-mt3000",
      filename: "headwires-0.1.0-dev-glinet_gl-mt3000-sysupgrade.bin",
      url_path: "/downloads/0.1.0-dev/headwires-0.1.0-dev-glinet_gl-mt3000-sysupgrade.bin",
      sha256: "",
      size: 0,
      stock_openwrt_url:
        "https://downloads.openwrt.org/releases/25.12.5/targets/mediatek/filogic/",
    },
    {
      id: "glinet_gl-mt6000",
      name: "GL.iNet Flint 2 (GL-MT6000)",
      vendor: "GL.iNet",
      target: "mediatek",
      subtarget: "filogic",
      profile: "glinet_gl-mt6000",
      filename: "headwires-0.1.0-dev-glinet_gl-mt6000-sysupgrade.bin",
      url_path: "/downloads/0.1.0-dev/headwires-0.1.0-dev-glinet_gl-mt6000-sysupgrade.bin",
      sha256: "",
      size: 0,
      stock_openwrt_url:
        "https://downloads.openwrt.org/releases/25.12.5/targets/mediatek/filogic/",
    },
  ],
};

// Strict validation for /downloads/<release>/<filename>.
// Rejects path traversal (".."), encoded slashes, and unexpected characters.
const DOWNLOAD_PATH_RE =
  /^\/downloads\/([A-Za-z0-9][A-Za-z0-9._-]{0,63})\/([A-Za-z0-9][A-Za-z0-9._-]{0,127}-sysupgrade\.bin)$/;

async function handleManifest(request: Request, env: Env): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "GET, HEAD" },
    });
  }

  const headers = new Headers({
    "Content-Type": "application/json; charset=utf-8",
    "Cache-Control": "public, max-age=60",
    "X-Content-Type-Options": "nosniff",
  });

  const object = await env.IMAGES.get("manifest.json");
  if (!object) {
    const body = JSON.stringify(PLACEHOLDER_MANIFEST, null, 2);
    return new Response(request.method === "HEAD" ? null : body, {
      status: 200,
      headers,
    });
  }

  headers.set("ETag", object.httpEtag);
  return new Response(request.method === "HEAD" ? null : object.body, {
    status: 200,
    headers,
  });
}

async function handleDownload(
  request: Request,
  env: Env,
  pathname: string,
): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: { Allow: "GET, HEAD" },
    });
  }

  if (pathname.includes("..") || pathname.includes("\\")) {
    return new Response("Bad Request", { status: 400 });
  }

  const match = DOWNLOAD_PATH_RE.exec(pathname);
  if (!match) {
    return new Response("Not Found", { status: 404 });
  }

  const [, release, filename] = match;
  if (release.includes("..") || filename.includes("..")) {
    return new Response("Bad Request", { status: 400 });
  }

  const key = `${release}/${filename}`;

  if (request.method === "HEAD") {
    const head = await env.IMAGES.head(key);
    if (!head) {
      return new Response("Not Found", { status: 404 });
    }
    return new Response(null, {
      status: 200,
      headers: downloadHeaders(filename, head.size, head.httpEtag),
    });
  }

  const object = await env.IMAGES.get(key);
  if (!object) {
    return new Response("Not Found", { status: 404 });
  }

  return new Response(object.body, {
    status: 200,
    headers: downloadHeaders(filename, object.size, object.httpEtag),
  });
}

function downloadHeaders(filename: string, size: number, httpEtag: string): Headers {
  return new Headers({
    "Content-Type": "application/octet-stream",
    "Content-Disposition": `attachment; filename="${filename}"`,
    "Content-Length": String(size),
    "Cache-Control": "public, max-age=31536000, immutable",
    ETag: httpEtag,
    "X-Content-Type-Options": "nosniff",
  });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);

    if (url.pathname === "/api/manifest.json") {
      return handleManifest(request, env);
    }

    if (url.pathname.startsWith("/downloads/")) {
      return handleDownload(request, env, url.pathname);
    }

    return env.ASSETS.fetch(request);
  },
} satisfies ExportedHandler<Env>;
