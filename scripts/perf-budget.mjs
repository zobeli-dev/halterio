#!/usr/bin/env node
// The performance budget (plan item Q1): measure a release build and fail when
// it is over a budget in docs/performance/budget.json.
// Usage: node scripts/perf-budget.mjs BIN_DIR OUTPUT_DIR
//        node scripts/perf-budget.mjs --check OUTPUT_DIR   (re-check a run)
// Needs what scripts/perf-bench.mjs needs (macOS, Accessibility access, the
// display awake). Optional:
//   PERF_SOAK_MINUTES  run the soak too (480 for the full 8 hours)
//   FRAME_BENCH        a built frame-bench example, for the sidebar frame checks
//                      (three runs, the median of each)
//                      (cargo build --profile release-tests -p halterio-ui
//                       --features resource-profile --example frame-bench)
//   PERF_BUDGET_STRICT=1  a measurement that didn't run fails too (pre-release),
//                      and so does a cold start over budget on a busy Mac
//                      (under quietCpuIdlePercent idle CPU): re-run it
// Writes OUTPUT_DIR/budget-report.json and exits 1 on a breach.
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = p => fileURLToPath(new URL(p, import.meta.url));
const args = process.argv.slice(2);
const checkOnly = args[0] === '--check';
const output = resolve(checkOnly ? args[1] ?? '' : args[1] ?? '');
if (checkOnly ? !args[1] : !args[0] || !args[1]) {
  throw Error('Usage: perf-budget.mjs BIN_DIR OUTPUT_DIR | --check OUTPUT_DIR');
}
const budget = JSON.parse(readFileSync(here('../docs/performance/budget.json'), 'utf8'));

if (!checkOnly) {
  if (existsSync(output)) throw Error('Use a new output directory');
  mkdirSync(output, { recursive: true });
  const bench = spawnSync('node', [here('./perf-bench.mjs'), resolve(args[0]), `${output}/bench`], {
    stdio: ['ignore', 'ignore', 'inherit'],
    env: { ...process.env, PERF_SESSIONS: String(budget.sessions) },
  });
  if (bench.status !== 0) throw Error('perf-bench failed');
  // Three runs, each scenario's median: one run varies by about 10%.
  if (process.env.FRAME_BENCH) {
    const runs = [1, 2, 3].map(run => {
      const file = `${output}/frame-bench-${run}.json`;
      const frames = spawnSync(resolve(process.env.FRAME_BENCH), [`${output}/bench/frames.json`, file], {
        stdio: ['ignore', 'ignore', 'inherit'],
        env: { ...process.env, FRAME_BENCH_SESSIONS: String(budget.sidebarSessions) },
      });
      if (frames.status !== 0) throw Error('frame-bench failed');
      return JSON.parse(readFileSync(file, 'utf8'));
    });
    const median = Object.fromEntries(Object.keys(runs[0]).map(scenario => [scenario, {
      mainCpuMsPerFrame: runs.map(r => r[scenario].mainCpuMsPerFrame).sort((a, b) => a - b)[1],
    }]));
    writeFileSync(`${output}/frame-bench.json`, JSON.stringify(median, null, 2));
  }
}

const read = name => existsSync(`${output}/${name}`) ? JSON.parse(readFileSync(`${output}/${name}`, 'utf8')) : null;
const bench = read('bench/summary.json'), frames = read('frame-bench.json');
if (!bench) throw Error(`No bench/summary.json in ${output}`);
const sum = (...values) => values.some(v => v == null) ? null : values.reduce((a, b) => a + b, 0);
// Each budget's measurement; null when that part didn't run.
const measured = {
  idleMemoryMiB: sum(bench.phases.idle?.uiFootprintMiB, bench.phases.idle?.engineFootprintMiB),
  backgroundIdleCpuPercent: sum(bench.phases['idle-background']?.uiCpuPercent,
    bench.phases['idle-background']?.engineCpuPercent),
  coldStartMs: bench.coldStartupMedian?.contentFrameMs ?? null,
  soakGrowthPercent: bench.soak ? bench.soak.total.growthPercent : null,
  soakFailedTurns: bench.soak ? bench.soak.failures : null,
  sidebarHoverFrameMs: frames?.hover.mainCpuMsPerFrame ?? null,
  sidebarStreamFrameMs: frames?.stream.mainCpuMsPerFrame ?? null,
};
if (bench.sessions !== budget.sessions) throw Error(`The bench listed ${bench.sessions} sessions, not ${budget.sessions}`);

// A cold start measured on a busy Mac says more about the Mac: over budget
// there, it is "busy" (re-run with less running), not a regression.
const cold = bench.coldStartupMedian ?? {};
const busy = cold.cpuIdlePercent != null && cold.cpuIdlePercent < budget.quietCpuIdlePercent;
const strict = process.env.PERF_BUDGET_STRICT === '1';
const rows = budget.budgets.map(({ id, label, max, unit }) => {
  const value = measured[id];
  if (value === undefined) throw Error(`Unknown budget ${id}`);
  const status = value == null ? (strict ? 'missing' : 'skipped') : value <= max ? 'ok'
    : id === 'coldStartMs' && busy ? 'busy' : 'over';
  return { id, label, value, max, unit, status };
});
const machineLoad = { coldStartCpuIdlePercent: cold.cpuIdlePercent ?? null,
  coldStartLoadAverage: cold.loadAverage ?? null, busiest: bench.coldStartupBusiest ?? null };
const report = { budgetFile: 'docs/performance/budget.json', machine: budget.machine,
  binaries: bench.binaries, measured, machineLoad, rows,
  passed: rows.every(r => r.status === 'ok' || r.status === 'skipped' || (r.status === 'busy' && !strict)) };
writeFileSync(`${output}/budget-report.json`, JSON.stringify(report, null, 2));

const show = v => v == null ? '—' : Number.isInteger(v) ? String(v) : v.toFixed(2);
for (const r of rows) {
  const mark = { ok: 'ok  ', over: 'OVER', skipped: 'skip', missing: 'MISS', busy: 'BUSY' }[r.status];
  console.log(`${mark}  ${r.label}: ${show(r.value)} ${r.unit} (budget ${show(r.max)} ${r.unit})`);
}
if (rows.some(r => r.status === 'busy')) {
  const top = (machineLoad.busiest ?? []).map(p => `${p.command} ${p.cpuPercent}%`).join(', ');
  console.log(`The Mac was busy during the cold starts (${show(machineLoad.coldStartCpuIdlePercent)}% idle CPU, `
    + `load ${show(machineLoad.coldStartLoadAverage)}${top ? `; busiest: ${top}` : ''}). Re-run with less running.`);
}
console.log(report.passed ? 'Within budget.' : 'Over budget: see budget-report.json.');
process.exit(report.passed ? 0 : 1);
