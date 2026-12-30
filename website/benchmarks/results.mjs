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

export function results({ commands, programs, forge, resources, median }) {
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
    ['Build', 'first-release', 'Release on restored VMs', 's', 'The original six rounds include the first read of each restored VM’s files. That delayed some early builds.'],
    ['Check', 'check', 'Clean check', 's', 'The first cargo check in a fresh target directory.'],
    ['Check', 'check-after-build', 'Check after a build', 'ms', 'The first cargo check after a clean dev build of ripgrep.'],
    ['Check', 'edit-check', 'Check after an edit', 'ms', 'We changed ripgrep’s main function and ran cargo check again.'],
    ['Check', 'repeat-check', 'Repeat check', 'ms', 'The second cargo check with no changes.'],
    ['Test', 'test-build', 'Compile tests', 's', 'A clean cargo test --no-run.'],
    ['Test', 'test', 'Compile and run tests', 's', 'A separate clean cargo test. Each run passed 504 tests for ripgrep or 132 for hyperfine.'],
    ['Test', 'repeat-test', 'Repeat tests', 's', 'We ran the tests again without editing any files.']
  ]
  for (const [group, key, name, unit, note] of cargo) {
    const rows = Object.entries(commands[key]).map(([label, s]) => row(label, unit, {
      stock: median(s.stock), scint: median(s.scint)
    }))
    const samples = Object.values(commands[key])
    const mean = samples.reduce((sum, t) => sum + Math.log(median(t.scint) / median(t.stock)), 0) / samples.length
    const where = samples.length === 1 ? 'for ripgrep' : 'across ' + samples.length + ' projects'
    const weight = samples.length === 1 ? '' : ' Each project has equal weight in the geometric mean.'
    const summary = `Scint took <strong>${(Math.abs(Math.exp(mean) - 1) * 100).toFixed(1)}% ${mean < 0 ? 'less' : 'more'} time</strong> ${where}.${weight}`
    panel(group, name, unit, note + ' Medians of six runs on eight Linux vCPUs.', rows, summary)
  }
  panel('Programs', 'Program runtime', 'ms',
    'Four programs, ten tasks. Each time is the geometric mean of 72 launches. Gray means the paired 95% interval includes zero.',
    Object.values(programs.workloads).map(s => row(s.label, 'ms', s.geometricMs, s.vsStock)),
    `Scint’s binaries took <strong>${Math.abs(programs.overall.vsStock[0]).toFixed(1)}% less time</strong> overall. Literal search took ${programs.workloads.literal.vsStock[0].toFixed(1)}% longer.`)
  for (const [key, name, scale, note] of [
    ['exe_bytes', 'Executable size', 1024 ** 2, 'Release binaries as built. The bstr and pest projects produce libraries.'],
    ['peak_kib', 'Peak process memory', 1024, 'Largest resident set reported by Linux for a release build. Concurrent processes can use more memory in total.']
  ]) {
    const samples = Object.entries(resources[key]).map(([label, s]) => ({
      label, stock: median(s.stock) / scale, scint: median(s.scint) / scale
    }))
    const change = Math.exp(samples.reduce((sum, t) => sum + Math.log(t.scint / t.stock), 0) / samples.length) - 1
    panel('Programs', name, 'MiB', note + ' Medians of six runs.', samples.map(s => row(s.label, 'MiB', s)),
      `${name} was <strong>${(100 * Math.abs(change)).toFixed(1)}% ${change > 0 ? 'higher' : 'lower'}</strong> with Scint. Each project has equal weight in the geometric mean.`)
  }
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
      part === 'builds' ? 'Scint finished all four builds first. Forge produced faster searches.' : 'Forge finished all three searches first. All 324 searches returned the expected count.', true)
  }
  const options = Array.from(groups, ([label, items]) =>
    `<optgroup label="${label}">${items.join('')}</optgroup>`
  ).join('')
  return `<section class="results" aria-labelledby="results-title" id="results">
    <div class="results-head">
      <h2 id="results-title">The numbers</h2>
      <select aria-label="Benchmark" id="result-select">${options}</select>
    </div>
    <p class="results-key">The last column compares Scint v0.1.0 with Rust 1.100.0. Lower is better. Each row has its own scale.</p>
    ${tables.join('\n')}
    <a class="article-link" href="https://github.com/hridaya423/scint/tree/v0.1.0/benchmarks/v0.1.0">Method and raw timings</a>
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
