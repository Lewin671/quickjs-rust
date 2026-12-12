"""Versioned, hash-bound policy loading and exact decision-statistic analysis.

Policies are measured envelopes for one host/toolchain/recipe, not confidence
limits or portable constants. Formal precision is checked independently.
"""
from __future__ import annotations

import json
import math
import random
import platform
import statistics
from pathlib import Path

from .layout_identity import OFFSETS, digest, host_identity, same_node
from .statistics import relative_half_width

# v4 policies resolve held-out wall excesses with six matching layouts.
HELD_OUT_RULE = 'six-layout-persistence-v4'
# Plans frozen on a parent policy keep its selection gates, but every decision
# after the successor's publication uses the successor's held-out gate (T059).
HELD_OUT_SUCCESSOR = {
    'path': 'benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v4.json',
    'sha256': '1eb7de462de0cb9f85c581716392d36dedc7c0c655afde1280c5c94c5052754b',
    'parents': ('22a1907dae06eb963dcb25592a05973e3bd69153e3c23a70ddec08ef64f07ca6',   # v2
                'f655f25a86f4933cfb11a097a7e109b493628bc1f9a9d320cd27bd7bf300ba33'),  # v3
}


def geomean(values):
    return math.exp(statistics.fmean(math.log(x) for x in values))


def round_up(value):
    return math.ceil(value * 10000 - 1e-9) / 10000


def selection_lanes(policy):
    """Versioned policy inventory: v2 keeps its original three selection lanes."""
    return ('broad', 'sentinel', 'external', *(
        ('development',) if 'development' in policy['lanes'] else ()), 'portfolio')


def rows(packet, expected=None, pairs=None, *, allow_health=False):
    result = {}
    for row in packet['cases']:
        name = row['id']
        if name in result:
            raise ValueError('duplicate layout case: ' + name)
        if 'health' in row:
            from .case_health import validate_health, CaseHealthFailure
            validate_health(row['health'])
            if row.get('ratios') != {}:
                raise ValueError('failed case carries ratios')
            if not allow_health:
                raise CaseHealthFailure(row['health'])
            result[name] = None
            continue
        ratios = row['ratios']
        for metric in ('wall_ns', 'instructions'):
            values = ratios[metric]
            if len(values) != (pairs or packet['pairs']) or any(
                    type(v) not in (int, float) or not math.isfinite(v) or v <= 0 for v in values):
                raise ValueError(f'{name}: incomplete/nonpositive {metric} pairs')
        result[name] = ratios
    if expected is not None and set(result) != set(expected):
        raise ValueError('layout case inventory mismatch')
    return result


def statistic(ratios):
    return geomean([statistics.median(v) for v in ratios.values()])


def analyze(ratios, draws=20000):
    """Joint block bootstrap of exactly geomean(case median paired ratio)."""
    lengths = {len(v) for v in ratios.values()}
    if len(lengths) != 1 or not lengths or next(iter(lengths)) < 1:
        raise ValueError('bootstrap requires equal nonempty paired block sets')
    n = next(iter(lengths))
    estimate = statistic(ratios)
    randomizer = random.Random(0)
    simulated = []
    for _ in range(draws):
        indexes = [randomizer.randrange(n) for _ in range(n)]
        simulated.append(geomean([statistics.median([v[i] for i in indexes]) for v in ratios.values()]))
    simulated.sort()
    lower, upper = simulated[int(.025 * (draws-1))], simulated[int(.975 * (draws-1))]
    width = relative_half_width(estimate, lower, upper)
    return {'ratio': estimate, 'confidence_interval': {'lower': lower, 'upper': upper},
            'relative_half_width': width, 'blocks': n, 'precise': n >= 30 and width <= .03}


def load_policy(path: Path, sha256: str, *, live=True, live_development=True):
    """Load and validate a qualified layout policy.

    `live` gates the checks that only hold where a measurement is being taken:
    the declared offsets and the host/recipe identity.

    `live_development` gates the two cross-checks that compare the policy's
    development inventory against `benchmarks/development-preview.json` as it
    is on disk. Pass False only where the policy's inventory is *expected* to
    differ from that file: an archived policy, whose inventory is a historical
    fact, or a parent being extended by an additive successor, where the file
    already carries the case the successor adds. Nothing else is relaxed, and
    the lane inventory still has to include `development`. The successor
    relation itself is checked where it belongs, by
    `layout_development_qualification.qualify`, which requires the new case set
    to be the parent's unioned with the live inventory and every retained
    band to be copied unchanged.
    """
    if digest(path) != sha256:
        raise ValueError('layout policy hash mismatch')
    policy = json.loads(path.read_text())
    if policy.get('schema_version') != 1 or policy.get('artifact_type') != 'quickjs-layout-policy':
        raise ValueError('unsupported layout policy schema')
    if policy.get('qualified') is not True:
        raise ValueError('layout policy is not qualified')
    if live and policy.get('offsets') != list(OFFSETS):
        raise ValueError('layout policy offsets mismatch')
    if live and (policy['host'] != host_identity() or not same_node(policy.get('host_node'), platform.node())):
        raise ValueError('layout policy host/recipe mismatch: recalibration required')
    for group in ('cases', 'held_out'):
        if not policy[group]:
            raise ValueError('empty layout policy inventory')
        for bands in policy[group].values():
            for value in bands.values():
                if type(value) not in (int, float) or not math.isfinite(value) or value < 1:
                    raise ValueError('invalid layout policy band')
    if 'held_out_rule' in policy:
        if policy['held_out_rule'] != HELD_OUT_RULE:
            raise ValueError('unsupported held-out rule')
        if any(set(bands) != {'wall_band', 'instruction_band'} for bands in policy['held_out'].values()):
            raise ValueError('held-out persistence policy needs wall and instruction bands')
    expected_lanes = {'broad', 'sentinel', 'external', 'portfolio', 'held-out'}
    if 'development_manifest_sha256' in policy:
        from .development import MANIFEST_PATH, opportunity_ids
        if live_development:
            if policy['development_manifest_sha256'] != digest(MANIFEST_PATH):
                raise ValueError('layout policy development manifest mismatch')
            if {n for n in policy['cases'] if n.startswith('development/')} != opportunity_ids():
                raise ValueError('layout policy development inventory mismatch')
        expected_lanes.add('development')
    if set(policy['lanes']) != expected_lanes:
        raise ValueError('invalid layout lane inventory')
    if any(not math.isfinite(v) or v < 1 for v in policy['lanes'].values()):
        raise ValueError('invalid layout lane ceiling')
    from .case_schedule import identity
    identity(policy)
    from .formal_precision import enabled
    enabled(policy)
    from .layout_power import validate_precision
    validate_precision(policy)
    return policy


def with_held_out_successor(policy, sha256, successor=None):
    """Replace a frozen parent's held-out bands/ceiling/rule by its v4 successor."""
    successor = successor or HELD_OUT_SUCCESSOR
    if successor is None or 'held_out_rule' in policy or sha256 not in successor['parents']:
        return policy, None
    from .layout_identity import ROOT
    # The successor is an archived policy: its development inventory is a
    # historical fact, and only its held-out bands/ceiling/rule are taken
    # below, so the policy-versus-disk development cross-check cannot apply.
    value = load_policy(ROOT / successor['path'], successor['sha256'], live=False,
                        live_development=False)
    if (value.get('held_out_rule') != HELD_OUT_RULE or value['host'] != policy['host']
            or not same_node(value.get('host_node'), policy.get('host_node')) or set(value['held_out']) != set(policy['held_out'])):
        raise ValueError('held-out successor policy does not match the frozen parent host/inventory')
    from .case_schedule import require_same
    require_same(policy, value)
    merged = dict(policy, held_out=value['held_out'], held_out_rule=HELD_OUT_RULE,
                  lanes={**policy['lanes'], 'held-out': value['lanes']['held-out']})
    if 'precision' in policy:
        merged['precision'] = {**policy['precision'], 'held_out': value['precision']['held_out']}
    return merged, successor['sha256']
