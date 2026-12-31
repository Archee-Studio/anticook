import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const folder = process.argv[2] ?? "dist";
const version = readFileSync(join(root, "VERSION"), "utf8").trim();
const crate = readFileSync(join(root, "Cargo.toml"), "utf8");
const about = crate.match(/^description = "(.+)"$/m)?.[1];
const home = crate.match(/^repository = "(.+)"$/m)?.[1];
if (!about || !home) throw new Error("Cargo.toml has no description or no repository");

const sums: string[] = [];
const file = (system: string, end: string) => {
  const name = `anticook-${version}-${system}.${end}`;
  const sum = new Bun.CryptoHasher("sha256").update(readFileSync(join(folder, name))).digest("hex");
  sums.push(`${sum}  ${name}`);
  return { url: `${home}/releases/download/v${version}/${name}`, sum };
};
const source = (chip: string, system: string) => {
  const { url, sum } = file(system, "tar.gz");
  return `    on_${chip} do\n      url "${url}"\n      sha256 "${sum}"\n    end`;
};

const formula = `class Anticook < Formula
  desc "${about}"
  homepage "${home}"
  version "${version}"
  license "Apache-2.0"

  on_macos do
${source("arm", "macos-arm64")}
${source("intel", "macos-x86_64")}
  end

  on_linux do
${source("intel", "linux-x86_64")}
${source("arm", "linux-arm64")}
  end

  conflicts_with "cookcli", because: "both install a \`cook\` command"

  def install
    bin.install "cook"
  end

  test do
    assert_match "cook ${version}", shell_output("#{bin}/cook --version")
  end
end
`;
const windows = file("windows-x86_64", "zip");
const scoop = {
  version,
  description: about,
  homepage: home,
  license: "Apache-2.0",
  architecture: {
    "64bit": { url: windows.url, hash: windows.sum, extract_dir: `anticook-${version}-windows-x86_64` },
  },
  bin: "cook.exe",
};

writeFileSync(join(folder, "anticook.rb"), formula);
writeFileSync(join(folder, "anticook.json"), `${JSON.stringify(scoop, null, 4)}\n`);
writeFileSync(join(folder, "checksums.txt"), `${sums.join("\n")}\n`);
