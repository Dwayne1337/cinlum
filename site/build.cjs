// Vercel project root: site/. Local builds, preview deployments and GitHub Pages use test releases.
const fs = require("node:fs");
const path = require("node:path");
const out = path.join(__dirname, "dist");
const testRepo = "https://github.com/Dwayne1337/cinlum-release-test";
const production = process.env.VERCEL_ENV === "production";
const repo = production ? "https://github.com/Dwayne1337/cinlum" : testRepo;
const template = fs.readFileSync(path.join(__dirname, "index.html"), "utf8");
if (!template.includes('id="repository" href="' + testRepo + '"')) throw new Error("Missing test repo link");
fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(out, { recursive: true });
const files = ["assets", "releases.js", "site.js", "site.css"];
if (production) files.push("robots.txt", "sitemap.xml");
for (const name of files) {
  fs.cpSync(path.join(__dirname, name), path.join(out, name), { recursive: true });
}
fs.writeFileSync(path.join(out, "index.html"), template.replaceAll(testRepo, repo));
