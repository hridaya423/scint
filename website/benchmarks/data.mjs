import {readFileSync} from 'node:fs'

const directory = 'benchmarks/2026-12-31'
const read = (name, folder = directory) => readFileSync(new URL('../../' + folder + '/' + name, import.meta.url), 'utf8')
const lines = (name, folder) => read(name, folder).trim().split('\n').map(line => JSON.parse(line))
export const linux = JSON.parse(read('linux.json'))
export const programs = JSON.parse(read('programs.json'))
export const forge = JSON.parse(read('forge.json'))
export const memory = lines('memory.jsonl')
export const wsl = lines('wsl.jsonl')

const repo = 'https://github.com/hridaya423/scint'
export const report = repo + '/tree/main/' + directory
export const raw = 'https://raw.githubusercontent.com/hridaya423/scint/main/' + directory
export const source = repo + '/commit/' + linux.revision
export const revision = linux.revision.slice(0,7)
export const measured = `<a href="${source}">Scint v0.1.0 (${revision})</a>`

const apple = 'benchmarks/apple-silicon'
export const mac = JSON.parse(read('build.json', apple))
export const macBuilds = lines('mac.jsonl', apple)
export const macM4 = lines('m4.jsonl', apple)
export const macPrograms = lines('programs.jsonl', apple)
export const macReport = repo + '/tree/main/' + apple
export const macMeasured = `<a href="${repo}/commit/${mac.revision}">Scint v0.1.0 (${mac.revision.slice(0,7)})</a>`
