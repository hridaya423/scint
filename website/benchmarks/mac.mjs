import {mac, macBuilds, macM4, macPrograms} from './data.mjs'

const fixtures = ['hexyl', 'ripgrep', 'just']
const searches = {
  literal: 'rg · literal', regex: 'rg · regex', alt: 'rg · alternation', unicode: 'rg · Unicode',
  list: 'just · list', summary: 'just · summary', dump: 'just · dump', 'dry-run': 'just · dry run',
  hexdump: 'hexyl · dump'
}

export function macResults(panel, median, change, percent) {
  const environment = `We tested both tools on the same ${mac.runner} runner with ${mac.cpus} logical CPUs and eight Cargo jobs.`
  const commands = {dev: 'cargo build', check: 'cargo check', test: 'cargo test', release: 'cargo build --release'}
  const builds = [
    ['Clean release', 'release', 'release', 's', 'We ran cargo build --release with an empty target directory.'],
    ['Clean dev', 'dev', 'dev', 's', 'We ran cargo build with an empty target directory.'],
    ['First check', 'check', 'check', 's', 'We ran cargo check with an empty target directory.'],
    ['Check after build', 'dev', 'after', 'ms', 'We ran cargo check after two dev builds without changing the source.'],
    ['Repeat build', 'dev', 'repeat', 'ms', 'We ran cargo build again without changing the source.'],
    ['Repeat check', 'check', 'repeat', 'ms', 'We ran cargo check again without changing the source.'],
    ['Report a type error', 'dev', 'broken', 'ms', 'We added a type mismatch, then waited for cargo check to report E0308 at the edited line and exit with code 101.'],
    ['Check after repair', 'dev', 'repair', 'ms', 'We undid the type error and timed the next successful cargo check in the same directory.'],
    ['Run tests', 'test', 'test', 's', 'We ran cargo test with an empty target directory. Both tools passed all 50 tests.'],
    ['Repeat tests', 'test', 'test-repeat', 'ms', 'We ran cargo test again without editing the project. Both tools passed all 50 tests.'],
    ['Executable size', 'release', 'bytes', 'MiB', 'We measured the release executables as built, without extra stripping.']
  ]
  for (const [name, task, field, unit, note] of builds) {
    const weight = task === 'test' ? '' : ' We took the geometric mean of the three project ratios.'
    const projects = task === 'test' ? ['hexyl'] : fixtures
    const measurements = (samples, rounds) => projects.map(label => {
      const runs = samples.filter(r => r.project === label && r.task === task)
      const value = tool => median(runs.filter(r => r.tool === tool).map(r => r[field]), rounds) / (field === 'bytes' ? 1024**2 : 1)
      return {label, stock:value('stock'), scint:value('scint')}
    })
    const speed = rows => 1 + change(rows.map(r => r.stock / r.scint))
    const rows = measurements(macBuilds, 6)
    const ratio = speed(rows)
    const local = ['release', 'dev', 'check'].includes(field)
      ? ` In a separate two-round test on an M4 Pro with two Cargo jobs, Scint ran this command ${speed(measurements(macM4, 2)).toFixed(2)}× as fast as stock.`
      : ''
    const command = ['after', 'broken', 'repair'].includes(field) ? 'cargo check' : commands[task]
    const scope = task === 'test' ? 'On hexyl' : 'Across three projects'
    const summary = field === 'bytes'
      ? `Scint’s release binaries used <strong>${percent(1/ratio-1)} disk space</strong> on Apple Silicon.`
      : field === 'broken'
      ? `Across three projects, the Mac preview reported the type error in <strong>${percent(1/ratio-1)} time</strong> than stock Cargo.`
      : `${scope}, the Mac preview ran <code>${command}</code> <strong>${ratio.toFixed(2)}× as fast</strong> as stock Cargo.`
    panel('Apple Silicon', name, unit,
      `${note} Medians of six runs with dependencies downloaded. We alternated which tool ran first. ${environment}${weight}${local}`, rows, summary)
  }
  const rows = Object.entries(searches).map(([task,label]) => {
    const samples = macPrograms.filter(r => r.task === task)
    if (new Set(samples.map(r => r.stdout + r.stderr)).size !== 1) throw Error('Mac output mismatch for '+task)
    const time = tool => median(samples.filter(r => r.tool === tool).map(r => r.ns), 24) / 1e6
    return {label, stock:time('stock'), scint:time('scint')}
  })
  const delta = change(rows.map(r => r.scint / r.stock))
  panel('Apple Silicon', 'Program runtime', 'ms',
    `We ran the release binaries from the first pair of builds on the same ${mac.runner} runner. Each row shows the median of 24 launches per tool, including startup. All 432 runs matched on standard output and standard error. Each task has equal weight.`,
    rows, `Across nine tasks, programs built with the Mac preview took <strong>${percent(delta)} time</strong> to run than those built with stock Rust.`)
}
