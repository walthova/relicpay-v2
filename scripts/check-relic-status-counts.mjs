#!/usr/bin/env node
import { readFileSync } from "node:fs";
import { stripVTControlCharacters } from "node:util";

function countPassing(kind, log) {
  if (kind === "anchor") {
    if (/^[ \t]*[1-9]\d* failing\b/m.test(log)) {
      throw new Error("Anchor reported failing tests.");
    }
    const results = [...log.matchAll(/^[ \t]*(\d+) passing(?: \([^)]+\))?[ \t]*$/gm)];
    if (results.length !== 1) {
      throw new Error("Expected one Anchor passing summary in the test output.");
    }
    return Number(results[0][1]);
  }

  const results = [...log.matchAll(/^[ \t]*test result: (ok|FAILED)\. (\d+) passed; (\d+) failed;/gm)];
  if (!results.length) throw new Error("No Cargo test results found in the test output.");
  if (results.some(([, status, , failed]) => status === "FAILED" || Number(failed) > 0)) {
    throw new Error("Cargo reported failing tests.");
  }
  return results.reduce((total, [, , passed]) => total + Number(passed), 0);
}

function checkStatus() {
  const [kind, logPath] = process.argv.slice(2);
  if (!["anchor", "cargo"].includes(kind) || !logPath || process.argv.length !== 4) {
    throw new Error("Usage: node scripts/check-relic-status-counts.mjs <anchor|cargo> <test-log>");
  }

  const log = stripVTControlCharacters(readFileSync(logPath, "utf8"))
    .replace(/^[^\t\r\n]*\t[^\t\r\n]*\t\d{4}-\d{2}-\d{2}T[\d:.]+Z ?/gm, "");
  const passing = countPassing(kind, log);
  const expected = passing + "/" + passing;
  const json = readFileSync(new URL("../artifact/relic-status.json", import.meta.url), "utf8");
  const { anchor_tests, cargo_tests } = JSON.parse(json).build;
  const actual = kind === "anchor" ? anchor_tests : cargo_tests;
  const regenerate = "Run node scripts/build-relic-status.mjs to regenerate artifact/relic-status.html.";
  if (actual !== expected) {
    throw new Error(
      "CI found " + passing + " passing " + kind + " tests; build." + kind + "_tests is " +
      JSON.stringify(actual) + ". Set it to " + JSON.stringify(expected) +
      " in artifact/relic-status.json. " + regenerate
    );
  }

  const html = readFileSync(new URL("../artifact/relic-status.html", import.meta.url), "utf8");
  const pattern = /Anchor tests <b>([^<]*)<\/b> &middot; Cargo tests <b>([^<]*)<\/b>/g;
  const matches = [...html.matchAll(pattern)];
  const visibleHtml = html.replace(/<!--[\s\S]*?-->/g, "");
  if (matches.length !== 1 || !pattern.test(visibleHtml)) {
    throw new Error("Expected exactly one uncommented test-count block in artifact/relic-status.html. " + regenerate);
  }
  const [, anchorCount, cargoCount] = matches[0];
  if (anchorCount !== anchor_tests || cargoCount !== cargo_tests) {
    throw new Error("The HTML test counts do not match artifact/relic-status.json. " + regenerate);
  }
  console.log("relic-status: " + kind + " " + expected + " matches JSON and HTML");
}

try {
  checkStatus();
} catch (error) {
  console.error("relic-status: " + error.message);
  process.exitCode = 1;
}
