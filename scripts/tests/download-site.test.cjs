const assert = require("node:assert/strict");
const test = require("node:test");
const { loadReleases, selectReleases, detectDevice, recommendedPackage } = require("../../site/releases.js");
const repo = "https://github.com/example/cinlum-test";
const platforms = ["macos-arm64.pkg", "windows-x64.exe", "linux-x64.AppImage",
  "linux-arm64.AppImage", "android.apk", "source.tar.gz"];

function release(version, day, files = platforms) {
  const tag = `v${version}`;
  return {
    tag_name: tag,
    draft: false,
    prerelease: version.includes("nightly"),
    published_at: `2026-12-${day}T08:00:00Z`,
    assets: files.map(file => {
      const name = `Cinlum-${version}-${file}`;
      return { name, size: 120, state: "uploaded", browser_download_url: `${repo}/releases/download/${tag}/${name}` };
    }),
  };
}

const stable = release("1.0.0", 12);
const nightly = release("1.0.1-nightly.20261215.201", 15, ["macos-arm64.pkg", "source.tar.gz"]);

test("newest published stable wins even with a newer nightly and unordered input", () => {
  const releases = selectReleases(repo, [nightly, release("0.9.9", 11), stable, release("1.0.1-nightly.20261214.102", 14)]);
  assert.deepEqual(releases.map(r => r.tag), [stable.tag_name, nightly.tag_name]);
  assert.deepEqual(Object.values(releases[0].downloads), stable.assets.map(asset => asset.browser_download_url));
});

test("no release, unpublished, drafts, and other prereleases produce no recommendations", () => {
  assert.deepEqual(selectReleases(repo, []), []);
  assert.deepEqual(selectReleases(repo, [
    { ...stable, draft: true }, { ...nightly, draft: true }, { ...stable, published_at: null },
    { ...stable, published_at: "invalid" }, { ...stable, prerelease: true },
    { ...nightly, prerelease: false }, release("1.0.0-beta.1", 16),
  ]), []);
});

test("partial nightly fallback never mixes builds or invents links", () => {
  const [picked] = selectReleases(repo, [{ ...stable, draft: true }, nightly, release("1.0.1-nightly.20261213.101", 13)]);
  assert.equal(picked.channel, "nightly");
  assert.deepEqual(Object.keys(picked.downloads), ["macos-arm64", "source"]);
  assert.equal(recommendedPackage(picked, { os: "macos", arch: "arm64" }), "macos-arm64");
  assert.equal(recommendedPackage(picked, { os: "macos", arch: "x64" }), null);
  assert.equal(recommendedPackage(picked, { os: "windows", arch: "x64" }), null);
});

test("older releases never offer Intel Mac downloads", () => {
  const [picked] = selectReleases(repo, [release("1.0.0", 12, [...platforms, "macos-x64.pkg"])]);
  assert.equal(picked.downloads["macos-x64"], undefined);
  assert.equal(recommendedPackage(picked, { os: "macos", arch: "x64" }), null);
  assert.equal(recommendedPackage(picked, { os: "macos", arch: null }), null);
  assert.ok(picked.downloads["linux-x64"] && picked.downloads["windows-x64"]);
});

test("invalid assets cannot become direct downloads", () => {
  const asset = stable.assets[0];
  const url = asset.browser_download_url;
  for (const patch of [
    { state: "new" }, { size: 0 }, { name: "../file.zip" }, { browser_download_url: undefined },
    ...["javascript:alert(1)", url.replace("example", "other"), url.replace("v1.0.0", "v2.0.0"),
      url.replace("github.com", "github.com.example.com"), url + "/extra", url.replace("arm64", "x64")]
      .map(browser_download_url => ({ browser_download_url })),
  ]) {
    const [picked] = selectReleases(repo, [{ ...stable, assets: [{ ...asset, ...patch }] }]);
    assert.deepEqual(picked.downloads, {});
  }
});

test("identify the OS before the generic desktop tokens in mobile user agents", () => {
  const [full] = selectReleases(repo, [stable]);
  for (const [userAgent, os, key] of [
    ["iPhone; CPU iPhone OS like Mac OS X", "apple", null],
    ["AppleTV tvOS", "apple", null],
    ["Linux; Android 13", "android", "android"],
    ["Win64; x64", "windows", "windows-x64"],
    ["Windows NT 10.0; ARM64", "windows", null],
    ["X11; Linux x86_64", "linux", "linux-x64"],
    ["X11; Linux aarch64", "linux", "linux-arm64"],
    ["Macintosh; Intel Mac OS X 10_15_7", "macos", null],
    ["CrOS x86_64", null, null],
    ["", null, null],
  ]) {
    const device = detectDevice({ userAgent });
    assert.equal(device.os, os);
    assert.equal(recommendedPackage(full, device), key);
  }
  assert.equal(detectDevice({ platform: "MacIntel", maxTouchPoints: 5 }).os, "apple");
  assert.equal(recommendedPackage(undefined, { os: "android" }), null);
});

test("client hints distinguish Mac processors and take precedence over a spoofed user agent", () => {
  const mac = { platform: "MacIntel", userAgentData: { platform: "macOS" } };
  for (const [architecture, arch] of [["arm", "arm64"], ["x86", "x64"]]) {
    assert.deepEqual(detectDevice(mac, { architecture, bitness: "64" }), { os: "macos", arch });
  }
  assert.equal(detectDevice({ userAgent: "Windows Win64" }, { architecture: "x86", bitness: "32" }).arch, null);
});

test("check for a promoted stable beyond page one and handle an all-nightly repository", async () => {
  for (const missing of [false, true]) {
    const urls = [];
    const result = await loadReleases(repo, async (url, options) => {
      urls.push(url);
      assert.equal(options.credentials, "omit");
      if (url.endsWith("/latest")) return missing ? new Response(null, { status: 404 }) : Response.json(stable);
      return Response.json([nightly], { headers: { Link: '<page-2>; rel="next"' } });
    });
    const api = "https://api.github.com/repos/example/cinlum-test/releases";
    assert.deepEqual(urls, [api + "?per_page=100", api + "/latest"]);
    assert.equal(result[0].tag, missing ? nightly.tag_name : stable.tag_name);
  }
});

test("distinguish an empty feed from failed, rate-limited and malformed responses", async () => {
  assert.deepEqual(await loadReleases(repo, async () => Response.json([])), []);
  for (const response of [new Response(null, { status: 403 }), Response.json({}), new Response("bad json")]) {
    await assert.rejects(loadReleases(repo, async () => response));
  }
  await assert.rejects(loadReleases(repo, async () => { throw new Error("offline"); }));
});

test("desktop archives and updater assets never appear as installers", () => {
  const item = release("1.0.0", 12, ["macos-arm64.zip", "linux-x64.tar.gz", "windows-x64.zip",
    "windows-x64-full.nupkg", "source.tar.gz"]);
  item.assets.push({ ...item.assets[0], name: "releases.windows-x64.json" });
  const [picked] = selectReleases(repo, [item]);
  assert.deepEqual(Object.keys(picked.downloads), ["source"]);
});
