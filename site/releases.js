"use strict";

// Classic scripts also work when index.html is opened directly from disk.
const Cinlum = (() => {
  const packages = {
    "macos-arm64": ".zip",
    "macos-x64": ".zip",
    "windows-x64": ".zip",
    "linux-x64": ".tar.gz",
    "linux-arm64": ".tar.gz",
    android: ".apk",
    source: ".tar.gz",
  };

  function parseRelease(repo, item) {
    if (item?.draft !== false || !item.published_at || !Array.isArray(item.assets)) return;
    const published = Date.parse(item.published_at);
    if (!Number.isFinite(published)) return;
    const match = /^v(\d+\.\d+\.\d+(-nightly\.\d{8}\.\d+)?)$/.exec(item.tag_name);
    if (!match || item.prerelease !== Boolean(match[2])) return;

    const downloads = {};
    for (const [platform, extension] of Object.entries(packages)) {
      const name = `Cinlum-${match[1]}-${platform}${extension}`;
      const asset = item.assets.find(a => a?.name === name);
      if (asset?.state !== "uploaded" || !(asset.size > 0)) continue;
      // Only trust the API's actual link, for this precise repository, tag and file.
      if (asset.browser_download_url === `${repo}/releases/download/${item.tag_name}/${name}`) {
        downloads[platform] = asset.browser_download_url;
      }
    }
    return {
      published,
      channel: item.prerelease ? "nightly" : "stable",
      tag: item.tag_name,
      downloads,
    };
  }

  function selectReleases(repo, items) {
    if (!Array.isArray(items)) throw new TypeError("Invalid GitHub release list");
    const newest = {};
    for (const item of items) {
      const release = parseRelease(repo, item);
      if (release && release.published > (newest[release.channel]?.published ?? -Infinity)) {
        newest[release.channel] = release;
      }
    }
    return [newest.stable, newest.nightly].filter(Boolean);
  }

  async function loadReleases(repo, request = fetch) {
    const endpoint = `https://api.github.com/repos${new URL(repo).pathname}/releases`;
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 9000);
    try {
      const options = { signal: controller.signal, credentials: "omit" };
      const response = await request(`${endpoint}?per_page=100`, options);
      if (!response.ok) throw new Error("Cannot list releases");
      const releases = selectReleases(repo, await response.json());
      // Frequent nightlies can push the stable build off the first page.
      // The workflow marks each promoted stable build as GitHub's latest.
      if (releases[0]?.channel !== "stable" && response.headers.get("Link")?.includes('rel="next"')) {
        const latest = await request(`${endpoint}/latest`, options);
        if (latest.status === 404) return releases;
        if (!latest.ok) throw new Error("Cannot check stable release");
        const stable = parseRelease(repo, await latest.json());
        if (stable?.channel === "stable") releases.unshift(stable);
      }
      return releases;
    } finally {
      clearTimeout(timeout);
    }
  }

  function detectDevice(nav, hints = {}) {
    const ua = nav.userAgent || "";
    const system = `${nav.userAgentData?.platform || nav.platform || ""} ${ua}`;
    let os;
    if (/iPhone|iPad|iPod|tvOS|AppleTV|\biOS\b/i.test(system) ||
        (/Mac/i.test(system) && nav.maxTouchPoints > 1)) os = "apple";
    else if (/Android/i.test(system)) os = "android";
    else if (/CrOS|Chrome OS/i.test(system)) os = null;
    else if (/Windows|Win32|Win64/i.test(system)) os = "windows";
    else if (/Mac/i.test(system)) os = "macos";
    else if (/Linux/i.test(system)) os = "linux";
    else os = null;

    // Safari and Firefox report "Intel Mac" even on Apple silicon.
    let arch = null;
    if (hints.bitness === "64" && hints.architecture === "arm") arch = "arm64";
    else if (hints.bitness === "64" && hints.architecture === "x86") arch = "x64";
    else if (!hints.architecture) {
      if (/aarch64|arm64/i.test(system)) arch = "arm64";
      else if (os !== "macos" && /x86_64|amd64|Win64|\bx64\b/i.test(system)) arch = "x64";
    }
    return { os, arch };
  }

  function recommendedPackage(release, { os, arch }) {
    const key = os === "android" ? os : `${os}-${arch}`;
    return release?.downloads[key] ? key : null;
  }

  return { loadReleases, selectReleases, detectDevice, recommendedPackage };
})();

if (typeof module !== "undefined") module.exports = Cinlum;
