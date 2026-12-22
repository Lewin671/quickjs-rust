"""Held-out growth through the additive publisher (policy v9): estimators, guards, dry run."""
import copy
import json
import statistics
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.benchmark import layout_development_qualification as qualification
from tools.benchmark import layout_held_out_policy as growth
from tools.benchmark.case_schedule import binding
from tools.benchmark.development import opportunity_ids as development_ids
from tools.benchmark.held_out import MANIFEST_PATH as HELD_MANIFEST, opportunity_ids as held_ids
from tools.benchmark.layout_development_a2 import bands as development_bands, original_metrics
from tools.benchmark.layout_identity import digest
from tools.benchmark.layout_policy import HELD_OUT_RULE, geomean, load_policy
from tools.benchmark.tests.test_layout_rule import policy

OLD_DIGEST = 'o' * 64
IDS = sorted(held_ids())
ADDED = IDS[-1]
RETAINED = IDS[:-1]
IMAGE = 'b' * 64
HOST = {'test': 'host', 'manifests': {growth.HELD_OUT_MANIFEST: OLD_DIGEST, 'benchmarks/manifest.json': 'm'}}


def raw_case(name, wall, cost_ratio=1., instructions=1.):
    return {'id': name, 'ratios': {'wall_ns': [wall] * 5, 'instructions': [instructions] * 5},
            'costs': {'base': {'wall_ns': [100.] * 5}, 'candidate': {'wall_ns': [100. * cost_ratio] * 5}}}


def held_raw(step=.01):
    return {(k, n): raw_case(n, 1. + step * k, cost_ratio=1. + .002 * k) for k in range(6) for n in IDS}


def aa_packet(host, wall=1., instructions=1.0005):
    return {'pairs': 30, 'host': host, 'measurement_schedule': binding(4), 'cases': [
        {'id': n, 'ratios': {'wall_ns': [wall] * 30, 'instructions': [instructions] * 30}} for n in IDS]}


ORIGINAL = {'cases': [{'id': 'broad/x', 'metrics': {
    'wall_ns': {'aa_median': .99}, 'instructions': {'aa_median': 1.0005}}}]}
DEV_RAW = {(0, 'development/a/b'): raw_case('development/a/b', 1.004),
           (1, 'development/a/b'): raw_case('development/a/b', 1.5)}


def fast(values):
    ratio = geomean([statistics.median(v) for v in values.values()])
    return {'ratio': ratio, 'confidence_interval': {'lower': ratio * .999, 'upper': ratio * 1.001},
            'relative_half_width': .0011, 'precise': True, 'blocks': 30}


def parent_policy():
    parent = policy()
    parent.update(host=copy.deepcopy(HOST), host_node='iMac.lan', measurement_schedule=binding(4),
                  formal_lane_schedule='workers-4', held_out_rule=HELD_OUT_RULE, failures=[],
                  held_out={n: {'wall_band': 1.0123 + i / 1000, 'instruction_band': 1.0009} for i, n in enumerate(RETAINED)},
                  qualification={'v8': 1}, evidence={})
    parent['lanes']['held-out'] = 1.0128
    parent['precision'] = {'cases': {}, 'held_out': {n: {'pairs': 30, 'required_pairs': 30, 'precise': True,
                           'relative_half_width': .01, 'status': 'precise'} for n in RETAINED}}
    return parent


class GrownHostTests(unittest.TestCase):
    def test_only_the_held_out_manifest_digest_moves(self):
        host = copy.deepcopy(HOST)
        value = growth.grown_host(host)
        self.assertEqual(host, HOST)
        self.assertEqual(value['manifests'][growth.HELD_OUT_MANIFEST], digest(HELD_MANIFEST))
        self.assertNotEqual(value, host)
        value['manifests'][growth.HELD_OUT_MANIFEST] = OLD_DIGEST
        self.assertEqual(value, host)
        with self.assertRaisesRegex(ValueError, 'no held-out manifest digest'):
            growth.grown_host({'manifests': {}})


class GrowthBandsTests(unittest.TestCase):
    def test_new_case_uses_the_held_out_estimators_and_retained_cases_are_copied(self):
        parent = parent_policy()
        seed = growth.growth_bands(parent, ORIGINAL, DEV_RAW, held_raw(), aa_packet(HOST))
        self.assertEqual({n: seed['held_out'][n] for n in RETAINED}, parent['held_out'])
        self.assertEqual(seed['held_out_added'], [ADDED])
        band = seed['held_out'][ADDED]
        self.assertAlmostEqual(band['wall_band'], 1.05)  # paired-median spread dominates
        self.assertEqual(band['instruction_band'], 1.0005)
        # The lane is recomputed over the whole grown inventory, not maxed with the parent's.
        self.assertAlmostEqual(seed['held_out_lane'], 1.05)
        quiet = {(k, n): raw_case(n, 1.) for k in range(6) for n in IDS}
        seed = growth.growth_bands(parent, ORIGINAL, DEV_RAW, quiet, aa_packet(HOST))
        self.assertAlmostEqual(seed['held_out'][ADDED]['wall_band'], 1 / .99)  # global bias floor
        self.assertEqual(seed['held_out_lane'], 1.0)
        self.assertEqual(seed['held_out_manifest_sha256'], digest(HELD_MANIFEST))

    def test_growth_must_add_cases_keep_every_parent_case_and_cover_the_whole_inventory(self):
        parent = parent_policy()
        full = copy.deepcopy(parent)
        full['held_out'][ADDED] = {'wall_band': 1.02, 'instruction_band': 1.001}
        with self.assertRaisesRegex(ValueError, 'must add cases'):
            growth.growth_bands(full, ORIGINAL, DEV_RAW, held_raw(), aa_packet(HOST))
        dropped = copy.deepcopy(parent)
        dropped['held_out']['held-out/not/live'] = {'wall_band': 1.02, 'instruction_band': 1.001}
        with self.assertRaisesRegex(ValueError, 'keep every parent case'):
            growth.growth_bands(dropped, ORIGINAL, DEV_RAW, held_raw(), aa_packet(HOST))
        with self.assertRaisesRegex(ValueError, 'inventory mismatch'):
            growth.growth_bands(parent, ORIGINAL, DEV_RAW, {k: v for k, v in held_raw().items() if k[0]},
                                aa_packet(HOST))
        short = aa_packet(HOST)
        short['cases'].pop()
        with self.assertRaisesRegex(ValueError, 'inventory mismatch'):
            growth.growth_bands(parent, ORIGINAL, DEV_RAW, held_raw(), short)


class ExtendTests(unittest.TestCase):
    def setUp(self):
        self.parent = parent_policy()
        self.host = growth.grown_host(self.parent['host'])
        self.seed = {**growth.growth_bands(self.parent, ORIGINAL, DEV_RAW, held_raw(.0003), aa_packet(self.host)),
                     'artifact_type': growth.GROWTH_ARTIFACT, 'measurement_schedule': binding(4)}
        self.policy = {**copy.deepcopy(self.parent), 'qualified': True, 'failures': [],
                       'qualification': {'inherited_v2': {}}}
        self.pilot = aa_packet(self.host)

    def extend(self, seed=None, pilot=None, extensions=None):
        with patch.object(growth, 'analyze', side_effect=fast):
            return growth.extend(self.policy, self.parent, seed or self.seed, pilot or self.pilot,
                                 extensions, host=self.host)

    def test_qualified_growth_adds_the_case_and_refreshes_only_held_out_fields(self):
        result = self.extend()
        self.assertTrue(result['qualified'], result['failures'])
        self.assertEqual({n: result['held_out'][n] for n in RETAINED}, self.parent['held_out'])
        self.assertEqual(set(result['held_out']), set(IDS))
        self.assertEqual(set(result['precision']['held_out']), set(IDS))
        self.assertEqual(result['lanes']['held-out'], self.seed['held_out_lane'])
        self.assertEqual(result['host'], self.host)
        self.assertEqual(result['held_out_rule'], HELD_OUT_RULE)
        self.assertEqual(result['held_out_manifest_sha256'], digest(HELD_MANIFEST))
        self.assertEqual(result['qualification']['held_out_growth']['added'], [ADDED])
        # The inputs are not modified, and nothing outside held-out moved.
        self.assertEqual(self.policy['held_out'], self.parent['held_out'])
        for key in ('cases', 'lanes', 'offsets', 'measurement_schedule', 'formal_lane_schedule'):
            expected = {**self.parent[key], 'held-out': result['lanes']['held-out']} if key == 'lanes' else self.parent[key]
            self.assertEqual(result[key], expected)

    def test_changed_parent_band_dropped_case_or_extra_case_is_refused(self):
        changed = copy.deepcopy(self.seed)
        changed['held_out'][RETAINED[0]]['wall_band'] *= 1.001
        dropped = copy.deepcopy(self.seed)
        dropped['held_out'].pop(RETAINED[0])
        unadded = copy.deepcopy(self.seed)
        unadded['held_out_added'] = []
        wrong_kind = {**self.seed, 'artifact_type': 'quickjs-held-out-a2-bands'}
        for label, seed in (('changed', changed), ('dropped', dropped), ('unadded', unadded), ('kind', wrong_kind)):
            with self.subTest(label), self.assertRaisesRegex(ValueError, 'changes parent bands'):
                self.extend(seed)
        parent_with_more = copy.deepcopy(self.parent)
        parent_with_more['held_out']['held-out/not/live'] = {'wall_band': 1.02, 'instruction_band': 1.001}
        with patch.object(growth, 'analyze', side_effect=fast), self.assertRaisesRegex(ValueError, 'changes parent bands'):
            growth.extend(self.policy, parent_with_more, self.seed, self.pilot, host=self.host)

    def test_wrong_host_or_schedule_is_refused(self):
        with self.assertRaisesRegex(ValueError, 'inventory/host'):
            self.extend(pilot={**self.pilot, 'host': self.parent['host']})
        with self.assertRaisesRegex(ValueError, 'schedule mismatch'):
            self.extend(pilot={**self.pilot, 'measurement_schedule': binding(1)})

    def test_qualification_failures_are_recorded_not_raised(self):
        event = copy.deepcopy(self.pilot)
        event['cases'][0]['ratios']['instructions'] = [1.02] * 30
        self.assertTrue(any('instruction control event' in f for f in self.extend(pilot=event)['failures']))
        seed = copy.deepcopy(self.seed)
        seed['held_out_lane'] = 1.0
        outside = self.extend(seed=seed)
        self.assertFalse(outside['qualified'])
        self.assertIn('held-out: A/A interval outside frozen lane envelope', outside['failures'])
        with patch.object(growth, 'analyze', side_effect=lambda v: {**fast(v), 'precise': False, 'relative_half_width': .05}):
            noisy = growth.extend(self.policy, self.parent, self.seed, self.pilot, host=self.host)
        self.assertTrue(any('continuation incomplete' in f for f in noisy['failures']))
        with self.assertRaisesRegex(ValueError, 'unknown held-out continuation'):
            self.extend(extensions={'held-out/not/live': {}})


class PublisherDryRunTests(unittest.TestCase):
    """The additive publisher end to end on synthetic replays, with and without growth."""

    def build(self, root):
        ids = sorted(development_ids())
        added_dev = ids[-1]
        retained_dev = [n for n in ids if n != added_dev]
        summary = root / 'parent-summary.json'
        summary.write_text(json.dumps({'engines': {'candidate': {'source_revision': 'a' * 40, 'binary_sha256': IMAGE}}}))
        orig = root / 'portfolio-a2.json'
        orig.write_text(json.dumps({'source': {'variants': [{'sha256': IMAGE}]}}))
        parent = parent_policy()
        parent.update(parent_policy_sha256='0' * 64, development_manifest_sha256='1' * 64,
                      evidence={'formal-summary': {'path': str(summary), 'sha256': digest(summary)},
                                'portfolio-a2': {'path': str(orig), 'sha256': digest(orig)}})
        parent['lanes']['development'] = 1.0062
        parent['cases'].update({n: {'wall_band': 1.031, 'instruction_band': 1.0008} for n in retained_dev})
        parent['precision']['cases'] = {n: {'pairs': 30, 'required_pairs': 30, 'relative_half_width': .01,
                                            'precise': True, 'status': 'precise'} for n in parent['cases']}
        parent_path = root / 'v8.json'
        parent_path.write_text(json.dumps(parent))
        non_dev = [n for n in parent['cases'] if not n.startswith('development/')]
        step = lambda k: 1.01 if k == 1 else 1.0
        cell = lambda k: {'ratios': {'wall_ns': [step(k)] * 5, 'instructions': [1.0] * 5},
                          'costs': {'base': {'wall_ns': [10000] * 5}, 'candidate': {'wall_ns': [10000 * step(k)] * 5}}}
        portfolio_raw = {(k, n): cell(k) for n in non_dev for k in range(6)}
        dev_raw = {(k, n): cell(k) for n in ids for k in range(6)}
        a2_path = root / 'dev-a2.json'
        a2_path.write_text('{}')
        seed = {'schema_version': 1, 'artifact_type': 'quickjs-development-a2-bands',
                'parent_policy_sha256': digest(parent_path), 'a2_sha256': digest(a2_path),
                'original_a2_sha256': digest(orig), 'formal_source_revision': 'c' * 40,
                'source_revision': 'a' * 40, 'calibration_binary_sha256': IMAGE, 'measurement_schedule': binding(4),
                **development_bands(parent, original_metrics(portfolio_raw), dev_raw)}
        seed_path = root / 'seed.json'
        seed_path.write_text(json.dumps(seed))
        host = growth.grown_host(parent['host'])
        return dict(ids=ids, parent=parent, parent_path=parent_path, orig=orig, a2_path=a2_path, seed=seed,
                    seed_path=seed_path, host=host, portfolio_raw=portfolio_raw, dev_raw=dev_raw)

    def calibration(self, root, name, lane):
        folder = root / name
        folder.mkdir(exist_ok=True)
        (folder / 'identity.json').write_text(json.dumps({'lane': lane}))
        (folder / 'screen.json').write_text(name)
        return folder / 'screen.json'

    def run_main(self, root, fixture, *, growth_args=True, host=None, live_host=None, live_node='iMac.local',
                 held_pilot_host=None, tamper=None, same_aa=False, attestation_host=None, parent_override=None):
        ids = fixture['ids']
        parent = parent_override if parent_override is not None else fixture['parent']
        host = host or fixture['host']
        live_host = live_host if live_host is not None else host
        parent_path = fixture['parent_path']
        if parent_override is not None:
            parent_path = root / f'parent-{len(list(root.glob("parent-*.json")))}.json'
            parent_path.write_text(json.dumps(parent))
        att = root / 'attestation.json'
        att.write_text(json.dumps({'node': 'iMac.local', 'host': attestation_host or host, 'started_at': 100.0}))
        load_path = root / 'load.log'
        load_path.write_text('')
        bundle_dir = root / 'bundle'
        bundle_dir.mkdir(exist_ok=True)
        for name, payload in (('summary.json', {'lane_schedule': 'workers-4', 'engines': {
                'base': {'source_revision': 'c' * 40, 'binary_sha256': 'd' * 64},
                'candidate': {'source_revision': 'c' * 40, 'binary_sha256': 'd' * 64}}}),
                ('report.json', {'run': {'host': {}}}), ('external-report.json', {}),
                ('sentinel-report.json', {}), ('development-report.json', {})):
            (bundle_dir / name).write_text(json.dumps(payload))
        dev_pilot_path = self.calibration(root, 'dev-aa', 'development')
        band_aa = self.calibration(root, 'held-aa', 'held-out')
        qual_aa = band_aa if same_aa else self.calibration(root, 'held-qual', 'held-out')
        held_a2 = root / 'held-a2.json'
        held_a2.write_text('{}')
        packets = {'a2': {'host': host, 'host_node': 'iMac.lan', 'measurement_schedule': binding(4),
                          'source': {'revision': 'a' * 40}}}
        dev_pilot = {'host': host, 'measurement_schedule': binding(4), 'pairs': 30, 'cases': [
            {'id': n, 'ratios': {'wall_ns': [1.] * 30, 'instructions': [1.] * 30}} for n in ids]}
        band_pilot = aa_packet(host)
        held_pilot = aa_packet(held_pilot_host or host)
        by_path = {dev_pilot_path: dev_pilot, band_aa: band_pilot, qual_aa: held_pilot}
        held_raw_value = held_raw(.0003)
        out = root / f'v9-{len(list(root.glob("v9-*.json")))}.json'
        argv = ['prog', '--parent-policy', str(parent_path), '--parent-sha256', digest(parent_path),
                '--seed', str(fixture['seed_path']), '--a2', str(fixture['a2_path']), '--original-a2', str(fixture['orig']),
                '--portfolio', str(dev_pilot_path), '--formal-bundle', str(bundle_dir), '--formal-revision', 'c' * 40,
                '--host-attestation', str(att), '--formal-load-log', str(load_path), '--output', str(out)]
        held_seed_path = root / 'held-seed.json'
        if growth_args:
            with patch('tools.benchmark.layout_development_a2.replay', side_effect=self.replayer(fixture, packets, held_raw_value)), \
                 patch('tools.benchmark.layout_qualification.replay_calibration', side_effect=lambda p, sha: by_path[p]):
                seed = growth.growth_inputs(parent, digest(parent_path), held_a2, original_metrics(fixture['portfolio_raw']),
                                            digest(fixture['orig']), fixture['dev_raw'], digest(fixture['a2_path']), band_aa, IMAGE, host)
            if tamper:
                tamper(seed)
            held_seed_path.write_text(json.dumps(seed))
            argv += ['--held-out-seed', str(held_seed_path), '--held-out-a2', str(held_a2),
                     '--held-out-aa', str(band_aa), '--held-out-qualification-aa', str(qual_aa)]
        replay = self.replayer(fixture, packets, held_raw_value)
        with patch('sys.argv', argv), \
             patch('tools.benchmark.layout_policy.host_identity', return_value=live_host), \
             patch.object(qualification, 'host_identity', return_value=live_host), \
             patch('platform.node', return_value=live_node), \
             patch('tools.benchmark.layout_development_a2.replay', side_effect=replay), \
             patch('tools.benchmark.layout_qualification.replay_calibration', side_effect=lambda p, sha: by_path[p]), \
             patch('tools.benchmark.pair_disturbance.verify_formal_load'), patch('tools.benchmark.bundle.verify'), \
             patch('tools.benchmark.bundle.development_report_path', return_value=bundle_dir / 'development-report.json'), \
             patch('tools.benchmark.performance_evidence.replay_reports'), \
             patch('tools.benchmark.performance_evidence.validate_bundle', return_value=[]), \
             patch('tools.benchmark.performance_evidence.validate_development', return_value=[]), \
             patch('tools.benchmark.layout_formal_raw.extract', return_value={n: [1.] * 30 for n in fixture['seed']['cases']}), \
             patch.object(qualification, 'analyze', side_effect=fast), patch.object(growth, 'analyze', side_effect=fast):
            code = qualification.main()
        return code, out

    @staticmethod
    def replayer(fixture, packets, held_raw_value):
        def replay(path, expected_hash, lane='development'):
            if lane == 'portfolio':
                return {**packets['a2'], 'host': fixture['parent']['host']}, fixture['portfolio_raw']
            if lane == 'held-out':
                return packets['a2'], held_raw_value
            return packets['a2'], fixture['dev_raw']
        return replay

    def test_growth_publishes_a_loadable_policy_with_one_changed_host_field(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fixture = self.build(root)
            code, out = self.run_main(root, fixture)
            self.assertEqual(code, 0)
            published = json.loads(out.read_text())
            parent = fixture['parent']
            self.assertTrue(published['qualified'], published['failures'])
            self.assertEqual({n: published['held_out'][n] for n in parent['held_out']}, parent['held_out'])
            self.assertEqual(set(published['held_out']), set(IDS))
            self.assertEqual(set(published['precision']['held_out']), set(IDS))
            self.assertEqual({n: published['cases'][n] for n in parent['cases']}, parent['cases'])
            for lane in ('broad', 'sentinel', 'external'):
                self.assertEqual(published['lanes'][lane], parent['lanes'][lane])
            self.assertNotEqual(published['lanes']['development'], parent['lanes']['development'])
            different = {k for k in published['host'] if published['host'][k] != parent['host'][k]}
            self.assertEqual(different, {'manifests'})
            changed = {k for k in published['host']['manifests'] if published['host']['manifests'][k] != parent['host']['manifests'][k]}
            self.assertEqual(changed, {growth.HELD_OUT_MANIFEST})
            self.assertEqual(published['parent_policy_sha256'], digest(fixture['parent_path']))
            self.assertEqual(set(published['held_out_evidence']), {'seed', 'a2', 'band-source-aa', 'qualification-aa'})
            path = root / 'loaded.json'
            path.write_text(json.dumps(published))
            loaded = load_policy(path, digest(path), live=False, live_development=False)
            self.assertEqual(len(loaded['held_out']), len(IDS))

    def test_without_growth_inputs_the_host_and_held_out_stay_the_parents(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fixture = self.build(root)
            code, out = self.run_main(root, fixture, growth_args=False, host=fixture['parent']['host'])
            self.assertEqual(code, 0)
            published = json.loads(out.read_text())
            self.assertEqual(published['host'], fixture['parent']['host'])
            self.assertEqual(published['held_out'], fixture['parent']['held_out'])
            self.assertNotIn('held_out_evidence', published)
            # The parent's host is the only acceptable one when held-out does not grow.
            with self.assertRaisesRegex(ValueError, 'host mismatch'):
                self.run_main(root, fixture, growth_args=False, host=fixture['host'],
                              live_host=fixture['parent']['host'], attestation_host=fixture['host'])
            with self.assertRaisesRegex(ValueError, 'host/recipe mismatch'):
                self.run_main(root, fixture, growth_args=False, host=fixture['host'],
                              live_host=fixture['host'], attestation_host=fixture['host'])

    def test_growth_enforces_live_offsets_node_and_host_through_real_load_policy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fixture = self.build(root)
            bad_offsets = copy.deepcopy(fixture['parent'])
            bad_offsets['offsets'] = [0, 16, 64, 240, 512, 1008]
            with self.assertRaisesRegex(ValueError, 'offsets mismatch'):
                self.run_main(root, fixture, parent_override=bad_offsets)
            with self.assertRaisesRegex(ValueError, 'host/recipe mismatch'):
                self.run_main(root, fixture, live_node='OtherHost.lan')
            with self.assertRaisesRegex(ValueError, 'host/recipe mismatch'):
                self.run_main(root, fixture, live_host=fixture['parent']['host'])
            drifted_live = copy.deepcopy(fixture['host'])
            drifted_live['manifests']['benchmarks/manifest.json'] = 'other'
            with self.assertRaisesRegex(ValueError, 'host/recipe mismatch'):
                self.run_main(root, fixture, live_host=drifted_live)

    def test_replay_original_accepts_held_out_grown_parent_and_rejects_other_drift(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fixture = self.build(root)
            code, out = self.run_main(root, fixture)
            self.assertEqual(code, 0)
            published = json.loads(out.read_text())
            orig_packet = {'host': copy.deepcopy(fixture['parent']['host']), 'host_node': 'iMac.lan',
                           'measurement_schedule': published['measurement_schedule']}
            with patch('tools.benchmark.layout_development_a2.replay',
                       return_value=(orig_packet, fixture['portfolio_raw'])):
                replayed = qualification.replay_original(published, fixture['orig'])
            self.assertEqual(len(replayed['cases']), len({n for _, n in fixture['portfolio_raw']}))
            # Without held_out_evidence, even held-out manifest drift is refused.
            without_growth = copy.deepcopy(published)
            without_growth.pop('held_out_evidence')
            with patch('tools.benchmark.layout_development_a2.replay',
                       return_value=(orig_packet, fixture['portfolio_raw'])), \
                 self.assertRaisesRegex(ValueError, 'original A2 host mismatch'):
                qualification.replay_original(without_growth, fixture['orig'])
            # Any drift outside benchmarks/held-out-preview.json stays refused.
            drifted = copy.deepcopy(orig_packet)
            drifted['host']['manifests']['benchmarks/manifest.json'] = 'different'
            with patch('tools.benchmark.layout_development_a2.replay',
                       return_value=(drifted, fixture['portfolio_raw'])), \
                 self.assertRaisesRegex(ValueError, 'original A2 host mismatch'):
                qualification.replay_original(published, fixture['orig'])
            wrong_node = {**orig_packet, 'host_node': 'OtherHost.lan'}
            with patch('tools.benchmark.layout_development_a2.replay',
                       return_value=(wrong_node, fixture['portfolio_raw'])), \
                 self.assertRaisesRegex(ValueError, 'original A2 host mismatch'):
                qualification.replay_original(published, fixture['orig'])

    def test_growth_rejects_wrong_host_missing_evidence_and_unfrozen_seed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fixture = self.build(root)
            with self.assertRaisesRegex(ValueError, 'host mismatch'):
                self.run_main(root, fixture, attestation_host=fixture['parent']['host'])
            with self.assertRaisesRegex(ValueError, 'inventory/host'):
                self.run_main(root, fixture, held_pilot_host=fixture['parent']['host'])
            with self.assertRaisesRegex(ValueError, 'different run'):
                self.run_main(root, fixture, same_aa=True)
            with self.assertRaisesRegex(ValueError, 'differs from its replayed'):
                self.run_main(root, fixture, tamper=lambda seed: seed['held_out'][ADDED].update(wall_band=9.))
            with self.assertRaisesRegex(ValueError, 'differs from its replayed'):
                self.run_main(root, fixture, tamper=lambda seed: seed['held_out'].update(
                    {RETAINED[0]: {'wall_band': 1.5, 'instruction_band': 1.5}}))
            with self.assertRaisesRegex(ValueError, 'another image'):
                self.run_main(root, fixture, tamper=lambda seed: seed.update(calibration_binary_sha256='f' * 64))
            old_rule = copy.deepcopy(fixture['parent'])
            old_rule.pop('held_out_rule')
            with self.assertRaisesRegex(ValueError, 'persistence rule'):
                self.run_main(root, fixture, parent_override=old_rule)
        for dropped in ('--held-out-a2', '--held-out-aa', '--held-out-qualification-aa', '--held-out-seed'):
            with patch('sys.argv', ['prog'] + sum(
                    ([flag, 'x'] for flag in ('--parent-policy', '--parent-sha256', '--seed', '--a2', '--original-a2',
                                              '--portfolio', '--formal-bundle', '--formal-revision', '--host-attestation',
                                              '--formal-load-log', '--output')), []) + sum(
                    ([flag, 'x'] for flag in ('--held-out-seed', '--held-out-a2', '--held-out-aa',
                                              '--held-out-qualification-aa') if flag != dropped), [])):
                with self.subTest(dropped), self.assertRaisesRegex(ValueError, 'needs its seed'):
                    qualification.main()


class OldPoliciesStillLoadTests(unittest.TestCase):
    def test_every_committed_policy_loads_and_keeps_its_inventory_rules(self):
        root = Path(__file__).resolve().parents[3] / 'benchmarks/policies'
        sidecars = sorted(root.glob('*.sha256'))
        self.assertGreaterEqual(len(sidecars), 8)
        for sidecar in sidecars:
            sha, name = sidecar.read_text().split()
            with self.subTest(name):
                if name.endswith('fat16-layout-v1.json'):  # published unqualified, and refused as such
                    with self.assertRaisesRegex(ValueError, 'not qualified'):
                        load_policy(root / name, sha, live=False, live_development=False)
                    continue
                loaded = load_policy(root / name, sha, live=False, live_development=False)
                self.assertTrue(loaded['qualified'])
                self.assertTrue(loaded['held_out'])


if __name__ == '__main__':
    unittest.main()
