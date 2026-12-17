const fs = require("node:fs");
const path = require("node:path");
const out = path.join(__dirname, "dist");
const production = process.env.VERCEL_ENV === "production";
fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(out, { recursive: true });
const files = ["index.html", "assets", "releases.js", "site.js", "site.css"];
if (production) files.push("robots.txt", "sitemap.xml");
for (const name of files) {
  fs.cpSync(path.join(__dirname, name), path.join(out, name), { recursive: true });
}
