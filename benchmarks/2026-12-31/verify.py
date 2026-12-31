"""Check the tables against the timed commands and recompute the program intervals."""
from collections import Counter, defaultdict
import csv
from itertools import permutations, product
import json
from math import exp, isclose, log
from pathlib import Path
import random
from statistics import geometric_mean, mean, median

HERE = Path(__file__).resolve().parent
TOOLS = ('stock', 'v0.1.0', 'scint')


def read(file):
    return json.loads((HERE / file).read_text())


def records(file):
    with (HERE / file).open(newline='') as stream:
        if file.endswith('.csv'):
            yield from csv.DictReader(stream)
        else:
            yield from map(json.loads, stream)


def speedup(groups, base='stock'):
    return geometric_mean(median(row[base]) / median(row['scint']) for row in groups.values())


def check_orders(orders):
    for key, schedule in orders.items():
        assert len(schedule) == 6, key
        assert {tuple(schedule[i][j] for j in range(3)) for i in range(6)} == set(permutations(TOOLS)), key


def builds():
    linux = read('linux.json')
    assert linux['unit'] == 'ms' and linux['rounds'] == 6
    projects = set(read('../v0.1.0/projects.json'))
    orders = defaultdict(lambda: defaultdict(dict))
    counts = Counter()
    outputs = defaultdict(set)
    warmups = set()
    for row in records('commands.csv'):
        task, project, tool = row['task'], row['project'], row['tool']
        turn, order, ns = int(row['turn']), int(row['order']), int(row['ns'])
        assert project in projects and tool in TOOLS and ns > 0 and int(row['swap']) == 0
        if row['stdout']:
            outputs[project].add(row['stdout'])
        if task in ('test', 'repeat-test'):
            assert int(row['passed']) == {'ripgrep': 504, 'hyperfine': 132}[project]
            assert int(row['ignored']) == 0
            counts[tool] += int(row['passed'])
        if turn == -1:
            assert task == 'release' and (project, tool) not in warmups
            warmups.add((project, tool))
            continue
        slots = orders[task, project][turn]
        assert order in range(3) and order not in slots
        slots[order] = tool
        assert linux['commands'][task][project][tool][turn] == ns / 1e6
        if task == 'release':
            for key, field in [('peak_kib', 'peak_kib'), ('exe_bytes', 'bytes')]:
                if row[field]:
                    assert linux['resources'][key][project][tool][turn] == int(row[field])
    check_orders(orders)
    assert len(orders) == 64 and warmups == set(product(projects, TOOLS))
    assert len(outputs) == 7 and all(len(s) == 1 for s in outputs.values())
    assert counts == dict.fromkeys(TOOLS, 7632)
    assert set(orders) == {(t, p) for t, rows in linux['commands'].items() for p in rows}
    for task, rows in linux['commands'].items():
        assert all(set(group) == set(TOOLS) and all(len(v) == 6 for v in group.values()) for group in rows.values())
        print(f'{task:20} {speedup(rows):6.2f}x vs stock')
    for key, rows in linux['resources'].items():
        print(f'{key:20} {1 / speedup(rows) - 1:+.2%} vs stock')


def memory():
    groups = defaultdict(lambda: defaultdict(lambda: defaultdict(list)))
    code = defaultdict(set)
    orders = defaultdict(dict)
    for row in records('memory.jsonl'):
        p, tool = row['project'], row['tool']
        key = 'group_kib' if 'group_kib' in row else 'ns'
        assert row[key] > 0 and row['swap'] == 0 and row['compiled'] > 0
        if key == 'group_kib':
            assert row['pss_samples'] > 0
        order = orders[key, p, row['turn']]
        assert row['order'] not in order
        order[row['order']] = tool
        groups[key][p][tool].append(row[key])
        if tool in ('scint', 'no-thp') and 'text' in row['output']:
            code[p].add(row['output']['text'])
    assert len(code) == 7 and all(len(s) == 1 for s in code.values())
    for key, tools, n in [('group_kib', (*TOOLS, 'no-thp'), 8), ('ns', ('scint', 'no-thp'), 6)]:
        rows = groups[key]
        assert len(rows) == 9
        for p, row in rows.items():
            assert set(row) == set(tools) and all(len(v) == n for v in row.values())
            turns = [orders.pop((key, p, i)) for i in range(n)]
            assert all(set(t.values()) == set(tools) and len(t) == len(tools) for t in turns)
            for position in range(len(tools)):
                assert Counter(t[position] for t in turns) == dict.fromkeys(tools, n // len(tools))
    assert not orders
    print(f"Peak build PSS       {1 / speedup(groups['group_kib']) - 1:+.2%} vs stock")
    print(f"THP off, time        {speedup(groups['ns'], 'no-thp') - 1:+.2%} vs default")


def programs():
    report = read('programs.json')
    samples = defaultdict(dict)
    cpus = {}
    for row in records('programs.csv'):
        test, arm = row['test'], row['arm']
        b, c, m, cpu = (int(row[k]) for k in ('block', 'copy', 'mirror', 'cpu'))
        assert cpus.setdefault((test, b), cpu) == cpu
        assert row['exact'] == 'True' and int(row['ns']) > 0
        assert (b, c, m) not in samples[test, arm]
        samples[test, arm][b, c, m] = int(row['ns'])
    slots = set(product(range(18), range(2), range(2)))
    assert len(samples) == 30 and all(set(row) == slots for row in samples.values())
    rng = random.Random(1878)
    bootstrap = {}
    changes = {}
    for tests in [('literal', 'alt', 'regex', 'unicode'), ('list', 'summary', 'dump', 'dry-run'),
                  ('format',), ('count',)]:
        # A resampled block keeps the CPU, both copies and all tasks of one application together.
        groups = [[b for b in range(18) if cpus[tests[0], b] == cpu] for cpu in report['cpus']]
        assert all(len(g) == 6 for g in groups)
        for test in tests:
            for arm in TOOLS:
                times = samples[test, arm]
                value = geometric_mean(times.values()) / 1e6
                assert isclose(value, report['workloads'][test]['geometricMs'][arm])
            def block(arm, b):
                return mean(log(samples[test, arm][b, c, m]) for c, m in product(range(2), repeat=2))
            changes[test] = [block('scint', b) - block('stock', b) for b in range(18)]
            bootstrap[test] = []
        for _ in range(5000):
            indices = [rng.choice(g) for g in groups for _ in g]
            for test in tests:
                bootstrap[test].append(sum(changes[test][b] for b in indices) / 18)
    bootstrap['all'] = [mean(v) for v in zip(*bootstrap.values())]
    changes['all'] = [mean(v) for v in changes.values()]
    for test, draws in bootstrap.items():
        draws.sort()
        values = [mean(changes[test]), draws[125], draws[-126]]
        expected = report['overall'] if test == 'all' else report['workloads'][test]
        for v, target in zip(values, expected['vsStock'], strict=True):
            assert isclose(100 * (exp(v) - 1), target, abs_tol=0.000001), test
    print(f"Program runtime      {report['overall']['vsStock'][0]:+.2f}% vs stock")


def wsl():
    orders = defaultdict(lambda: defaultdict(dict))
    groups = defaultdict(lambda: defaultdict(lambda: defaultdict(list)))
    outputs = defaultdict(set)
    tasks = {'release': ['release'], 'dev': ['dev', 'repeat', 'after', 'broken', 'repair'],
             'check': ['check', 'repeat'], 'test': ['test', 'repeat']}
    for row in records('wsl.jsonl'):
        p, task, tool = row['project'], row['task'], row['tool']
        assert row['j'] == 8 and row['machine'] == 'wsl' and not row['prepared']
        slots = orders[task, p][row['round']]
        assert row['position'] in range(3) and row['position'] not in slots
        slots[row['position']] = tool
        if task in ('release', 'dev'):
            outputs[task, p].add(row.get('out') or row['stdout'])
        if task == 'test':
            assert row['passed'] == 50 and p == 'hexyl'
        for field in tasks[task]:
            key = 'repeat-' + task if field == 'repeat' else field
            assert row[field] > 0
            groups[key][p][tool].append(row[field])
    check_orders(orders)
    assert len(orders) == 10 and len(outputs) == 6 and all(len(v) == 1 for v in outputs.values())
    for task, rows in groups.items():
        print(f"WSL {task:16} {speedup(rows):6.2f}x vs stock, {speedup(rows, 'v0.1.0'):.2f}x vs v0.1.0")


def forge():
    data = read('forge.json')
    assert set(map(tuple, data['order'])) == set(permutations(('stock', 'scint', 'forge')))
    for key, n in [('builds', 6), ('runs', 36)]:
        for name, row in data[key].items():
            assert set(row) == {'stock', 'forge', 'scint'}
            assert all(len(s) == n and min(s) > 0 for s in row.values())
            print(f"ripgrep {name:12} {median(row['forge']) / median(row['scint']):6.2f}x vs Forge")


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Run without -O to enable assertions.')
    builds()
    memory()
    programs()
    wsl()
    forge()
