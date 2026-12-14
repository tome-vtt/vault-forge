// The gate's dependency scan: a pinned cargo-audit over Cargo.lock. When it fails on findings and its report lists
// every one, it prints `dependency-scan: findings: [...]`, which Spider matches against the base branch's own scan to
// let inherited advisories through (Spider's docs/spec/pipeline-config.md § 3.15c). Never on an error or a partial report.
//
//   node scripts/dependency-scan.mjs
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const VERSION = "0.22.2";
// The release's own sha256 for each platform the app ships on (github.com/rustsec/rustsec, cargo-audit/v0.22.2).
const BUILDS = {
  "linux-x64": { target: "x86_64-unknown-linux-musl", ext: "tgz", sha256: "7fb9497f8594b389e5fce5ef9b92db08432996895b2e0c5a0167a69ed445c428" },
  "win32-x64": { target: "x86_64-pc-windows-msvc", ext: "zip", sha256: "0a7316540862c13d954f648917ceacca593747baed6eec180fafa590be2710ab" },
};
const LOCKFILE = "Cargo.lock";
const CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index";

/** Each finding in a `cargo audit --json` report as `Cargo.lock crates.io/<crate>@<version> <advisory>`, sorted, once
 * each. Throws on a report that is not complete: a list shorter than its count, no findings, or one it cannot name. */
export function findings(json) {
  const { vulnerabilities: v } = JSON.parse(json);
  if (!Array.isArray(v?.list) || !v.list.length || v.count !== v.list.length) throw new Error("the report does not list every finding");
  return [...new Set(v.list.map(({ advisory, package: p }) => {
    if (p?.source !== CRATES_IO) throw new Error(`a finding is not from crates.io: ${p?.name}`);
    const parts = [p.name, p.version, advisory?.id];
    if (parts.some((part) => typeof part !== "string" || !/^\S+$/.test(part))) throw new Error("a finding has no crate, version or advisory id");
    return `${LOCKFILE} crates.io/${p.name}@${p.version} ${advisory.id}`;
  }))].sort();
}

/** The scan's exit code and the lines to print, from cargo-audit's exit `status` and its JSON report. */
export function report(status, json) {
  if (status === 0) return { code: 0, lines: [] };
  // Any exit but 1 is the scanner's own failure; an exit 1 counts as findings only with a complete report (its fatal errors exit 1 too).
  if (status !== 1) return { code: 1, lines: [`Dependency scan failed: cargo-audit exit ${status}`] };
  try {
    const found = findings(json);
    return { code: 1, lines: [...found.map((f) => `Vulnerable: ${f}`), `dependency-scan: findings: ${JSON.stringify(found)}`] };
  } catch (err) {
    return { code: 1, lines: [`Dependency scan failed, no complete findings: ${err.message}`] };
  }
}

/** The pinned cargo-audit, downloaded once into target/ and refused unless its sha256 is the pinned one. */
async function install() {
  const build = BUILDS[`${process.platform}-${process.arch}`];
  if (!build) throw new Error(`No pinned cargo-audit build for ${process.platform}-${process.arch}`);
  const name = `cargo-audit-${build.target}-v${VERSION}`;
  const dir = join("target", "cargo-audit", VERSION);
  const exe = join(dir, name, process.platform === "win32" ? "cargo-audit.exe" : "cargo-audit");
  if (existsSync(exe)) return exe;
  const url = `https://github.com/rustsec/rustsec/releases/download/cargo-audit%2Fv${VERSION}/${name}.${build.ext}`;
  const res = await fetch(url, { signal: AbortSignal.timeout(120_000) });
  if (!res.ok) throw new Error(`Could not download ${url}: HTTP ${res.status}`);
  const bytes = Buffer.from(await res.arrayBuffer());
  const sum = createHash("sha256").update(bytes).digest("hex");
  if (sum !== build.sha256) throw new Error(`${name}.${build.ext} has sha256 ${sum}, not the pinned ${build.sha256}`);
  mkdirSync(dir, { recursive: true });
  // Unpacked beside, then renamed into place, so a run cut short or a parallel one never leaves half a binary.
  const tmp = mkdtempSync(join(dir, "unpack-"));
  try {
    const archive = join(tmp, `${name}.${build.ext}`);
    writeFileSync(archive, bytes);
    const tar = spawnSync("tar", ["-xf", archive, "-C", tmp], { stdio: "inherit" });
    if (tar.status !== 0) throw new Error(`Could not unpack ${archive}: ${tar.error?.message ?? `tar exit ${tar.status}`}`);
    try { renameSync(join(tmp, name), join(dir, name)); } catch (err) { if (!existsSync(exe)) throw err; }
  } finally { rmSync(tmp, { recursive: true, force: true }); }
  return exe;
}

async function main() {
  const exe = await install();
  const run = spawnSync(exe, ["audit", "--json", "--file", LOCKFILE], { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], maxBuffer: 64 << 20, timeout: 300_000 });
  if (run.error) throw run.error;
  const { code, lines } = report(run.status, run.stdout);
  for (const line of lines) console.log(line);
  return code;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try { process.exitCode = await main(); }
  catch (err) { console.error(`Dependency scan failed: ${err instanceof Error ? err.message : err}`); process.exitCode = 1; }
}
