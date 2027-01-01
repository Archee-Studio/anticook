import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";

const root = join(import.meta.dir, "..");
const read = (path: string) => readFileSync(join(root, path), "utf8");
const allowed = new Set([
  ".gitattributes", ".github", ".gitignore", "AGENTS.md", "Cargo.lock", "Cargo.toml", "LICENSE", "NOTICE", "README.md",
  "SECURITY.md", "VERSION", "answers", "docs", "justfile", "mock", "rustfmt.toml", "src",
]);
const problems: string[] = [];

const listed = Bun.spawnSync(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], { cwd: root });
if (listed.exitCode !== 0) throw new Error(listed.stderr.toString());
const files = listed.stdout.toString().split("\0").filter((path) => path && existsSync(join(root, path)));

for (const name of new Set(files.map((path) => path.split("/")[0] ?? path))) {
  if (!allowed.has(name)) problems.push(`${name} does not belong at the root`);
}

const picture = ".github/assets/cook.png";
for (const path of files.filter((name) => /\.(png|gif|jpe?g|webp|mp4)$/i.test(name) && name !== picture)) {
  problems.push(`${path} is a picture; the only one here is ${picture}`);
}

const version = read("VERSION").trim();
const crate = read("Cargo.toml").match(/^version = "(.+)"$/m)?.[1];
if (crate !== version) problems.push(`Cargo.toml says ${crate}, but VERSION says ${version}`);
const locked = read("Cargo.lock").match(/^name = "anticook"\r?\nversion = "(.+)"\r?$/m)?.[1];
if (locked !== version) problems.push(`Cargo.lock says ${locked}, but VERSION says ${version}`);

for (const path of files.filter((name) => /\.(rs|toml|ts)$/.test(name))) {
  const mark = path.endsWith(".toml") ? /^\s*#/m : /^\s*(\/\/|\/\*)/m;
  if (mark.test(read(path))) problems.push(`${path} has a comment; put the reason in docs`);
}

for (const path of files.filter((name) => /^(answers|mock(?!\/look))\//.test(name))) {
  for (const [address] of read(path).matchAll(/[\w.+-]+@[\w.-]+/g)) {
    if (!address.endsWith("@example.com")) problems.push(`${path} has ${address}; made-up accounts use example.com`);
  }
}

for (const path of files.filter((name) => name.endsWith(".md"))) {
  for (const [, link = ""] of read(path).matchAll(/(?:\]\(|(?:src|srcset|href)=")([^)"\s]+)/g)) {
    const target = link.split("#")[0] ?? "";
    if (!target || /^(https?|mailto):/.test(target)) continue;
    if (!existsSync(join(root, dirname(path), target))) problems.push(`${path} links to ${target}, which is missing`);
  }
}

if (problems.length > 0) {
  console.error(problems.join("\n"));
  process.exit(1);
}
console.log(`ok ${version}, ${files.length} files`);
