import {macResults} from './mac.mjs'
import {linux, programs, forge, memory, wsl, measured, report, mac, macMeasured, macReport} from './data.mjs'

const change = ratios => Math.expm1(ratios.reduce((sum, ratio) => sum + Math.log(ratio), 0) / ratios.length)
const percent = delta => (100 * Math.abs(delta)).toFixed(1) + '% ' + (delta > 0 ? 'more' : 'less')
const format = (value, unit) => (unit === 's' ? value / 1000 : value).toFixed(2)

function row({label, stock, scint, forge, interval}, unit, longest) {
  const values = forge == null ? [stock, scint] : [stock, forge, scint]
  const track = values.map(time =>
    `<i style="width:${(100 * time / longest).toFixed(3)}%"></i>`
  ).join('')
  const difference = interval?.[0] ?? (scint / stock - 1) * 100
  const delta = unit !== 'MiB' ? (stock/scint).toFixed(2)+'×' :
    Math.abs(difference) < .05 ? '0.0%' : (difference > 0 ? '+' : '−') + Math.abs(difference).toFixed(1) + '%'
  const uncertain = interval && interval[1] <= 0 && interval[2] >= 0
  const tone = uncertain ? 'neutral' : difference > 0 ? 'cost' : 'saving'
  const times = values.map(time => `<td>${format(time, unit)}<small>${unit}</small></td>`).join('')
  return `<tr><th scope="row">${label}</th><td class="tracks" aria-hidden="true"><span>${track}</span></td>${times}<td class="${tone}">${delta}</td></tr>`
}

export function results(median) {
  const {commands, resources, compiler} = linux
  const groups = new Map(), tables = []
  let coldRatio
  function panel(group, name, unit, note, rows, summary, withForge=false, command='') {
    const id = 'result-' + tables.length
    const apple = group === 'Apple Silicon'
    const platform = apple ? 'mac' : withForge || group === 'WSL 2' ? 'wsl' : 'linux'
    const version = apple ? macMeasured : measured
    const date = apple ? new Date(mac.date).toLocaleDateString('en-GB', {dateStyle:'medium',timeZone:'UTC'}) : '31 Dec 2026'
    const scale = Math.max(...rows.map(s => Math.max(s.stock, s.scint, s.forge ?? 0)))
    if (!withForge && group !== 'Programs') rows.sort((a, b) => b.stock - a.stock)
    if (!groups.has(group)) groups.set(group, [])
    groups.get(group).push({id, name, command, platform})
    const label = withForge || name === 'Program runtime' ? 'Task' : 'Project'
    const isBuild = command || group === 'WSL 2' || (apple && unit !== 'MiB' && label === 'Project')
    const baseline = isBuild ? 'Cargo' : 'Rust'
    const units = unit === 'MiB' ? 'Size in MiB' : unit === 's' ? 'Time in seconds' : 'Time in milliseconds'
    const peak = scale/(unit === 's' ? 1000 : 1)
    const magnitude = 10**Math.floor(Math.log10(peak/4))
    const step = [1,2,2.5,5,10].find(n=>n*magnitude>=peak/4)*magnitude
    const ticks = Array.from({length:Math.floor(peak/step)+1}, (_,i) =>
      `<span style="left:${100*i*step/peak}%">${Number((i*step).toPrecision(4))}${unit}</span>`
    ).join('')
    tables.push(`<div id="${id}" class="result-panel"${tables.length ? ' hidden' : ''}>
      <p class="results-source">${version} <span>vs Rust 1.100.0 · ${date}</span></p>
      <p class="results-note">${summary}</p>
      <table style="--step:${100*step/peak}%"><caption class="bm-sr">${name}. ${units}.</caption>
        <thead><tr><th scope="col">${label}</th><th class="tracks" aria-hidden="true"><div class="ruler">${ticks}</div></th><th scope="col">${baseline}</th>${withForge ? '<th scope="col">Forge</th>' : ''}<th scope="col">Scint</th><th scope="col">${unit==='MiB'?'vs '+baseline:'Speedup'}</th></tr></thead>
        <tbody>${rows.map(s => row(s,unit,scale)).join('')}</tbody>
      </table>
      <details class="method">
        <summary>How we measured</summary>
        <div class="answer"><p>${note}</p>
        <p>${version} uses compiler ${(apple ? mac.compiler : compiler).slice(0,8)}. The baseline is Cargo with Rust 1.100.0. All bars share one scale.${withForge ? ' Speedup compares Scint with standard Rust.' : ''}</p></div>
      </details>
      <a class="article-link" href="${apple ? macReport : report}">Raw data</a>
    </div>`)
  }
  const cargo = [
    ['Build', 'release', 'Cold builds', 's', 'We ran cargo build --release with empty build caches and dependencies already downloaded. Each tool had one warmup. The VMs shared CPU time with other workloads. We kept all six rounds.'],
    ['Build', 'dev', 'Cold debug builds', 's', 'We ran cargo build from scratch with dependencies already downloaded.'],
    ['Build', 'edit-dev', 'Rebuild after an edit', 'ms', 'We added a call to std::hint::black_box in ripgrep’s main function and rebuilt it.'],
    ['Build', 'repeat-dev', 'Repeat build', 'ms', 'We built the same project twice and timed the second build.'],
    ['Build', 'first-release', 'Before warmup', 's', 'We ran six rounds of cargo build --release before the warmup pass. Each build had an empty target directory and fresh caches.'],
    ['Check', 'check', 'First check', 's', 'The first cargo check in a fresh target directory.'],
    ['Check', 'check-after-build', 'Check after a build', 'ms', 'The first cargo check after a fresh debug build of ripgrep.'],
    ['Check', 'edit-check', 'Check after an edit', 'ms', 'We changed ripgrep’s main function and ran cargo check again.'],
    ['Check', 'repeat-check', 'Repeat check', 'ms', 'The second cargo check with no changes.'],
    ['Test', 'test-build', 'Compile tests', 's', 'We compiled the tests from scratch with cargo test --no-run.'],
    ['Test', 'test', 'Compile and run tests', 's', 'We ran cargo test from scratch. Each run passed 504 tests for ripgrep or 132 for hyperfine.'],
    ['Test', 'repeat-test', 'Repeat tests', 's', 'We ran the tests again without editing any files.']
  ]
  for (const [group, key, name, unit, note] of cargo) {
    const samples = Object.entries(commands[key]).map(([label, s]) => ({
      label, stock: median(s.stock), scint: median(s.scint)
    }))
    const delta = change(samples.map(s => s.scint / s.stock))
    const where = samples.length === 1 ? 'for ripgrep' : 'across ' + samples.length + ' projects'
    const weight = samples.length === 1 ? '' : ' Each project has equal weight in the geometric mean.'
    if (key === 'release') coldRatio = (1 / (1 + delta)).toFixed(2)
    const summary = key === 'release'
      ? `Across ${samples.length} Linux projects, Scint built from scratch <strong>${coldRatio}× as fast</strong> as Cargo with <code>--release</code>.`
      : `Scint took <strong>${percent(delta)} time</strong> ${where}.`
    panel(group, name, unit, note + ' Medians of six runs on eight Linux vCPUs.' + weight, samples, summary, false, key)
  }
  panel('Programs', 'Program runtime', 'ms',
    'Four programs, ten tasks. Each time is the geometric mean of 72 launches. Gray means the paired 95% interval includes zero.',
    Object.values(programs.workloads).map(s => ({label:s.label, ...s.geometricMs, interval:s.vsStock})),
    `Scint’s binaries took <strong>${percent(programs.overall.vsStock[0] / 100)} time</strong> overall, within the margin of error. In ripgrep, regex search took ${percent(programs.workloads.regex.vsStock[0] / 100)} time and literal search took ${percent(programs.workloads.literal.vsStock[0] / 100)} time.`)
  const sizes = Object.entries(resources.exe_bytes).map(([label, s]) => ({
    label, stock: median(s.stock) / 1024 ** 2, scint: median(s.scint) / 1024 ** 2
  }))
  panel('Programs', 'Executable size', 'MiB',
    'Release binaries as built. The bstr and pest projects produce libraries. Medians of six runs.',
    sizes,
    `Scint’s executables took up <strong>${percent(change(sizes.map(s => s.scint / s.stock)))} disk space</strong> across seven projects.`)

  const projects = Object.keys(commands.release)
  const traces = memory.filter(m => m.group_kib != null)
  const timings = memory.filter(m => m.group_kib == null)
  function measure(data, project, tool, key) {
    return median(data.filter(m => m.project === project && m.tool === tool).map(m => m[key]), key === 'group_kib' ? 8 : 6)
  }
  const timeCost = change(projects.map(label =>
    measure(timings, label, 'no-thp', 'ns') / measure(timings, label, 'scint', 'ns')
  ))
  const ram = {cost:percent(timeCost)}
  for (const [tool, name] of [['scint', 'Whole-build memory'], ['no-thp', 'Memory · THP off']]) {
    const samples = projects.map(label => ({
      label, stock: measure(traces, label, 'stock', 'group_kib') / 1024,
      scint: measure(traces, label, tool, 'group_kib') / 1024
    }))
    const delta = percent(change(samples.map(s => s.scint / s.stock)))
    ram[tool] = {samples,delta}
    const setting = tool === 'scint' ? 'At default settings, Scint' : 'With <code>MIMALLOC_ALLOW_THP=0</code>, Scint'
    const detail = tool === 'scint'
      ? 'The compiler keeps transparent huge pages enabled. Allocations larger than 2 MiB bypass mimalloc’s arenas.'
      : `With transparent huge pages off, builds took ${percent(timeCost)} time than default Scint.`
    panel('Build memory', name, 'MiB',
      'We sampled Cargo and its child processes together, splitting shared memory proportionally (PSS). Each row shows the median peak of eight cold release builds. Each project has equal weight in the geometric mean.',
      samples,
      `${setting} used <strong>${delta} peak RAM</strong> than stock across nine projects. ${detail}`)
  }
  const clean = forge.builds.clean
  for (const [part, name, labels, note] of [
    ['builds', 'Forge · builds', {clean:'Cold build', unchanged:'Unchanged',comment:'Comment edit',edit:'Print a marker'}, 'Six runs per tool. Clean builds started with downloaded sources and empty build caches.'],
    ['runs', 'Forge · searches', {literal:'Literal',pattern:'Regex',alternation:'Alternation'}, 'Each median covers 36 single-threaded searches of one million generated lines. All counts matched.']
  ]) {
    const rows = Object.entries(labels).map(([key, label]) => {
      const sample = forge[part][key]
      return {label,
        stock: median(sample.stock, part === 'runs' ? 36 : 6),
        scint: median(sample.scint, part === 'runs' ? 36 : 6),
        forge: median(sample.forge, part === 'runs' ? 36 : 6)
      }
    })
    panel('Forge comparison', name, 'ms',
      'Separate ripgrep 15.1.0 experiment with Forge 0.3.0 on eight logical CPUs under WSL 2. ' + note, rows,
      part === 'builds'
        ? `Scint took <strong>${percent(median(clean.scint) / median(clean.forge) - 1)} time</strong> than Forge to build ripgrep from scratch.`
        : 'We ran the binaries from all 18 clean builds. All 324 searches returned the expected count.', true)
  }
  for (const [name, task, field] of [
    ['Clean release', 'release', 'release'],
    ['Clean dev', 'dev', 'dev'],
    ['First check', 'check', 'check'],
    ['Repeat build', 'dev', 'repeat'],
    ['Repeat check', 'check', 'repeat']
  ]) {
    const runs = wsl.filter(r => r.task === task)
    const rows = [...new Set(runs.map(r => r.project))].map(label => {
      const time = tool => median(runs.filter(r => r.project === label && r.tool === tool).map(r => r[field]))
      return {label, stock:time('stock'), scint:time('scint'), previous:time('v0.1.0')}
    })
    const speed = key => (1 + change(rows.map(r => r[key] / r.scint))).toFixed(2)
    const note = field === 'repeat' ? 'We timed a second run with no edits.' : 'Each run started with empty build caches.'
    panel('WSL 2', 'WSL 2 · ' + name, field === 'repeat' ? 'ms' : 's',
      `Ubuntu on an Intel Core i9-13900K with eight Cargo jobs, files on the Linux filesystem and Windows directories on PATH. ${note} We used all six tool orders and weighted the three projects equally. The host was shared.`,
      rows, `On WSL 2, Scint ran this command <strong>${speed('stock')}× as fast</strong> as stock Cargo and ${speed('previous')}× as fast as the 30 December build across three projects.`)
  }
  macResults(panel, median, change, percent)
  const sections = [...groups.entries()]
  const labels = {Programs:'Output', 'Build memory':'RAM', 'Forge comparison':'Forge', 'WSL 2':'WSL'}
  const options = sections.map(([group, items]) =>
    `<optgroup label="${group}">${items.map(({id,name,command})=>`<option data-command="${command}" value="${id}">${name}</option>`).join('')}</optgroup>`
  ).join('')
  const tabs = sections.map(([group, items], i) =>
    `<button role="tab" data-platform="${items[0].platform}" id="category-${i}" aria-controls="choices-${i}">${labels[group] ?? group}</button>`
  ).join('')
  const choices = sections.map(([, items], i) =>
    `<div role="tabpanel" id="choices-${i}" aria-labelledby="category-${i}">
      ${items.map(({id,name})=>`<button type="button" value="${id}" aria-controls="${id}">${name}</button>`).join('')}
    </div>`
  ).join('')
  return {coldRatio,ram,html:`<section class="results" aria-labelledby="results-title" id="results">
    <div class="results-head">
      <h2 id="results-title">Benchmarks</h2>
      <div class="platforms" role="group" aria-label="Benchmark platform" hidden>
        <button data-platform="linux" data-group="Build">Linux</button>
        <button data-platform="wsl" data-group="WSL 2">WSL 2</button>
        <button data-platform="mac" data-group="Apple Silicon" id="apple-silicon">Apple Silicon</button>
      </div>
      <select aria-label="Benchmark" id="result-select">${options}</select>
      <button id="result-button" type="button" hidden aria-haspopup="dialog" aria-controls="result-menu" popovertarget="result-menu">
        <span class="bm-sr">Benchmark, </span><span class="selection"></span>
        <svg aria-hidden="true" width="12" height="8" viewBox="0 0 12 8" fill="currentColor"><path d="M0 0h2v2h2v2h4V2h2V0h2v3h-2v2H8v2H4V5H2V3H0Z"/></svg>
      </button>
      <div hidden id="result-menu" popover="auto" role="dialog" aria-label="Choose a benchmark">
        <div role="tablist" aria-label="Benchmark category">${tabs}</div>
        ${choices}
      </div>
    </div>
    ${tables.join('\n')}
  </section>
  <script>{{picker}}</script>`}
}
