// Prints a self-test report: every step, what went wrong, and whether the run passed.
// See "Self-test" in docs/DEVELOPMENT.md.
//
// Usage: node scripts/selftest-report.mjs <report.json>
import { readFileSync } from "node:fs";

const report = JSON.parse(readFileSync(process.argv[2], "utf8"));
// A run that was stopped only has the steps it got to.
for (const step of report.steps ?? report.progress?.steps ?? []) {
  const mark = step.ok ? "PASS" : "FAIL";
  const time = `${step.durationMs} ms`.padStart(9);
  console.log(`  ${mark}  ${step.name.padEnd(26)}${time}${step.error ? `  ${step.error}` : ""}`);
}
if (report.progress?.running) console.log(`  still running: ${report.progress.running}`);
if (report.error) console.log(`  error: ${report.error}`);
for (const error of report.windowErrors ?? []) console.log(`  window: ${error}`);
console.log(`  ${report.ok ? "passed" : "FAILED"} after ${report.appElapsedMs ?? "?"} ms`);
