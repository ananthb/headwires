(() => {
  "use strict";

  const OPENWRT_DOWNLOADS_BASE = "https://downloads.openwrt.org/releases";
  const ARCH_OPTIONS = ["all", "aarch64", "armv7", "x86_64"];
  const PAGE_SIZE = 100;
  const POLL_INTERVAL_MS = 2500;

  const state = {
    release: "25.12.6",
    devices: [],
    feedArches: [],
    query: "",
    arch: "all",
    visibleCount: PAGE_SIZE,
    selectedKey: null,
    selectedDevice: null,
    pollTimer: null,
    activeBuildToken: 0,
    buildResults: new Map(),
  };

  const els = {
    headerSubtitle: document.getElementById("header-subtitle"),
    metaOpenwrt: document.getElementById("meta-openwrt"),
    metaCount: document.getElementById("meta-count"),
    metaFeeds: document.getElementById("meta-feeds"),
    feedBanner: document.getElementById("feed-banner"),
    searchInput: document.getElementById("device-search"),
    archFilters: document.getElementById("arch-filters"),
    resultsSummary: document.getElementById("results-summary"),
    statusMessage: document.getElementById("status-message"),
    deviceList: document.getElementById("device-list"),
    loadMoreWrap: document.getElementById("load-more-wrap"),
    loadMoreBtn: document.getElementById("load-more-btn"),
    detailEmpty: document.getElementById("detail-empty"),
    detailContent: document.getElementById("detail-content"),
    detailVendor: document.getElementById("detail-vendor"),
    detailTitle: document.getElementById("detail-title"),
    detailArch: document.getElementById("detail-arch"),
    detailTarget: document.getElementById("detail-target"),
    detailProfile: document.getElementById("detail-profile"),
    detailOpenwrtArch: document.getElementById("detail-openwrt-arch"),
    detailRelease: document.getElementById("detail-release"),
    detailStockLink: document.getElementById("detail-stock-link"),
    buildBtn: document.getElementById("build-btn"),
    buildStatus: document.getElementById("build-status"),
    buildStatusTitle: document.getElementById("build-status-title"),
    buildStatusDetail: document.getElementById("build-status-detail"),
    buildError: document.getElementById("build-error"),
    buildResult: document.getElementById("build-result"),
    resultBadge: document.getElementById("result-badge"),
    resultSize: document.getElementById("result-size"),
    resultDownload: document.getElementById("result-download"),
    resultFilename: document.getElementById("result-filename"),
    resultSha256: document.getElementById("result-sha256"),
    copyShaBtn: document.getElementById("copy-sha-btn"),
    resultCliCmd: document.getElementById("result-cli-cmd"),
  };

  function deviceKey(device) {
    return `${device.target}:${device.id}`;
  }

  function formatBytes(bytes) {
    if (!bytes || bytes <= 0) return "—";
    const units = ["B", "KiB", "MiB", "GiB"];
    let val = bytes;
    let idx = 0;
    while (val >= 1024 && idx < units.length - 1) {
      val /= 1024;
      idx += 1;
    }
    return `${val.toFixed(idx === 0 ? 0 : 2)} ${units[idx]}`;
  }

  function createEl(tag, className, text) {
    const el = document.createElement(tag);
    if (className) el.className = className;
    if (text !== undefined) el.textContent = text;
    return el;
  }

  function stopPolling() {
    if (state.pollTimer !== null) {
      clearTimeout(state.pollTimer);
      state.pollTimer = null;
    }
    state.activeBuildToken += 1;
  }

  function getFilteredDevices() {
    const query = state.query.trim().toLowerCase();
    const terms = query ? query.split(/\s+/).filter(Boolean) : [];

    return state.devices.filter((device) => {
      if (state.arch !== "all" && device.arch !== state.arch) {
        return false;
      }
      if (terms.length === 0) return true;

      const haystack = `${device.title} ${device.vendor} ${device.model} ${device.target} ${device.id} ${device.arch} ${device.openwrt_arch}`.toLowerCase();
      return terms.every((term) => haystack.includes(term));
    });
  }

  function renderArchFilters() {
    const counts = { all: state.devices.length, aarch64: 0, armv7: 0, x86_64: 0 };
    for (const device of state.devices) {
      if (counts[device.arch] !== undefined) {
        counts[device.arch] += 1;
      }
    }

    els.archFilters.textContent = "";
    for (const arch of ARCH_OPTIONS) {
      const label = arch === "all" ? `All (${counts.all})` : `${arch} (${counts[arch]})`;
      const btn = createEl(
        "button",
        `filter-btn${state.arch === arch ? " active" : ""}`,
        label,
      );
      btn.type = "button";
      btn.addEventListener("click", () => {
        state.arch = arch;
        state.visibleCount = PAGE_SIZE;
        renderArchFilters();
        renderDeviceList();
      });
      els.archFilters.appendChild(btn);
    }
  }

  function renderDeviceList() {
    const filtered = getFilteredDevices();
    els.deviceList.textContent = "";

    if (filtered.length === 0) {
      els.resultsSummary.textContent = `0 of ${state.devices.length} devices`;
      els.statusMessage.textContent = "No matching routers found.";
      els.statusMessage.classList.remove("hidden");
      els.loadMoreWrap.classList.add("hidden");
      return;
    }

    els.statusMessage.classList.add("hidden");
    const slice = filtered.slice(0, state.visibleCount);
    els.resultsSummary.textContent =
      filtered.length === state.devices.length
        ? `Showing ${slice.length} of ${filtered.length} supported OpenWrt ${state.release} devices`
        : `Showing ${slice.length} of ${filtered.length} matching devices (${state.devices.length} total)`;

    const frag = document.createDocumentFragment();
    for (const device of slice) {
      const key = deviceKey(device);
      const row = createEl(
        "button",
        `device-row${state.selectedKey === key ? " selected" : ""}`,
      );
      row.type = "button";
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", String(state.selectedKey === key));

      const main = createEl("div", "device-row-main");
      main.appendChild(createEl("div", "device-row-title", device.title));
      main.appendChild(
        createEl("div", "device-row-meta", `${device.target} · ${device.id}`),
      );
      row.appendChild(main);
      row.appendChild(createEl("span", "arch-badge", device.arch));

      row.addEventListener("click", () => selectDevice(device));
      frag.appendChild(row);
    }
    els.deviceList.appendChild(frag);

    if (filtered.length > slice.length) {
      const remaining = filtered.length - slice.length;
      els.loadMoreBtn.textContent = `Show more (${remaining} remaining)`;
      els.loadMoreWrap.classList.remove("hidden");
    } else {
      els.loadMoreWrap.classList.add("hidden");
    }
  }

  function resetBuildUI() {
    els.buildStatus.classList.add("hidden");
    els.buildError.classList.add("hidden");
    els.buildError.textContent = "";
    els.buildResult.classList.add("hidden");
    els.buildBtn.disabled = false;
    els.buildBtn.textContent = "Build & Download Sysupgrade Image";
  }

  function showBuildStatus(title, detail) {
    els.buildError.classList.add("hidden");
    els.buildResult.classList.add("hidden");
    els.buildStatusTitle.textContent = title;
    els.buildStatusDetail.textContent = detail || "";
    els.buildStatus.classList.remove("hidden");
    els.buildBtn.disabled = true;
    els.buildBtn.textContent = "Building…";
  }

  function showBuildError(message) {
    els.buildStatus.classList.add("hidden");
    els.buildError.textContent = message;
    els.buildError.classList.remove("hidden");
    els.buildBtn.disabled = false;
    els.buildBtn.textContent = "Retry Build";
  }

  function showBuildResult(result) {
    els.buildStatus.classList.add("hidden");
    els.buildError.classList.add("hidden");
    els.buildBtn.disabled = false;
    els.buildBtn.textContent = "Build & Download Sysupgrade Image";

    els.resultBadge.textContent = result.cached ? "Cached in R2" : "Freshly Built";
    els.resultSize.textContent = formatBytes(result.size);
    els.resultDownload.href = result.download_url;
    els.resultDownload.setAttribute("download", result.filename);
    els.resultFilename.textContent = result.filename;
    els.resultSha256.textContent = result.sha256;
    els.resultCliCmd.textContent = `scp ${result.filename} root@192.168.1.1:/tmp/\nssh root@192.168.1.1 "sysupgrade -n /tmp/${result.filename}"`;

    els.buildResult.classList.remove("hidden");
  }

  function selectDevice(device) {
    stopPolling();
    const key = deviceKey(device);
    state.selectedKey = key;
    state.selectedDevice = device;

    els.detailEmpty.classList.add("hidden");
    els.detailContent.classList.remove("hidden");

    els.detailVendor.textContent = device.vendor;
    els.detailTitle.textContent = device.model;
    els.detailArch.textContent = device.arch;
    els.detailTarget.textContent = device.target;
    els.detailProfile.textContent = device.id;
    els.detailOpenwrtArch.textContent = device.openwrt_arch;
    els.detailRelease.textContent = state.release;
    els.detailStockLink.href = `${OPENWRT_DOWNLOADS_BASE}/${state.release}/targets/${device.target}/`;

    resetBuildUI();

    const cached = state.buildResults.get(key);
    if (cached) {
      showBuildResult(cached);
    }

    renderDeviceList();
  }

  async function pollBuild(device, requestHash, token) {
    if (token !== state.activeBuildToken) return;

    const params = new URLSearchParams({
      target: device.target,
      profile: device.id,
    });

    try {
      const resp = await fetch(`/api/build/${requestHash}?${params.toString()}`, {
        headers: { Accept: "application/json" },
      });
      const data = await resp.json().catch(() => ({}));

      if (token !== state.activeBuildToken) return;

      if (resp.status === 202 || data.status === "building") {
        showBuildStatus(
          "Building image on OpenWrt ASU…",
          data.detail || "Compiling and packaging sysupgrade image…",
        );
        state.pollTimer = setTimeout(
          () => pollBuild(device, requestHash, token),
          POLL_INTERVAL_MS,
        );
        return;
      }

      if (resp.ok && data.status === "ready") {
        state.buildResults.set(deviceKey(device), data);
        showBuildResult(data);
        return;
      }

      showBuildError(data.error || `Build failed (HTTP ${resp.status})`);
    } catch (err) {
      if (token !== state.activeBuildToken) return;
      showBuildError(`Network error while polling build: ${err.message}`);
    }
  }

  async function startBuild() {
    const device = state.selectedDevice;
    if (!device) return;

    stopPolling();
    const token = state.activeBuildToken;
    showBuildStatus("Requesting image…", `Checking R2 cache for ${device.target} / ${device.id}`);

    try {
      const resp = await fetch("/api/build", {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Accept: "application/json",
        },
        body: JSON.stringify({
          target: device.target,
          profile: device.id,
        }),
      });
      const data = await resp.json().catch(() => ({}));

      if (token !== state.activeBuildToken) return;

      if (resp.ok && data.status === "ready") {
        state.buildResults.set(deviceKey(device), data);
        showBuildResult(data);
        return;
      }

      if (resp.status === 202 && data.request_hash) {
        showBuildStatus(
          "Queued on OpenWrt ASU…",
          data.detail || "Waiting for upstream Attended Sysupgrade worker…",
        );
        state.pollTimer = setTimeout(
          () => pollBuild(device, data.request_hash, token),
          POLL_INTERVAL_MS,
        );
        return;
      }

      showBuildError(data.error || `Build request failed (HTTP ${resp.status})`);
    } catch (err) {
      if (token !== state.activeBuildToken) return;
      showBuildError(`Network error starting build: ${err.message}`);
    }
  }

  async function copySha256() {
    const sha = els.resultSha256.textContent;
    if (!sha) return;
    try {
      await navigator.clipboard.writeText(sha);
      els.copyShaBtn.textContent = "Copied!";
      els.copyShaBtn.classList.add("copied");
      setTimeout(() => {
        els.copyShaBtn.textContent = "Copy";
        els.copyShaBtn.classList.remove("copied");
      }, 1800);
    } catch {
      els.copyShaBtn.textContent = "Copy failed";
    }
  }

  function updateFeedBanner(feedArches) {
    const missing = ["aarch64", "armv7", "x86_64"].filter(
      (a) => !feedArches.includes(a),
    );
    if (missing.length === 0) {
      els.feedBanner.classList.add("hidden");
      return;
    }

    els.feedBanner.textContent = "";
    const strong = createEl("strong", "", "Package feed status: ");
    els.feedBanner.appendChild(strong);
    if (feedArches.length === 0) {
      els.feedBanner.appendChild(
        document.createTextNode(
          "No Headwires .apk package feeds are published in R2 yet. Run the Build Package Feed workflow to enable on-demand image builds.",
        ),
      );
    } else {
      els.feedBanner.appendChild(
        document.createTextNode(
          `Published feeds: ${feedArches.join(", ")}. Pending architectures: ${missing.join(", ")}.`,
        ),
      );
    }
    els.feedBanner.classList.remove("hidden");
  }

  async function init() {
    els.searchInput.addEventListener("input", (event) => {
      state.query = event.target.value;
      state.visibleCount = PAGE_SIZE;
      renderDeviceList();
    });

    els.loadMoreBtn.addEventListener("click", () => {
      state.visibleCount += PAGE_SIZE;
      renderDeviceList();
    });

    els.buildBtn.addEventListener("click", startBuild);
    els.copyShaBtn.addEventListener("click", copySha256);

    try {
      const resp = await fetch("/api/devices", {
        headers: { Accept: "application/json" },
      });
      if (!resp.ok) {
        throw new Error(`HTTP ${resp.status}`);
      }
      const data = await resp.json();
      state.release = data.release || "25.12.6";
      state.devices = Array.isArray(data.devices) ? data.devices : [];
      state.feedArches = Array.isArray(data.feed_arches) ? data.feed_arches : [];

      els.metaOpenwrt.textContent = state.release;
      els.metaCount.textContent = String(data.count ?? state.devices.length);
      els.metaFeeds.textContent =
        state.feedArches.length > 0 ? `${state.feedArches.length}/3 ready` : "0/3 ready";
      els.headerSubtitle.textContent = `${state.devices.length} supported OpenWrt ${state.release} devices · on-demand ASU builds cached in R2`;

      updateFeedBanner(state.feedArches);
      renderArchFilters();
      renderDeviceList();
    } catch (err) {
      els.metaCount.textContent = "Error";
      els.resultsSummary.textContent = "Catalog unavailable";
      els.statusMessage.textContent = `Failed to load OpenWrt device catalog (${err.message}).`;
      els.statusMessage.classList.remove("hidden");
    }
  }

  init();
})();
