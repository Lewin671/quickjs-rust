"""Qualify an additive development policy without changing frozen v2 evidence.

New case/lane envelopes come only from five-pair A2. Longer screen/formal
A/A qualifies them; it never widens them. Held-out acceptance is inherited
unless the four `--held-out-*` inputs are given: then the held-out inventory
may grow too, under `layout_held_out_policy.growth_*` (fresh six-placement A2
and 30-pair A/A for the new cases, retained held-out bands byte-identical, the
held-out ceiling recomputed over the grown inventory, a second fresh A/A as
qualification). That is the only way the host identity may differ from the
parent's, and only in the held-out manifest digest.
"""
from __future__ import annotations

import argparse
import copy
import json
import platform
from pathlib import Path

from .development import MANIFEST_PATH, opportunity_ids
from .layout_identity import OFFSETS, digest, host_identity, write_json, same_node
from .layout_policy import analyze, load_policy, rows, selection_lanes
from .layout_power import precision_record


def verify_seed_binding(seed, a2, parent_sha, qualified_engine, *, a2_sha, original_sha, formal_revision):
    """The extension uses the parent's qualified image, not a caller's new seed image."""
    if (seed.get('schema_version') != 1 or seed.get('artifact_type') != 'quickjs-development-a2-bands'
            or seed.get('parent_policy_sha256') != parent_sha
            or seed.get('a2_sha256') != a2_sha or seed.get('original_a2_sha256') != original_sha
            or seed.get('formal_source_revision') != formal_revision
            or seed.get('source_revision') != a2['source']['revision']
            or seed.get('source_revision') != qualified_engine['source_revision']
            or seed.get('calibration_binary_sha256') != qualified_engine['binary_sha256']):
        raise ValueError('development seed source/evidence binding mismatch')


def qualify(parent, seed, pilot, formal, extensions=None, formal_extensions=None, *, host=None):
    from .case_schedule import require_same
    require_same(parent, seed, pilot)
    ids = opportunity_ids()
    data = rows(pilot, ids, 30)
    if (set(seed['cases']) != set(parent['cases']) | ids or set(formal) != set(seed['cases'])
            or any(seed['cases'][n] != v for n, v in parent['cases'].items())
            or any(seed['lanes'][n] != v for n, v in parent['lanes'].items()
                   if n not in ('development', 'portfolio'))):
        raise ValueError('development extension changes parent case/lane contracts')
    if pilot['host'] != (host or parent['host']):
        raise ValueError('development A/A parent host mismatch')
    extensions, formal_extensions = extensions or {}, formal_extensions or {}
    if not set(extensions) <= ids or not set(formal_extensions) <= set(formal):
        raise ValueError('unknown development qualification continuation')
    policy = copy.deepcopy(parent)
    policy.update(cases=seed['cases'], lanes=seed['lanes'],
                  development_manifest_sha256=seed['development_manifest_sha256'])
    failures, stats = [], {'development': {}, 'formal': {}}
    precision = copy.deepcopy(parent['precision'])
    precision['formal'] = {}

    def assess(name, original, combined, group, n):
        result = analyze({name: combined})
        initial = analyze({name: original})
        record = precision_record(initial, result, n, base_n=len(original))
        precision.setdefault(group, {})[name] = record or {'pairs': n, 'status': 'incomplete'}
        if record is None or record['status'] == 'needs cap continuation':
            failures.append(name + ': automatic precision continuation incomplete')
        return result

    for name, original in data.items():
        ratios = extensions.get(name, original)
        n = len(ratios['wall_ns'])
        rows({'pairs': n, 'cases': [{'id': name, 'ratios': ratios}]}, [name], n)
        stats['development'][name] = assess(name, original['wall_ns'], ratios['wall_ns'], 'cases', n)
        if min(ratios['instructions']) > max(1.01, seed['cases'][name]['instruction_band']):
            failures.append(name + ': A/A instruction control event')
    lane = analyze({n: r['wall_ns'] for n, r in data.items()})
    stats['development']['lane'] = lane
    ceiling = seed['lanes']['development']
    if (not lane['precise'] or lane['confidence_interval']['upper'] > ceiling
            or lane['confidence_interval']['lower'] < 1 / ceiling):
        failures.append('development: screen A/A interval outside frozen lane envelope')
    for name, original in formal.items():
        combined = formal_extensions.get(name, original)
        stats['formal'][name] = assess(name, original, combined, 'formal', len(combined))
    for name in selection_lanes(policy):
        values = {n: r for n, r in formal.items() if name == 'portfolio' or n.startswith(name + '/')}
        result = analyze(values)
        stats['formal'][name] = result
        ci, ceiling = result['confidence_interval'], seed['lanes'][name]
        if not result['precise'] or ci['upper'] > ceiling or ci['lower'] < 1 / ceiling:
            failures.append(name + ': formal A/A interval outside frozen lane envelope')
    policy.update(qualified=not failures, failures=failures, precision=precision,
                  qualification={'inherited_v2': parent.get('qualification', {}), **stats})
    return policy


def _original_host_matches(orig_host, parent):
    """Compare portfolio-a2's host against the parent's, allowing only held-out growth."""
    if orig_host == parent['host']:
        return True
    if 'held_out_evidence' not in parent:
        return False
    from .layout_held_out_policy import HELD_OUT_MANIFEST
    orig_manifests = orig_host.get('manifests') if isinstance(orig_host, dict) else None
    parent_manifests = parent['host'].get('manifests') if isinstance(parent.get('host'), dict) else None
    if (not isinstance(orig_manifests, dict) or not isinstance(parent_manifests, dict)
            or HELD_OUT_MANIFEST not in orig_manifests or HELD_OUT_MANIFEST not in parent_manifests):
        return False
    compared = copy.deepcopy(orig_host)
    compared['manifests'][HELD_OUT_MANIFEST] = parent_manifests[HELD_OUT_MANIFEST]
    return compared == parent['host']


def replay_original(parent, path):
    """Per-case A/A medians of the parent's original A2, after proving it is the parent's evidence."""
    from .case_schedule import require_same
    if 'portfolio-a2' in parent.get('evidence', {}):
        from .layout_development_a2 import replay, original_metrics
        if digest(path) != parent['evidence']['portfolio-a2']['sha256']:
            raise ValueError('original A2 estimator source hash mismatch')
        orig_hash = json.loads(path.read_text())['source']['variants'][0]['sha256']
        orig_packet, orig_raw = replay(path, orig_hash, 'portfolio')
        require_same(parent, orig_packet)
        if not _original_host_matches(orig_packet['host'], parent) or not same_node(orig_packet['host_node'], parent['host_node']):
            raise ValueError('original A2 host mismatch')
        return original_metrics(orig_raw)
    original_seed = json.loads((Path(__file__).parent / 'tests/fixtures/layout-policy/a2-bands.json').read_text())
    if digest(path) != original_seed['source_sha256']:
        raise ValueError('original A2 estimator source hash mismatch')
    return json.loads(path.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--parent-policy', type=Path, required=True)
    parser.add_argument('--parent-sha256', required=True)
    parser.add_argument('--seed', type=Path, required=True)
    parser.add_argument('--a2', type=Path, required=True)
    parser.add_argument('--original-a2', type=Path, required=True)
    parser.add_argument('--portfolio', type=Path, required=True, help='development-only 30-pair A/A')
    parser.add_argument('--formal-bundle', type=Path, required=True)
    parser.add_argument('--formal-revision', required=True)
    parser.add_argument('--host-attestation', type=Path, required=True)
    parser.add_argument('--formal-load-log', type=Path, required=True)
    parser.add_argument('--continuation', type=Path, action='append', default=[])
    parser.add_argument('--formal-continuation', type=Path, action='append', default=[])
    parser.add_argument('--held-out-seed', type=Path, help='frozen held-out growth seed')
    parser.add_argument('--held-out-a2', type=Path, help='fresh six-placement held-out A2 of the qualified image')
    parser.add_argument('--held-out-aa', type=Path, help='fresh 30-pair held-out A/A that is the band source')
    parser.add_argument('--held-out-qualification-aa', type=Path, help='a second fresh 30-pair held-out A/A')
    parser.add_argument('--held-out-continuation', type=Path, action='append', default=[])
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    growth = [args.held_out_seed, args.held_out_a2, args.held_out_aa, args.held_out_qualification_aa]
    if (any(growth) or args.held_out_continuation) and not all(growth):
        raise ValueError('held-out growth needs its seed, A2, band-source A/A and qualification A/A')
    # The manifest on disk already carries the cases this successor adds, so the
    # parent's recorded development digest (and, on held-out growth, its
    # held-out manifest digest in host_identity) cannot match disk. For
    # held-out growth we load with live=False and verify offsets, host_node and
    # grown_host(parent['host']) == host_identity() explicitly below; qualify()
    # and extend() check the additive successor relations.
    parent = load_policy(args.parent_policy, args.parent_sha256, live=not all(growth), live_development=False)
    host = parent['host']
    if all(growth):
        from .layout_policy import HELD_OUT_RULE
        from .layout_held_out_policy import grown_host
        if parent.get('held_out_rule') != HELD_OUT_RULE:
            raise ValueError('held-out growth needs a parent with the six-layout persistence rule')
        if parent.get('offsets') != list(OFFSETS):
            raise ValueError('layout policy offsets mismatch')
        host = grown_host(host)
        if host != host_identity() or not same_node(parent.get('host_node'), platform.node()):
            raise ValueError('layout policy host/recipe mismatch: recalibration required')
    seed = json.loads(args.seed.read_text())
    from .layout_development_a2 import replay, bands
    a2, raw = replay(args.a2, seed['calibration_binary_sha256'])
    from .case_schedule import require_same
    require_same(parent, seed, a2)
    parent_summary = parent['evidence']['formal-summary']
    parent_path = Path(parent_summary['path'])
    if digest(parent_path) != parent_summary['sha256']:
        raise ValueError('parent qualified image receipt changed')
    qualified_engine = json.loads(parent_path.read_text())['engines']['candidate']
    verify_seed_binding(seed, a2, args.parent_sha256, qualified_engine,
                        a2_sha=digest(args.a2), original_sha=digest(args.original_a2),
                        formal_revision=args.formal_revision)
    original = replay_original(parent, args.original_a2)
    rebuilt = bands(parent, original, raw)
    if any(seed[k] != v for k, v in rebuilt.items()):
        raise ValueError('development seed differs from frozen A2 estimators')
    attestation = json.loads(args.host_attestation.read_text())
    if (a2['host'] != host or not same_node(a2['host_node'], parent['host_node'])
            or not same_node(attestation['node'], parent['host_node'])
            or attestation['host'] != host):
        raise ValueError('development qualification host mismatch')
    from .layout_qualification import replay_calibration, verify_formal_identity
    pilot = replay_calibration(args.portfolio, seed['calibration_binary_sha256'])
    from .pair_disturbance import verify_formal_load
    verify_formal_load(args.formal_load_log.read_text(), attestation['started_at'])
    from .bundle import verify, development_report_path
    from .performance_evidence import replay_reports, validate_bundle, validate_development
    folder = args.formal_bundle
    verify(folder / 'summary.json', folder / 'report.json', folder / 'external-report.json', folder / 'sentinel-report.json')
    dev = development_report_path(folder / 'summary.json')
    if dev is None:
        raise ValueError('development qualification requires a sealed development lane')
    replay_reports(folder / 'report.json', folder / 'external-report.json', folder / 'sentinel-report.json', dev)
    summary = json.loads((folder / 'summary.json').read_text())
    if parent.get('formal_lane_schedule') and summary.get('lane_schedule') != parent['formal_lane_schedule']:
        raise ValueError('formal qualification schedule mismatch')
    verify_formal_identity(summary, args.formal_revision)
    broad, external, sentinel = [json.loads((folder / n).read_text()) for n in ('report.json', 'external-report.json', 'sentinel-report.json')]
    problems = validate_bundle(summary, broad, external, sentinel)
    problems += validate_development(json.loads(dev.read_text()), summary['engines'], broad['run']['host'])
    if problems:
        raise ValueError('formal bundle unhealthy: ' + '; '.join(problems))
    from .layout_formal_raw import extract
    formal = extract(folder, parent['host_node'], development=True)
    from .layout_continuation import replay as replay_screen
    from .layout_formal_continuation import replay as replay_formal
    extended, formal_extended = {}, {}
    for paths, target, reader in ((args.continuation, extended, replay_screen),
                                   (args.formal_continuation, formal_extended, replay_formal)):
        for path in paths:
            name = json.loads(path.read_text())['case_id']
            if name in target:
                raise ValueError('duplicate latest continuation')
            if target is extended:
                ratios, _, recorded = reader(path.resolve(), args.portfolio.resolve(), name)
            else:
                ratios, recorded = reader(path.resolve(), folder.resolve(), name, pilot=formal[name])
            if recorded != host:
                raise ValueError('continuation host mismatch')
            target[name] = ratios
    policy = qualify(parent, seed, pilot, formal, extended, formal_extended, host=host)
    held_paths = {}
    if all(growth):
        from . import layout_held_out_policy as grown
        held_seed = json.loads(args.held_out_seed.read_text())
        if digest(args.held_out_aa) == digest(args.held_out_qualification_aa):
            raise ValueError('held-out qualification A/A must be a different run from the band source')
        if held_seed.get('calibration_binary_sha256') != seed['calibration_binary_sha256']:
            raise ValueError('held-out growth uses another image than the development seed')
        rebuilt = grown.growth_inputs(parent, args.parent_sha256, args.held_out_a2, original, digest(args.original_a2),
                                      raw, digest(args.a2), args.held_out_aa, held_seed['calibration_binary_sha256'], host)
        if rebuilt != held_seed:
            raise ValueError('held-out seed differs from its replayed frozen estimators')
        held_pilot = replay_calibration(args.held_out_qualification_aa, held_seed['calibration_binary_sha256'])
        if json.loads((args.held_out_qualification_aa.parent / 'identity.json').read_text()).get('lane') != 'held-out':
            raise ValueError('held-out qualification A/A is not a held-out calibration')
        held_extended = {}
        for path in args.held_out_continuation:
            name = json.loads(path.read_text())['case_id']
            if name in held_extended:
                raise ValueError('duplicate latest continuation')
            held_extended[name], _, recorded = replay_screen(path.resolve(), args.held_out_qualification_aa.resolve(), name)
            if recorded != host:
                raise ValueError('continuation host mismatch')
            held_paths['held-out-continuation/' + str(len(held_paths))] = path
        policy = grown.extend(policy, parent, held_seed, held_pilot, held_extended, host=host)
        held_paths.update({'seed': args.held_out_seed, 'a2': args.held_out_a2,
                           'band-source-aa': args.held_out_aa, 'qualification-aa': args.held_out_qualification_aa})
    policy['parent_policy_sha256'] = args.parent_sha256
    paths = {'parent': args.parent_policy, 'a2': args.a2, 'original-a2': args.original_a2,
             'seed': args.seed, 'development-aa': args.portfolio,
             'formal-summary': folder / 'summary.json', 'formal-load': args.formal_load_log,
             'host-attestation': args.host_attestation}
    paths.update({'screen-continuation/' + str(i): p for i, p in enumerate(args.continuation)})
    paths.update({'formal-continuation/' + str(i): p for i, p in enumerate(args.formal_continuation)})
    policy['development_evidence'] = {n: {'path': str(p), 'sha256': digest(p)} for n, p in paths.items()}
    if held_paths:
        policy['held_out_evidence'] = {n: {'path': str(p), 'sha256': digest(p)} for n, p in held_paths.items()}
    write_json(args.output, policy)
    print(json.dumps({'qualified': policy['qualified'], 'failures': policy['failures'], 'lanes': policy['lanes']}))
    return 0 if policy['qualified'] else 3


if __name__ == '__main__':
    raise SystemExit(main())
