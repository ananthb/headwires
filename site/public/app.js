(() => {
  "use strict";

  const state = {
    manifest: null,
    query: "",
    vendor: "all",
  };

  const els = {
    metaRelease: document.getElementById("meta-release"),
    metaOpenwrt: document.getElementById("meta-openwrt"),
    metaBuilt: document.getElementById("meta-built"),
    placeholderBanner: document.getElementById("placeholder-banner"),
    searchInput: document.getElementById("device-search"),
    vendorFilters: document.getElementById("vendor-filters"),
    statusMessage: document.getElementById("status-message"),
    deviceGrid: document.getElementById("device-grid"),
  };

  function formatBytes(bytes) {
    if (!bytes || bytes <= 0) return "Not built yet";
    const units = ["B", "KiB", "MiB", "GiB"];
    let val = bytes;
    let idx = 0;
    while (val >= 1024 && idx < units.length - 1) {
      val /= 1024;
      idx += 1;
    }
    return `${val.toFixed(idx === 0 ? 0 : 2)} ${units[idx]}`;
  }

  function formatDate(iso) {
    if (!iso || iso.startsWith("1970-01-01")) return "—";
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return iso;
    return date.toISOString().slice(0, 10);
  }

  function createEl(tag, className, text) {
    const el = document.createElement(tag);
    if (className) el.className = className;
    if (text !== undefined) el.textContent = text;
    return el;
  }

  function renderVendorFilters(devices) {
    const vendors = Array.from(new Set(devices.map((d) => d.vendor))).sort();
    els.vendorFilters.textContent = "";

    if (vendors.length <= 1) {
      return;
    }

    const allOptions = ["all", ...vendors];
    for (const vendor of allOptions) {
      const btn = createEl(
        "button",
        `filter-btn${state.vendor === vendor ? " active" : ""}`,
        vendor === "all" ? "All vendors" : vendor,
      );
      btn.type = "button";
      btn.addEventListener("click", () => {
        state.vendor = vendor;
        renderVendorFilters(devices);
        renderDevices();
      });
      els.vendorFilters.appendChild(btn);
    }
  }

  function renderDeviceCard(device, isPlaceholder) {
    const card = createEl("article", "device-card");

    const head = createEl("div", "device-head");
    head.appendChild(createEl("h2", "device-name", device.name));
    head.appendChild(createEl("span", "vendor-tag", device.vendor));
    card.appendChild(head);

    const specs = createEl("dl", "device-specs");
    const specItems = [
      ["Target", `${device.target}/${device.subtarget}`],
      ["Profile", device.profile],
      ["Image Size", formatBytes(device.size)],
      ["Filename", device.filename],
    ];
    for (const [label, value] of specItems) {
      const wrap = createEl("div");
      wrap.appendChild(createEl("dt", "", label));
      wrap.appendChild(createEl("dd", "", value));
      specs.appendChild(wrap);
    }
    card.appendChild(specs);

    const checksumBox = createEl("div", "checksum-box");
    const checksumHeader = createEl("div", "checksum-header");
    checksumHeader.appendChild(createEl("span", "checksum-label", "SHA-256"));

    if (device.sha256) {
      const copyBtn = createEl("button", "copy-btn", "Copy");
      copyBtn.type = "button";
      copyBtn.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(device.sha256);
          copyBtn.textContent = "Copied!";
          copyBtn.classList.add("copied");
          setTimeout(() => {
            copyBtn.textContent = "Copy";
            copyBtn.classList.remove("copied");
          }, 1800);
        } catch {
          copyBtn.textContent = "Copy failed";
        }
      });
      checksumHeader.appendChild(copyBtn);
    }
    checksumBox.appendChild(checksumHeader);
    checksumBox.appendChild(
      createEl(
        "p",
        "checksum-value",
        device.sha256 || "Pending first image build",
      ),
    );
    card.appendChild(checksumBox);

    const actions = createEl("div", "device-actions");
    const downloadable = !isPlaceholder && device.size > 0 && Boolean(device.url_path);
    const dlLink = createEl(
      "a",
      `btn-primary${downloadable ? "" : " disabled"}`,
      downloadable ? "Download sysupgrade.bin" : "Build pending",
    );
    if (downloadable) {
      dlLink.href = device.url_path;
      dlLink.setAttribute("download", device.filename);
    } else {
      dlLink.setAttribute("aria-disabled", "true");
    }
    actions.appendChild(dlLink);

    if (device.stock_openwrt_url) {
      const stockLink = createEl("a", "btn-secondary", "Stock OpenWrt");
      stockLink.href = device.stock_openwrt_url;
      stockLink.target = "_blank";
      stockLink.rel = "noopener noreferrer";
      actions.appendChild(stockLink);
    }

    card.appendChild(actions);
    return card;
  }

  function renderDevices() {
    if (!state.manifest) return;

    const query = state.query.trim().toLowerCase();
    const filtered = state.manifest.devices.filter((device) => {
      if (state.vendor !== "all" && device.vendor !== state.vendor) {
        return false;
      }
      if (!query) return true;
      const haystack = [
        device.name,
        device.vendor,
        device.id,
        device.target,
        device.subtarget,
        device.profile,
      ]
        .join(" ")
        .toLowerCase();
      return haystack.includes(query);
    });

    els.deviceGrid.textContent = "";

    if (filtered.length === 0) {
      els.statusMessage.textContent = "No matching routers found.";
      els.statusMessage.classList.remove("hidden");
      return;
    }

    els.statusMessage.classList.add("hidden");
    const isPlaceholder = Boolean(state.manifest.placeholder);
    for (const device of filtered) {
      els.deviceGrid.appendChild(renderDeviceCard(device, isPlaceholder));
    }
  }

  async function init() {
    els.searchInput.addEventListener("input", (event) => {
      state.query = event.target.value;
      renderDevices();
    });

    try {
      const resp = await fetch("/api/manifest.json", {
        headers: { Accept: "application/json" },
      });
      if (!resp.ok) {
        throw new Error(`HTTP ${resp.status}`);
      }
      const manifest = await resp.json();
      state.manifest = manifest;

      els.metaRelease.textContent = manifest.release || "—";
      els.metaOpenwrt.textContent = manifest.openwrt_release || "—";
      els.metaBuilt.textContent = formatDate(manifest.built_at);

      if (manifest.placeholder) {
        els.placeholderBanner.classList.remove("hidden");
      } else {
        els.placeholderBanner.classList.add("hidden");
      }

      renderVendorFilters(manifest.devices || []);
      renderDevices();
    } catch (err) {
      els.metaRelease.textContent = "Error";
      els.statusMessage.textContent = `Failed to load firmware manifest (${err.message}).`;
      els.statusMessage.classList.remove("hidden");
    }
  }

  init();
})();
