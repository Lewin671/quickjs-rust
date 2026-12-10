import json, statistics, math
from pathlib import Path
JOB = Path('/Users/qingyingliu/Code/co-work-space/outputs/imac-bench/'
           '20261210T210507Z-t077-s19ab-screen-r2/out')
REPO = Path('/Users/qingyingliu/Code/co-work-space/projects/quickjs-rust')
POLICY = json.load(open(REPO/'benchmarks/policies/imac-x86_64-rust1.95-fat1-layout-v7.json'))
geo = lambda v: math.exp(sum(map(math.log, v))/len(v))
load = lambda s: [{c['id']: c['ratios'] for c in json.load(open(JOB/f'{s}_v{k}.json'))['cases']}
                  for k in range(6)]
P = {'S19.1': load('S19.1'), 'S19.2': load('S19.2')}
names = sorted(P['S19.1'][0])
out = {'artifact_type': 'quickjs-stage19-screen-adjudication',
       'job': '20261210T210507Z-t077-s19ab-screen-r2',
       'policy': 'imac-x86_64-rust1.95-fat1-layout-v7',
       'offsets': POLICY['offsets'], 'pairs': 3,
       'note': ('3 pairs is below layout_rule.evaluate 5-pair minimum: directional, '
                'not stage acceptance. Rule shape applied manually.'),
       'revisions': {'A_base': '94b170baa94ce159248eb9e898dca129c1774f99',
                     'B_S19.1': 'd6616133e7619f0b48c9f67a1187f3ac93f7a2f5',
                     'C_S19.2': 'ecef608f12266d80272602ddbb56f807bc477cff'},
       'cases': {}, 'lanes': {}, 'composed': {}}
for n in names:
    e = {'instruction_band': POLICY['cases'][n]['instruction_band'],
         'wall_band': POLICY['cases'][n]['wall_band'],
         'instruction_ceiling': max(1.01, POLICY['cases'][n]['instruction_band'])}
    for s, pk in P.items():
        ins = [v for p in pk for v in p[n]['instructions']]
        e[s] = {'instructions_min': min(ins), 'instructions_median': statistics.median(ins),
                'instructions_per_offset': [statistics.median(p[n]['instructions']) for p in pk],
                'wall_per_offset': [statistics.median(p[n]['wall_ns']) for p in pk],
                'wall_geomean': geo([statistics.median(p[n]['wall_ns']) for p in pk])}
    e['composed_instructions'] = e['S19.1']['instructions_median'] * e['S19.2']['instructions_median']
    e['composed_wall'] = e['S19.1']['wall_geomean'] * e['S19.2']['wall_geomean']
    out['cases'][n] = e
for lane in ('broad','sentinel','development','external','portfolio'):
    sel = [n for n in names if lane == 'portfolio' or n.startswith(lane+'/')]
    d = {'n': len(sel), 'ceiling': POLICY['lanes'][lane]}
    for s, pk in P.items():
        d[s] = {'wall_per_offset': [geo([statistics.median(p[n]['wall_ns']) for n in sel]) for p in pk],
                'instructions_geomean': geo([out['cases'][n][s]['instructions_median'] for n in sel])}
        d[s]['wall_geomean'] = geo(d[s]['wall_per_offset'])
    d['composed_instructions_geomean'] = geo([out['cases'][n]['composed_instructions'] for n in sel])
    d['composed_wall_geomean'] = geo([out['cases'][n]['composed_wall'] for n in sel])
    out['lanes'][lane] = d
out['control_breaches'] = {
    'S19.1': {n: out['cases'][n]['S19.1']['instructions_median']
              for n in ['broad/plain_function_call', 'sentinel/recursive_call_tree']},
    'S19.2': {n: out['cases'][n]['S19.2']['instructions_median']
              for n in ['broad/global_read', 'broad/captured_read', 'broad/captured_write',
                        'broad/top_level_function_call', 'external/sunspider-1.0/3d-morph']}}
out['control_events'] = {s: [n for n in names
                             if min(v for p in P[s] for v in p[n]['instructions'])
                             > out['cases'][n]['instruction_ceiling']] for s in P}
dest = REPO/'tasks/diagnostics/T077-stage19-screen/summary.json'
dest.write_text(json.dumps(out, indent=1, sort_keys=True) + '\n')
print('wrote', dest, dest.stat().st_size, 'bytes')
