const change = ratios => Math.expm1(ratios.reduce((sum, ratio) => sum + Math.log(ratio), 0) / ratios.length)
const percent = delta => (100 * Math.abs(delta)).toFixed(1) + '% ' + (delta > 0 ? 'more' : 'less')
const format = (value, unit) => (unit === 's' ? value / 1000 : value).toFixed(2)

function row(name, unit, sample, interval) {
  const { stock, scint, forge } = sample
  const values = forge == null ? [stock, scint] : [stock, forge, scint]
  const longest = Math.max(...values)
  const track = values.map(time =>
    `<i style="width:${(100 * time / longest).toFixed(3)}%"></i>`
  ).join('')
  const difference = interval?.[0] ?? (scint / stock - 1) * 100
  const delta = Math.abs(difference) < .05 ? '0.0%' : (difference > 0 ? '+' : '−') + Math.abs(difference).toFixed(1) + '%'
  const uncertain = interval && interval[1] <= 0 && interval[2] >= 0
  const tone = uncertain ? 'neutral' : difference > 0 ? 'cost' : 'saving'
  const times = values.map(time => `<td>${format(time, unit)}</td>`).join('')
  return `<tr><th scope="row">${name}</th><td class="tracks" aria-hidden="true">${track}</td>${times}<td class="${tone}">${delta}</td></tr>`
}

export function results({ commands, programs, forge, resources, memory, median }) {
  const groups = new Map(), tables = []
  function panel(group, name, unit, note, rows, summary, withForge=false) {
    const id = 'result-' + tables.length
    if (!groups.has(group)) groups.set(group, [])
    groups.get(group).push(`<option value="${id}">${name}</option>`)
    tables.push(`<div id="${id}" class="result-panel"${tables.length ? ' hidden' : ''}>
      <p class="results-note">${summary}</p>
      <table><caption>${note}</caption>
        <thead><tr><th scope="col">${unit === 'MiB' ? 'MiB' : 'Time in ' + unit}</th><th class="tracks" aria-hidden="true"></th><th scope="col">Stock</th>${withForge ? '<th scope="col">Forge</th>' : ''}<th scope="col">Scint</th><th scope="col">vs stock</th></tr></thead>
        <tbody>${rows.join('')}</tbody>
      </table>
    </div>`)
  }
  const cargo = [
    ['Build', 'release', 'Clean release build', 's', 'We ran one warmup per tool and project, then cleared the build caches before each run. Dependencies were already downloaded.'],
    ['Build', 'dev', 'Clean dev build', 's', 'A fresh debug build with downloaded dependencies.'],
    ['Build', 'edit-dev', 'Build after an edit', 'ms', 'We added a call to std::hint::black_box in ripgrep’s main function and rebuilt it.'],
    ['Build', 'repeat-dev', 'Repeat build', 'ms', 'We built the same project twice and timed the second build.'],
    ['Build', 'first-release', 'Release on restored VMs', 's', 'We started these six rounds on freshly restored machines, before warming up the files. Each build had an empty target directory.'],
    ['Check', 'check', 'Clean check', 's', 'The first cargo check in a fresh target directory.'],
    ['Check', 'check-after-build', 'Check after a build', 'ms', 'The first cargo check after a clean dev build of ripgrep.'],
    ['Check', 'edit-check', 'Check after an edit', 'ms', 'We changed ripgrep’s main function and ran cargo check again.'],
    ['Check', 'repeat-check', 'Repeat check', 'ms', 'The second cargo check with no changes.'],
    ['Test', 'test-build', 'Compile tests', 's', 'A clean cargo test --no-run.'],
    ['Test', 'test', 'Compile and run tests', 's', 'A separate clean cargo test. Each run passed 504 tests for ripgrep or 132 for hyperfine.'],
    ['Test', 'repeat-test', 'Repeat tests', 's', 'We ran the tests again without editing any files.']
  ]
  for (const [group, key, name, unit, note] of cargo) {
    const samples = Object.entries(commands[key]).map(([label, s]) => ({
      label, stock: median(s.stock), scint: median(s.scint)
    }))
    const rows = samples.map(s => row(s.label, unit, s))
    const delta = change(samples.map(s => s.scint / s.stock))
    const where = samples.length === 1 ? 'for ripgrep' : 'across ' + samples.length + ' projects'
    const weight = samples.length === 1 ? '' : ' Each project has equal weight in the geometric mean.'
    const summary = key === 'release'
      ? `Scint finished clean release builds <strong>${(1 / (1 + delta)).toFixed(2)}× as fast</strong> as stock Rust ${where}.${weight}`
      : `Scint took <strong>${percent(delta)} time</strong> ${where}.${weight}`
    panel(group, name, unit, note + ' Medians of six runs on eight Linux vCPUs.', rows, summary)
  }
  panel('Programs', 'Program runtime', 'ms',
    'Four programs, ten tasks. Each time is the geometric mean of 72 launches. Gray means the paired 95% interval includes zero.',
    Object.values(programs.workloads).map(s => row(s.label, 'ms', s.geometricMs, s.vsStock)),
    `Scint’s binaries took <strong>${percent(programs.overall.vsStock[0] / 100)} time</strong> overall. In ripgrep, regex search took ${percent(programs.workloads.regex.vsStock[0] / 100)} time and literal search took ${percent(programs.workloads.literal.vsStock[0] / 100)} time.`)
  const sizes = Object.entries(resources.exe_bytes).map(([label, s]) => ({
    label, stock: median(s.stock) / 1024 ** 2, scint: median(s.scint) / 1024 ** 2
  }))
  panel('Programs', 'Executable size', 'MiB',
    'Release binaries as built. The bstr and pest projects produce libraries. Medians of six runs.',
    sizes.map(s => row(s.label, 'MiB', s)),
    `Scint’s executables took up <strong>${percent(change(sizes.map(s => s.scint / s.stock)))} disk space</strong> across seven projects.`)

  const projects = Object.keys(commands.release)
  const traces = memory.filter(m => m.group_kib != null)
  const timings = memory.filter(m => m.group_kib == null)
  function measure(data, project, tool, key) {
    return median(data.filter(m => m.project === project && m.tool === tool).map(m => m[key]))
  }
  const timeCost = change(projects.map(label =>
    measure(timings, label, 'no-thp', 'ns') / measure(timings, label, 'scint', 'ns')
  ))
  for (const [tool, name] of [['no-thp', 'Whole-build memory'], ['scint', 'Memory · default Scint']]) {
    const samples = projects.map(label => ({
      label, stock: measure(traces, label, 'stock', 'group_kib') / 1024,
      scint: measure(traces, label, tool, 'group_kib') / 1024
    }))
    const setting = tool === 'scint' ? 'At default settings, Scint' : 'With <code>MIMALLOC_ALLOW_THP=0</code>, Scint'
    const cost = tool === 'scint' ? '' : ` These builds took ${percent(timeCost)} time than default Scint. This setting turns off transparent huge pages for the allocator.`
    panel('Build memory', name, 'MiB',
      'We sampled Cargo and its child processes together, splitting shared memory proportionally (PSS). Each row shows the median peak of six clean release builds. Each project has equal weight in the geometric mean.',
      samples.map(s => row(s.label, 'MiB', s)),
      `${setting} used <strong>${percent(change(samples.map(s => s.scint / s.stock)))} peak RAM</strong> than stock across nine projects.${cost}`)
  }
  const clean = forge.builds.clean
  for (const [part, name, labels, note] of [
    ['builds', 'Forge · builds', {clean:'Clean release', unchanged:'Unchanged',comment:'Comment edit',edit:'Print a marker'}, 'Six runs per tool. Clean builds started with downloaded sources and empty build caches.'],
    ['runs', 'Forge · searches', {literal:'Literal',pattern:'Regex',alternation:'Alternation'}, 'Each median covers 36 single-threaded searches of one million generated lines. All counts matched.']
  ]) {
    const rows = Object.entries(labels).map(([key, label]) => {
      const sample = forge[part][key]
      return row(label, 'ms', {
        stock: median(sample.stock, part === 'runs' ? 36 : 6),
        scint: median(sample.scint, part === 'runs' ? 36 : 6),
        forge: median(sample.forge, part === 'runs' ? 36 : 6)
      })
    })
    panel('Forge comparison', name, 'ms',
      'Separate ripgrep 15.1.0 experiment with Forge 0.3.0 on eight logical CPUs under WSL 2. ' + note, rows,
      part === 'builds'
        ? `Scint took <strong>${percent(median(clean.scint) / median(clean.forge) - 1)} time</strong> than Forge to build ripgrep from scratch.`
        : 'We ran the binaries from all 18 clean builds. All 324 searches returned the expected count.', true)
  }
  const options = Array.from(groups, ([label, items]) =>
    `<optgroup label="${label}">${items.join('')}</optgroup>`
  ).join('')
  return `<section class="results" aria-labelledby="results-title" id="results">
    <div class="results-head">
      <h2 id="results-title">The numbers</h2>
      <select aria-label="Benchmark" id="result-select">${options}</select>
    </div>
    <p class="results-key">The last column compares Scint v0.1.0 (cd621c13) with Rust 1.100.0. Lower is better. Each row has its own scale.</p>
    ${tables.join('\n')}
    <a class="article-link" href="https://github.com/hridaya423/scint/tree/v0.1.0/benchmarks/v0.1.0">Method and raw data</a>
  </section>
  <script>
    const selectResult = document.getElementById('result-select')
    function showResult() {
      for (const panel of document.querySelectorAll('.result-panel')) panel.hidden = panel.id !== selectResult.value
    }
    selectResult.addEventListener('change', showResult)
    window.addEventListener('pageshow', showResult)
  </script>`
}
