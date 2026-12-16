"use strict";

const repo = document.querySelector("#repository").href;
const testSite = repo.endsWith("/cinlum-release-test");
const buildGuide = repo + "/blob/main/docs/BUILDING.md";
const primary = document.querySelector("#primary");
const statusLine = document.querySelector("#status");
const info = document.querySelector("#release-info");
const packages = document.querySelector("#packages");
const channels = document.querySelector("#channels");
const source = document.querySelector("#source");
const platforms = [
  ["macos", "macOS", "macOS 15+ · Requires mpv", { arm64: "Apple silicon" }],
  ["windows", "Windows", "Portable ZIP · Requires libmpv-2.dll", { x64: "x64" }],
  ["linux", "Linux", "tar.gz archive · Requires libmpv", { x64: "x64", arm64: "ARM64" }],
  ["android", "Android", "Android 8+ · ARM64 and x86_64" + (testSite ? " · Test signing key" : ""), { universal: "APK" }],
];

for (const link of document.querySelectorAll("[data-path]")) link.href = repo + link.dataset.path;

function element(tag, text) {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
}

function setAction(label, url, icon) {
  primary.querySelector("span").textContent = label;
  primary.querySelector("use").setAttribute("href", "#" + icon);
  primary.href = url;
}

function showPlatforms(release, device) {
  packages.replaceChildren();
  const recommendation = Cinlum.recommendedPackage(release, device);
  for (const [os, name, requirements, builds] of platforms) {
    const row = document.createElement("div");
    row.className = "platform";
    const title = document.createElement("div");
    title.append(element("h3", name), element("p", requirements));
    row.append(title);

    for (const [arch, label] of Object.entries(builds)) {
      const key = os === "android" ? os : os + "-" + arch;
      const url = release?.downloads[key];
      if (!url) continue;
      const link = element("a", label);
      link.href = url;
      link.setAttribute("aria-label", `Download Cinlum for ${name} (${label})`);
      const icon = primary.querySelector("svg").cloneNode(true);
      icon.querySelector("use").setAttribute("href", "#download");
      link.append(icon);
      if (key === recommendation) {
        link.className = "recommended";
        setAction("Download for " + name, url, "download");
        statusLine.textContent += " · " + (key === "android" && testSite ? "Test-signed APK" : label);
      }
      row.append(link);
    }
    if (!release) {
      const guide = element("a", "Build from source");
      guide.href = buildGuide;
      row.append(guide);
    } else if (row.children.length === 1) {
      row.append(element("span", "Unavailable in this release"));
    } else if (os === device.os && !recommendation) {
      if (os === "macos" && !device.arch) {
        setAction("Download for Apple silicon", release.downloads["macos-arm64"], "download");
        statusLine.textContent += " · macOS 15+";
      } else if (os === "macos") {
        setAction("All downloads", "#downloads", "down");
        statusLine.textContent += " · Requires Apple silicon";
      } else {
        setAction("Choose " + name + " build", "#downloads", "down");
      }
    }
    packages.append(row);
  }
  source.hidden = !release?.downloads.source;
  if (!source.hidden) source.href = release.downloads.source;
  else source.removeAttribute("href");
}

function showRelease(release, device) {
  for (const button of channels.children) {
    button.setAttribute("aria-pressed", String(button.value === release.channel));
  }
  const channel = release.channel === "stable" ? "Stable" : "Nightly";
  const date = new Date(release.published).toLocaleDateString("en-GB", {
    day: "numeric", month: "short", year: "numeric", timeZone: "UTC",
  });
  const notes = element("a", release.tag);
  notes.href = repo + "/releases/tag/" + release.tag;
  info.replaceChildren(notes);
  if (release.channel === "nightly") info.append(element("p", "Nightly builds may contain bugs."));
  const version = release.channel === "nightly" ? release.tag.split(".").pop() : release.tag;
  statusLine.textContent = `${channel} ${version} · ${date}`;
  setAction("Choose a download", "#downloads", "down");
  showPlatforms(release, device);
  if (device.os === "apple") setAction("Build with Xcode", buildGuide, "arrow");
}

function showFallback(failed, device) {
  statusLine.textContent = failed ? "Couldn’t check for updates" : "No published builds yet";
  info.textContent = failed
    ? "We couldn’t load the download list. Check GitHub Releases for available builds or build from source."
    : "There are no published builds yet. You can build Cinlum from source for your platform.";
  if (failed && device.os !== "apple") setAction("Check releases", repo + "/releases", "arrow");
  else setAction("Build from source", buildGuide, "arrow");
  showPlatforms(null, device);
}

async function currentDevice() {
  let hints;
  try {
    hints = await navigator.userAgentData?.getHighEntropyValues(["architecture", "bitness"]);
  } catch {
    // When the browser withholds the processor, offer manual selection.
  }
  return Cinlum.detectDevice(navigator, hints);
}

async function start() {
  statusLine.textContent = "Checking releases…";
  const [device, releases] = await Promise.all([
    currentDevice(),
    Cinlum.loadReleases(repo).catch(() => null),
  ]);
  if (!releases?.length) {
    showFallback(!releases, device);
    return;
  }
  if (releases.length > 1) {
    channels.hidden = false;
    for (const release of releases) {
      const button = element("button", release.channel === "stable" ? "Stable" : "Nightly");
      button.value = release.channel;
      button.addEventListener("click", () => showRelease(release, device));
      channels.append(button);
    }
  }
  showRelease(releases[0], device);
}

start();

const stage = document.querySelector(".stage");
const display = stage.querySelector(".display");
const sections = document.querySelector(".sections");
const screens = document.querySelector(".screens");
const gallery = {
  Player: [
    ["Video player", "player", "Solstice playing with the video controls visible"],
  ],
  Settings: [
    ["Appearance", "general", "Theme and accent color settings"],
    ["Sidebar", "layout", "Sidebar shortcuts in Layout settings"],
    ["Video & Audio", "playback", "Streaming quality, hardware decoding and audio settings"],
    ["Shortcuts", "hotkeys", "Player keyboard shortcuts"],
  ],
  Browser: [
    ["Search", "search", "Search results for the sample movie Solstice"],
    ["Watchlist", "watchlist", "Watchlist with eight sample movies"],
    ["Watch Together", "together", "Host or join a watch party"],
  ],
  Home: [
    ["Home", "home", "Home with Continue Watching and Recently Added Movies"],
  ],
};

function selectButton(group, selected) {
  for (const button of group.children) {
    button.setAttribute("aria-pressed", String(button === selected));
  }
}

function showSection(section) {
  selectButton(sections, section);
  screens.replaceChildren();
  for (const [label, name, alt] of gallery[section.textContent]) {
    const button = element("button", label);
    button.addEventListener("click", () => {
      selectButton(screens, button);
      const src = "assets/" + name + ".webp";
      if (display.firstElementChild.getAttribute("src") === src) return;
      const shot = new Image();
      shot.alt = alt;
      shot.src = src;
      display.replaceChildren(shot);
      stage.style.setProperty("--screen", `url("${src}")`);
    });
    screens.append(button);
  }
  screens.firstElementChild.click();
  screens.hidden = screens.childElementCount === 1;
}

for (const name of Object.keys(gallery)) {
  const section = element("button", name);
  section.addEventListener("click", () => showSection(section));
  sections.append(section);
}
showSection(sections.firstElementChild);
document.querySelector("figcaption").hidden = false;

const interactiveLight = matchMedia("(hover: hover) and (prefers-reduced-motion: no-preference)");
stage.addEventListener("pointermove", event => {
  if (!interactiveLight.matches) return;
  const bounds = stage.getBoundingClientRect();
  stage.style.setProperty("--light-x", (event.clientX - bounds.left) / bounds.width * 100 + "%");
  stage.style.setProperty("--light-y", (event.clientY - bounds.top) / bounds.height * 100 + "%");
});
