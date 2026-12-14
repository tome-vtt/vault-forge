import { test } from "node:test";
import assert from "node:assert/strict";
import { report } from "./dependency-scan.mjs";

const CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index";
const finding = (id, name, version, source = CRATES_IO) => ({ advisory: { id, package: name }, package: { name, version, source } });
// The shape `cargo audit --json` 0.22.2 writes, cut to the fields read.
const audit = (list, count = list.length) => JSON.stringify({
  database: {}, lockfile: { "dependency-count": 300 }, settings: {},
  vulnerabilities: { found: list.length > 0, count, list }, warnings: { unmaintained: [] },
});

test("a clean scan passes and prints no findings line", () => {
  assert.deepEqual(report(0, audit([])), { code: 0, lines: [] });
});

test("a scan red on findings prints every finding, sorted and once each, as the findings line", () => {
  const out = report(1, audit([
    finding("RUSTSEC-2026-0649", "serde_json", "1.0.154"),
    finding("RUSTSEC-2026-0592", "url", "2.5.8"),
    finding("RUSTSEC-2026-0649", "serde_json", "1.0.154"),
  ], 3));
  assert.equal(out.code, 1);
  assert.equal(out.lines.at(-1),
    'dependency-scan: findings: ["Cargo.lock crates.io/serde_json@1.0.154 RUSTSEC-2026-0649","Cargo.lock crates.io/url@2.5.8 RUSTSEC-2026-0592"]');
  assert.equal(out.lines.filter((l) => l.startsWith("dependency-scan: findings:")).length, 1);
});

test("a scanner error fails without a findings line", () => {
  const out = report(2, audit([finding("RUSTSEC-2026-0592", "url", "2.5.8")]));
  assert.equal(out.code, 1);
  assert.ok(!out.lines.some((l) => l.startsWith("dependency-scan:")));
});

test("a report that is not JSON fails without a findings line", () => {
  const out = report(1, "error: couldn't fetch advisory database");
  assert.equal(out.code, 1);
  assert.ok(!out.lines.some((l) => l.startsWith("dependency-scan:")));
});

test("a partial report, counting more findings than it lists, fails without a findings line", () => {
  const out = report(1, audit([finding("RUSTSEC-2026-0592", "url", "2.5.8")], 2));
  assert.equal(out.code, 1);
  assert.ok(!out.lines.some((l) => l.startsWith("dependency-scan:")));
});

test("a failed scan whose report lists no findings fails without a findings line", () => {
  const out = report(1, audit([]));
  assert.equal(out.code, 1);
  assert.ok(!out.lines.some((l) => l.startsWith("dependency-scan:")));
});

test("a finding missing its advisory id, or off crates.io, fails without a findings line", () => {
  for (const bad of [
    { package: { name: "url", version: "2.5.8", source: CRATES_IO } },
    finding("RUSTSEC-2026-0592", "url", "2.5.8", "git+https://example.invalid/url"),
  ]) {
    const out = report(1, audit([bad]));
    assert.equal(out.code, 1);
    assert.ok(!out.lines.some((l) => l.startsWith("dependency-scan:")));
  }
});

test("a finding with no version fails without a findings line", () => {
  const out = report(1, audit([{ advisory: { id: "RUSTSEC-2026-0592" }, package: { name: "url", source: CRATES_IO } }]));
  assert.equal(out.code, 1);
  assert.ok(!out.lines.some((l) => l.startsWith("dependency-scan:")));
});

test("a scanner killed before it exits fails without a findings line", () => {
  const out = report(null, audit([finding("RUSTSEC-2026-0592", "url", "2.5.8")]));
  assert.equal(out.code, 1);
  assert.ok(!out.lines.some((l) => l.startsWith("dependency-scan:")));
});
