import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

function runGuard(t, kind, log, htmlAnchorCount = "3/3", transformHtml = (html) => html) {
  const root = mkdtempSync(path.join(tmpdir(), "relic-status-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const artifact = path.join(root, "artifact");
  const script = path.join(root, "scripts", "check-relic-status-counts.mjs");
  mkdirSync(artifact);
  mkdirSync(path.dirname(script));
  copyFileSync(new URL("./check-relic-status-counts.mjs", import.meta.url), script);
  writeFileSync(path.join(artifact, "relic-status.json"), JSON.stringify({
    build: { anchor_tests: "3/3", cargo_tests: "5/5" },
  }));
  writeFileSync(path.join(artifact, "relic-status.html"),
    transformHtml("Anchor tests <b>" + htmlAnchorCount + "</b> &middot; Cargo tests <b>5/5</b>"));
  const logPath = path.join(root, "tests.log");
  writeFileSync(logPath, log);
  const result = spawnSync(process.execPath, [script, kind, logPath], { encoding: "utf8" });
  if (result.error) throw result.error;
  return result;
}

test("accepts the Mocha summary with GitHub log prefixes and ANSI color", (t) => {
  const result = runGuard(t, "anchor",
    "Anchor (integration + fuzz)\tUNKNOWN STEP\t2026-11-28T08:59:56.8788562Z   \x1b[32m3 passing\x1b[0m (5m)\n");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /anchor 3\/3 matches JSON and HTML/);
});

test("sums passing Cargo results across test binaries and doctests", (t) => {
  const result = runGuard(t, "cargo",
    "test result: ok. 3 passed; 0 failed;\ntest result: ok. 2 passed; 0 failed;\ntest result: ok. 0 passed; 0 failed;\n");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /cargo 5\/5 matches JSON and HTML/);
});

test("rejects Anchor failures even when the passing count matches", (t) => {
  const result = runGuard(t, "anchor", "  3 passing (6s)\n  1 failing\n");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Anchor reported failing tests/);
});

test("rejects Cargo failures even when the passing count matches", (t) => {
  const result = runGuard(t, "cargo", "test result: FAILED. 5 passed; 1 failed;\n");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Cargo reported failing tests/);
});

test("rejects missing or ambiguous test summaries", (t) => {
  const anchor = runGuard(t, "anchor", "  3 passing\n  3 passing\n");
  const cargo = runGuard(t, "cargo", "Compiling relicpay\n");
  assert.equal(anchor.status, 1);
  assert.match(anchor.stderr, /Expected one Anchor passing summary/);
  assert.equal(cargo.status, 1);
  assert.match(cargo.stderr, /No Cargo test results found/);
});

test("reports the expected JSON count and how to regenerate HTML", (t) => {
  const result = runGuard(t, "anchor", "  4 passing (6s)\n");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /build\.anchor_tests is "3\/3"\. Set it to "4\/4" in artifact\/relic-status\.json/);
  assert.match(result.stderr, /node scripts\/build-relic-status\.mjs/);
});

test("rejects a stale HTML count", (t) => {
  const result = runGuard(t, "cargo", "test result: ok. 5 passed; 0 failed;\n", "2/2");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /HTML test counts do not match artifact\/relic-status\.json/);
  assert.match(result.stderr, /node scripts\/build-relic-status\.mjs/);
});

test("rejects duplicate counts even when both match the JSON", (t) => {
  const result = runGuard(t, "cargo", "test result: ok. 5 passed; 0 failed;\n", "3/3",
    (html) => html + "\n" + html);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Expected exactly one uncommented test-count block/);
});

test("rejects matching counts hidden in a comment", (t) => {
  const log = "test result: ok. 5 passed; 0 failed;\n";
  const commented = runGuard(t, "cargo", log, "3/3", (html) => "<!-- " + html + " -->");
  const stale = runGuard(t, "cargo", log, "3/3",
    (html) => "<!-- " + html + " -->\n" + html.replace("3/3", "2/2"));
  assert.equal(commented.status, 1);
  assert.match(commented.stderr, /Expected exactly one uncommented test-count block/);
  assert.equal(stale.status, 1);
  assert.match(stale.stderr, /Expected exactly one uncommented test-count block/);
});
