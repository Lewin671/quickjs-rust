"""Development is selectable evidence; held-out remains independent acceptance."""
import copy
import dataclasses
import json
import tempfile
import unittest
from argparse import Namespace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools.benchmark import bundle, compare, formal_case_context
from tools.benchmark.development import opportunity_ids, MANIFEST_PATH, load_development_manifest
from tools.benchmark.held_out import opportunity_ids as held_ids
from tools.benchmark.layout_identity import digest
from tools.benchmark.layout_policy import load_policy
from tools.benchmark.layout_rule import evaluate
from tools.benchmark.tests.test_layout_rule import policy, packet, change
from tools.benchmark.tests.decision_fixtures import summary, internal, external, development


def extended_policy():
    p = policy()
    p['development_manifest_sha256'] = digest(MANIFEST_PATH)
    p['lanes']['development'] = 1.01
    p['cases'].update({n: {'wall_band': 1.02, 'instruction_band': 1.002} for n in opportunity_ids()})
    return p


class DevelopmentRuleTests(unittest.TestCase):
    def setUp(self):
        self.policy = extended_policy()
        self.data = packet(self.policy)
        self.target = 'development/papaparse/csv'
        self.control = 'development/diff/compare'

    def test_development_target_requires_payoff_all_pairs_and_panel_aggregate(self):
        data = change(self.data, self.target, wall=.90)
        self.assertTrue(evaluate(self.policy, data, [self.target], .97, panel=[data]*6, panel_required=True)['passed'])
        for values in ([.99]*5, [.90]*4 + [1.]):
            bad = change(data, self.target, wall=values)
            self.assertFalse(evaluate(self.policy, bad, [self.target], .97)['passed'])
        with self.assertRaisesRegex(ValueError, 'unknown layout target'):
            evaluate(policy(), packet(), [self.target], .97)

    def test_non_target_development_instruction_floor_and_hard_cap(self):
        for value, label in ((1.01, 'pass'), (1.02, 'control event'), (1.04, 'reject')):
            data = change(self.data, self.control, instructions=value)
            result = evaluate(self.policy, data, [], .97)
            self.assertEqual(result['cases'][self.control]['label'], label)
        self.policy['cases'][self.control]['instruction_band'] = 1.025
        data = change(self.data, self.control, instructions=1.02)
        self.assertTrue(evaluate(self.policy, data, [], .97)['passed'])

    def test_persistent_development_wall_cost_needs_all_six(self):
        data = change(self.data, self.control, wall=1.03)
        self.assertEqual(evaluate(self.policy, data, [], .97)['label'], 'wall event')
        self.assertTrue(evaluate(self.policy, data, [], .97, panel=[data]*5 + [self.data])['passed'])
        self.assertTrue(any('persistent' in f for f in evaluate(self.policy, data, [], .97, panel=[data]*6)['failures']))

    def test_development_lane_cannot_hide_in_a_faster_portfolio(self):
        data = copy.deepcopy(self.data)
        for row in data['cases']:
            row['ratios']['wall_ns'] = [1.015 if row['id'].startswith('development/') else .90]*5
        result = evaluate(self.policy, data, [], .97)
        self.assertLess(result['lanes']['0/portfolio']['ratio'], 1.)
        self.assertTrue(any('development: wall lane' in f for f in result['failures']))

    def test_held_out_never_becomes_a_selection_target(self):
        self.assertFalse(opportunity_ids() & held_ids())
        for name in held_ids():
            with self.assertRaisesRegex(ValueError, 'unknown layout target'):
                evaluate(self.policy, self.data, [name], .97)

    def test_v2_policy_bytes_and_inventory_remain_loadable(self):
        path = Path('benchmarks/policies/imac-x86_64-rust1.95-fat16-layout-v2.json')
        old = load_policy(path, digest(path), live=False)
        self.assertNotIn('development', old['lanes'])
        self.assertEqual(len(old['cases']), 76)
        self.assertEqual(digest(path), '22a1907dae06eb963dcb25592a05973e3bd69153e3c23a70ddec08ef64f07ca6')

    def test_v3_policy_binds_manifest_and_exact_inventory(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'policy.json'
            path.write_text(json.dumps(self.policy))
            load_policy(path, digest(path), live=False)
            for key in ('development_manifest_sha256', 'cases'):
                bad = copy.deepcopy(self.policy)
                if key == 'cases':
                    bad[key].pop(self.target)
                else:
                    bad[key] = 'a'*64
                path.write_text(json.dumps(bad))
                with self.assertRaisesRegex(ValueError, 'development'):
                    load_policy(path, digest(path), live=False)


class DevelopmentBundleTests(unittest.TestCase):
    def test_v2_decision_does_not_judge_unqualified_development_controls(self):
        from tools.benchmark.performance_evaluation import decide
        s = summary('c'*40, 'a'*40)
        s['bundle'] = {'schema_version':2}
        engines = s['engines']
        unit = {'schema_version':3, 'unit_kind':'leaf', 'base_sha':'a'*40,
                'unit_id':'legacy', 'layout_gate':{'policy_path':'test', 'policy_sha256':'b'*64},
                'fast_gate':{'target_ids':['broad/plain_function_call'], 'target_max_candidate_over_base':.97}}
        queue = {'engines':{'candidate':engines['base']}}
        with tempfile.TemporaryDirectory() as tmp, \
             patch('tools.benchmark.performance_decision.validate_unit_against_queue', return_value={}), \
             patch('tools.benchmark.performance_evaluation.verify_profiles', return_value=[]), \
             patch('tools.benchmark.layout_policy.load_policy', return_value=policy()), \
             patch('tools.benchmark.layout_formal.evaluate_formal', return_value=({'passed':True},[],[],{})):
            # There is deliberately no development report. Policy v2's controls
            # stay at 76 even when a caller supplies a newer bundle summary.
            value = decide(unit,'u',queue,'q',s,'s',internal(engines),'b',external(engines),'e','fast',None,
                           sentinel=internal(engines,lane='sentinel'),formal_bundle=Path(tmp))
            self.assertEqual(value['decision'],'retained')
            self.assertFalse(any(n.startswith('development/') for n in value['metrics']))
            self.assertNotIn('development_report_sha256',value['evidence'])

    def test_new_bundle_seals_and_replays_all_development_artifacts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'summary.json').write_text('{}')
            for name in (*bundle.ARTIFACTS, *bundle.DEVELOPMENT_ARTIFACTS):
                (root / name).write_text('{}')
            value = bundle.seal(root)
            self.assertEqual(value['bundle']['schema_version'], 2)
            bundle.verify(root/'summary.json', root/'report.json', root/'external-report.json', root/'sentinel-report.json')
            self.assertEqual(bundle.development_report_path(root/'summary.json'), root.resolve()/'development-report.json')
            with self.assertRaisesRegex(ValueError, 'sealed comparison'):
                bundle.development_report_path(root/'summary.json', root/'other.json')
            (root/'development-raw.jsonl').write_text('changed')
            with self.assertRaisesRegex(ValueError, 'artifact changed'):
                bundle.verify(root/'summary.json', root/'report.json', root/'external-report.json', root/'sentinel-report.json')

    def test_four_lanes_run_in_both_formal_schedules(self):
        engines = summary('c'*40, 'a'*40)['engines']
        dev = development(engines)
        for suite in dev['suites']:
            suite.update(complete_comparison=True, complete_base_comparison=True)
        reports = {'broad': internal(engines), 'sentinel': internal(engines, lane='sentinel'),
                   'external': external(engines), 'development': dev}
        names = {'broad':'report.json', 'sentinel':'sentinel-report.json', 'external':'external-report.json', 'development':'development-report.json'}
        outputs = []
        for concurrent in (False, True):
            with tempfile.TemporaryDirectory() as tmp:
                args = Namespace(output_dir=Path(tmp), development=True, concurrent_lanes=concurrent)
                def lane(name, args, *unused):
                    (args.output_dir/names[name]).write_text(json.dumps(reports[name]))
                    return reports[name]
                with patch.object(compare, '_measure_lane', side_effect=lane), patch.object(compare, 'markdown_for', return_value=''), \
                     patch.object(compare, 'render_markdown', return_value=''):
                    outputs.append(compare._measure(args, None, None, None, None))
        self.assertEqual([p['decision_readiness'] for p in outputs], ['ready_for_unit_gates']*2)
        self.assertTrue(all('development-report.json' in p['bundle']['artifacts'] for p in outputs))

    def test_npm_formal_continuation_checks_pinned_checksum(self):
        from tools.benchmark.tests.test_formal_continuation import FormalContinuationTests
        helper = FormalContinuationTests()
        ctx = helper.context()
        ctx.update(development=True, case=SimpleNamespace(expected_checksum='12345678'))
        result = dataclasses.replace(helper.result(), stdout='CHECKSUM 12345678\n__QJS_EXTERNAL_OK__\n__QJS_EXTERNAL_OK__\n')
        self.assertEqual(formal_case_context.validate_result(ctx, 'base', result), 50)
        for output in ('CHECKSUM abcdef00\n__QJS_EXTERNAL_OK__\n__QJS_EXTERNAL_OK__\n', '__QJS_EXTERNAL_OK__\n__QJS_EXTERNAL_OK__\n'):
            with self.assertRaisesRegex(ValueError, 'formal continuation sample'):
                formal_case_context.validate_result(ctx, 'base', dataclasses.replace(result, stdout=output))

    def test_workers_collect_both_whole_process_lanes_in_the_same_pool(self):
        engines = summary('c'*40, 'a'*40)['engines']
        reports = {'broad':internal(engines), 'sentinel':internal(engines, lane='sentinel'),
                   'external':external(engines), 'development':development(engines)}
        class Internal:
            def __init__(self, *args): pass
            def measure_shard(self, *args): pass
            def merge_shards(self, rows): return True
            def close(self): pass
        class Whole:
            def __init__(self, *args, lane=None, **kwargs):
                self.lane = 'development' if lane is not None else 'external'
                self.cases = [(None, SimpleNamespace(id=self.lane), None, None)]
            def capability(self, i):
                return [{'duration_ns':1, 'phase':'capability'}]*3
            def measurement(self, i, capability):
                assert len(capability) == 3
                return [{'duration_ns':1, 'phase':'measurement'}]*3
            def finish(self, records, output):
                assert len(records) == 6
                assert [r['phase'] for r in records] == ['capability']*3 + ['measurement']*3
                return reports[self.lane]
            def close(self): pass
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root/'source.json'
            path.write_text('{}')
            manifest = SimpleNamespace(path=path, cases=[])
            args = Namespace(output_dir=root, workers=4, blocks=30, seed=0,
                             external_cache=root, candidate=root, base=root, quickjs_ng=root, development=True)
            with patch.object(compare, 'ShardedRun', Internal), patch.object(compare, 'PreviewRun', Whole), \
                 patch.object(compare, '_internal_report', side_effect=lambda lane,*args:reports[lane]):
                result = compare._measure_with_workers(args, {'broad':manifest, 'sentinel':manifest},
                                                       {'broad':[], 'sentinel':[]})
            self.assertEqual(set(result), {'broad', 'sentinel', 'external', 'development'})


class DevelopmentQualificationTests(unittest.TestCase):
    def test_seed_binds_qualified_image_revision_and_each_evidence_source(self):
        from tools.benchmark.layout_development_qualification import verify_seed_binding
        seed = {'schema_version':1, 'artifact_type':'quickjs-development-a2-bands',
                'parent_policy_sha256':'p', 'a2_sha256':'a', 'original_a2_sha256':'o',
                'formal_source_revision':'formal', 'source_revision':'qualified',
                'calibration_binary_sha256':'image'}
        source = {'source':{'revision':'qualified'}}
        engine = {'source_revision':'qualified', 'binary_sha256':'image'}
        kwargs = dict(a2_sha='a', original_sha='o', formal_revision='formal')
        verify_seed_binding(seed,source,'p',engine,**kwargs)
        for field in ('parent_policy_sha256','a2_sha256','original_a2_sha256',
                      'formal_source_revision','source_revision','calibration_binary_sha256'):
            changed = {**seed,field:'different'}
            with self.subTest(field=field),self.assertRaisesRegex(ValueError,'binding mismatch'):
                verify_seed_binding(changed,source,'p',engine,**kwargs)

    def test_a2_uses_both_estimators_and_global_bias_without_changing_old_cases(self):
        from tools.benchmark.layout_development_a2 import bands
        parent = policy()
        original = {'cases': [{'id':n, 'metrics': {
            'wall_ns': {'aa_median':.99, 'paired_median_ratios':[.99,1.002,1.,1.,1.,1.]},
            'instructions': {'aa_median':.999}}} for n in parent['cases']]}
        raw = {}
        for name in opportunity_ids():
            for k in range(6):
                base = [10000]*5
                candidate = [10200 if k == 0 else 10000]*5
                instructions = [1.]*5
                if name == 'development/papaparse/csv':
                    if k == 0:
                        instructions = [1.0001,1.0002,1.0003,1.0004,1.0051]
                    elif k == 1:
                        # The paired median is 1, but the ratio of role medians
                        # is 1.1: correlated raw costs make the estimators differ.
                        base = [10000,20000,30000,1000000,2000000]
                        candidate = [10000,20000,33000,1000000,2000000]
                    elif k == 2:
                        candidate = [10400]*5
                raw[(k,name)] = {'ratios': {'wall_ns':[c/b for c,b in zip(candidate,base)],
                                          'instructions':instructions},
                                 'costs': {'base':{'wall_ns':base},'candidate':{'wall_ns':candidate}}}
        seed = bands(parent, original, raw)
        self.assertEqual({n:seed['cases'][n] for n in parent['cases']},parent['cases'])
        target = seed['cases']['development/papaparse/csv']
        self.assertAlmostEqual(target['wall_band'],1.1)
        self.assertAlmostEqual(target['instruction_band'],1.0051)
        other = next(n for n in opportunity_ids() if n != 'development/papaparse/csv')
        self.assertAlmostEqual(seed['cases'][other]['wall_band'],1.02)
        self.assertAlmostEqual(seed['cases'][other]['instruction_band'],1.0011)
        self.assertAlmostEqual(seed['lanes']['development'],1.02)
        self.assertEqual(seed['lanes']['held-out'],parent['lanes']['held-out'])
        with self.assertRaisesRegex(ValueError,'inventory mismatch'):
            bands(parent, original, {key:v for key,v in raw.items() if key != (5,other)})

    def test_qualification_keeps_parent_and_held_out_budgets_and_requires_lane(self):
        from tools.benchmark import layout_development_qualification as qualification
        from tools.benchmark.layout_policy import geomean
        import statistics
        parent = policy()
        parent['precision'] = {'cases': {}, 'held_out': {}}
        seed = extended_policy()
        pilot = {'host': parent['host'], 'pairs': 30, 'cases': [
            {'id': n, 'ratios': {'wall_ns': [1.]*30, 'instructions': [1.]*30}} for n in opportunity_ids()]}
        formal = {n: [1.]*30 for n in seed['cases']}
        def fast(values):
            ratio = geomean([statistics.median(v) for v in values.values()])
            return {'ratio': ratio, 'confidence_interval': {'lower': ratio*.999, 'upper': ratio*1.001},
                    'relative_half_width': .0011, 'precise': True, 'blocks': 30}
        with patch.object(qualification, 'analyze', side_effect=fast):
            good = qualification.qualify(parent, seed, pilot, formal)
            self.assertTrue(good['qualified'])
            self.assertEqual(good['held_out'], parent['held_out'])
            self.assertEqual(good['evidence'] if 'evidence' in good else {}, parent.get('evidence', {}))
            self.assertEqual(good['precision']['held_out'], parent['precision']['held_out'])
            self.assertEqual(set(good['qualification']['formal']), set(formal) | {'broad', 'sentinel', 'external', 'development', 'portfolio'})
            bad_formal = {n: [1.02]*30 if n.startswith('development/') else [.9]*30 for n in formal}
            bad = qualification.qualify(parent, seed, pilot, bad_formal)
            self.assertFalse(bad['qualified'])
            self.assertTrue(any('development: formal' in f for f in bad['failures']))
            self.assertEqual(bad['lanes'], seed['lanes'])
            changed = copy.deepcopy(seed)
            changed['cases'][next(iter(parent['cases']))]['wall_band'] *= 2
            with self.assertRaisesRegex(ValueError, 'changes parent'):
                qualification.qualify(parent, changed, pilot, formal)

    def test_growing_existing_development_policy_preserves_retained_dev_bands(self):
        from tools.benchmark import layout_development_qualification as qualification
        from tools.benchmark.case_schedule import binding
        from tools.benchmark.layout_development_a2 import bands, original_metrics
        from tools.benchmark.layout_policy import geomean
        import statistics
        ids = sorted(opportunity_ids())
        added = 'development/d3-delaunay/tessellate'
        retained_dev = [n for n in ids if n != added]
        parent = policy()
        parent.update(
            measurement_schedule=binding(4),
            formal_lane_schedule='workers-4',
            parent_policy_sha256='0' * 64,
            development_manifest_sha256='1' * 64,
        )
        parent['lanes']['development'] = 1.0062
        parent['cases'].update({n: {'wall_band': 1.031, 'instruction_band': 1.0008} for n in retained_dev})
        parent['precision'] = {
            'cases': {n: {'pairs': 30, 'required_pairs': 30, 'relative_half_width': 0.01, 'precise': True, 'status': 'precise'}
                      for n in parent['cases']},
            'held_out': {n: {'pairs': 30, 'required_pairs': 30, 'relative_half_width': 0.01, 'precise': True, 'status': 'precise'}
                         for n in parent['held_out']},
        }
        non_dev = [n for n in parent['cases'] if not n.startswith('development/')]
        portfolio_raw = {
            (k, n): {
                'ratios': {'wall_ns': [1.01 if k == 0 else 1.0] * 5, 'instructions': [1.0005] * 5},
                'costs': {'base': {'wall_ns': [10000] * 5}, 'candidate': {'wall_ns': [10100 if k == 0 else 10000] * 5}},
            }
            for n in non_dev for k in range(6)
        }
        dev_raw = {
            (k, n): {
                'ratios': {'wall_ns': [1.05 if (n == added and k == 2) else 1.02 if k == 1 else 1.0] * 5,
                           'instructions': [1.0004 if n != added else 1.0012] * 5},
                'costs': {'base': {'wall_ns': [10000] * 5},
                          'candidate': {'wall_ns': [10500 if (n == added and k == 2) else 10200 if k == 1 else 10000] * 5}},
            }
            for n in ids for k in range(6)
        }
        rebuilt = bands(parent, original_metrics(portfolio_raw), dev_raw)
        # All 86 retained cases (including the 10 existing development cases) stay byte-identical.
        self.assertEqual({n: rebuilt['cases'][n] for n in parent['cases']}, parent['cases'])
        self.assertAlmostEqual(rebuilt['cases'][added]['wall_band'], 1.05)
        self.assertAlmostEqual(rebuilt['cases'][added]['instruction_band'], 1.0012)
        self.assertNotEqual(rebuilt['lanes']['development'], parent['lanes']['development'])
        for lane in ('broad', 'sentinel', 'external', 'held-out'):
            self.assertEqual(rebuilt['lanes'][lane], parent['lanes'][lane])
        seed = {**rebuilt, 'measurement_schedule': binding(4)}
        pilot = {'host': parent['host'], 'measurement_schedule': binding(4), 'pairs': 30, 'cases': [
            {'id': n, 'ratios': {'wall_ns': [1.] * 30, 'instructions': [1.] * 30}} for n in ids]}
        formal = {n: [1.] * 30 for n in seed['cases']}
        def fast(values):
            ratio = geomean([statistics.median(v) for v in values.values()])
            return {'ratio': ratio, 'confidence_interval': {'lower': ratio * .999, 'upper': ratio * 1.001},
                    'relative_half_width': .0011, 'precise': True, 'blocks': 30}
        with patch.object(qualification, 'analyze', side_effect=fast):
            result = qualification.qualify(parent, seed, pilot, formal)
            self.assertTrue(result['qualified'])
            self.assertEqual(result['cases'][retained_dev[0]], parent['cases'][retained_dev[0]])
            self.assertAlmostEqual(result['cases'][added]['wall_band'], 1.05)
            # Mutating a retained development case or a retained non-dev lane still fails.
            bad_case = copy.deepcopy(seed)
            bad_case['cases'][retained_dev[0]]['wall_band'] *= 2
            with self.assertRaisesRegex(ValueError, 'changes parent'):
                qualification.qualify(parent, bad_case, pilot, formal)
            bad_lane = copy.deepcopy(seed)
            bad_lane['lanes']['broad'] *= 2
            with self.assertRaisesRegex(ValueError, 'changes parent'):
                qualification.qualify(parent, bad_lane, pilot, formal)
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / 'v8.json'
            out.write_text(json.dumps(result))
            loaded = load_policy(out, digest(out), live=False, live_development=True)
            self.assertEqual(len(loaded['cases']), len(parent['cases']) + 1)

    def test_main_replays_schedule_parent_portfolio_a2_and_checks_formal_schedule(self):
        from tools.benchmark import layout_development_qualification as qualification
        from tools.benchmark.case_schedule import binding
        from tools.benchmark.layout_development_a2 import bands, original_metrics
        from tools.benchmark.layout_policy import geomean
        import statistics
        ids = sorted(opportunity_ids())
        added = 'development/d3-delaunay/tessellate'
        retained_dev = [n for n in ids if n != added]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            parent_summary = root / 'parent-summary.json'
            parent_summary.write_text(json.dumps({
                'engines': {'candidate': {'source_revision': 'a' * 40, 'binary_sha256': 'b' * 64}},
            }))
            orig_a2_path = root / 'portfolio-a2.json'
            orig_a2_path.write_text(json.dumps({'source': {'variants': [{'sha256': 'b' * 64}]}}))
            parent = policy()
            parent.update(
                host_node='iMac.lan',
                measurement_schedule=binding(4),
                formal_lane_schedule='workers-4',
                parent_policy_sha256='0' * 64,
                development_manifest_sha256='1' * 64,
                evidence={
                    'formal-summary': {'path': str(parent_summary), 'sha256': digest(parent_summary)},
                    'portfolio-a2': {'path': str(orig_a2_path), 'sha256': digest(orig_a2_path)},
                },
            )
            parent['lanes']['development'] = 1.0062
            parent['cases'].update({n: {'wall_band': 1.031, 'instruction_band': 1.0008} for n in retained_dev})
            parent['precision'] = {
                'cases': {n: {'pairs': 30, 'required_pairs': 30, 'relative_half_width': 0.01, 'precise': True, 'status': 'precise'}
                          for n in parent['cases']},
                'held_out': {n: {'pairs': 30, 'required_pairs': 30, 'relative_half_width': 0.01, 'precise': True, 'status': 'precise'}
                             for n in parent['held_out']},
            }
            parent_path = root / 'v7.json'
            parent_path.write_text(json.dumps(parent))
            parent_sha = digest(parent_path)
            non_dev = [n for n in parent['cases'] if not n.startswith('development/')]
            portfolio_raw = {
                (k, n): {
                    'ratios': {'wall_ns': [1.01 if k == 1 else 1.0] * 5, 'instructions': [1.0] * 5},
                    'costs': {'base': {'wall_ns': [10000] * 5},
                              'candidate': {'wall_ns': [10100 if k == 1 else 10000] * 5}},
                }
                for n in non_dev for k in range(6)
            }
            dev_raw = {
                (k, n): {
                    'ratios': {'wall_ns': [1.01 if k == 1 else 1.0] * 5, 'instructions': [1.0] * 5},
                    'costs': {'base': {'wall_ns': [10000] * 5},
                              'candidate': {'wall_ns': [10100 if k == 1 else 10000] * 5}},
                }
                for n in ids for k in range(6)
            }
            a2_path = root / 'dev-a2.json'
            a2_path.write_text('{}')
            seed = {
                'schema_version': 1, 'artifact_type': 'quickjs-development-a2-bands',
                'parent_policy_sha256': parent_sha, 'a2_sha256': digest(a2_path),
                'original_a2_sha256': digest(orig_a2_path), 'formal_source_revision': 'c' * 40,
                'source_revision': 'a' * 40, 'calibration_binary_sha256': 'b' * 64,
                'measurement_schedule': binding(4),
                **bands(parent, original_metrics(portfolio_raw), dev_raw),
            }
            seed_path = root / 'seed.json'
            seed_path.write_text(json.dumps(seed))
            pilot_path = root / 'screen.json'
            pilot_path.write_text('{}')
            att_path = root / 'attestation.json'
            att_path.write_text(json.dumps({'node': 'iMac.local', 'host': parent['host'], 'started_at': 100.0}))
            load_path = root / 'load.log'
            load_path.write_text('')
            bundle_dir = root / 'bundle'
            bundle_dir.mkdir()
            for name, payload in (
                ('summary.json', {'lane_schedule': 'workers-4', 'engines': {
                    'base': {'source_revision': 'c' * 40, 'binary_sha256': 'd' * 64},
                    'candidate': {'source_revision': 'c' * 40, 'binary_sha256': 'd' * 64},
                }}),
                ('report.json', {'run': {'host': {}}}),
                ('external-report.json', {}),
                ('sentinel-report.json', {}),
                ('development-report.json', {}),
            ):
                (bundle_dir / name).write_text(json.dumps(payload))
            out_path = root / 'v8.json'
            a2_packet = {'host': parent['host'], 'host_node': 'iMac.lan', 'measurement_schedule': binding(4),
                         'source': {'revision': 'a' * 40}}
            pilot_packet = {'host': parent['host'], 'measurement_schedule': binding(4), 'pairs': 30,
                            'cases': [{'id': n, 'ratios': {'wall_ns': [1.] * 30, 'instructions': [1.] * 30}} for n in ids]}
            formal_data = {n: [1.] * 30 for n in seed['cases']}
            def fake_replay(path, expected_hash, lane='development'):
                return (a2_packet, portfolio_raw) if lane == 'portfolio' else (a2_packet, dev_raw)
            def fast(values):
                ratio = geomean([statistics.median(v) for v in values.values()])
                return {'ratio': ratio, 'confidence_interval': {'lower': ratio * .999, 'upper': ratio * 1.001},
                        'relative_half_width': .0011, 'precise': True, 'blocks': 30}
            argv = [
                'prog', '--parent-policy', str(parent_path), '--parent-sha256', parent_sha,
                '--seed', str(seed_path), '--a2', str(a2_path), '--original-a2', str(orig_a2_path),
                '--portfolio', str(pilot_path), '--formal-bundle', str(bundle_dir),
                '--formal-revision', 'c' * 40, '--host-attestation', str(att_path),
                '--formal-load-log', str(load_path), '--output', str(out_path),
            ]
            with patch('sys.argv', argv), \
                 patch.object(qualification, 'load_policy', return_value=parent), \
                 patch('tools.benchmark.layout_development_a2.replay', side_effect=fake_replay), \
                 patch('tools.benchmark.layout_qualification.replay_calibration', return_value=pilot_packet), \
                 patch('tools.benchmark.pair_disturbance.verify_formal_load'), \
                 patch('tools.benchmark.bundle.verify'), \
                 patch('tools.benchmark.bundle.development_report_path', return_value=bundle_dir / 'development-report.json'), \
                 patch('tools.benchmark.performance_evidence.replay_reports'), \
                 patch('tools.benchmark.performance_evidence.validate_bundle', return_value=[]), \
                 patch('tools.benchmark.performance_evidence.validate_development', return_value=[]), \
                 patch('tools.benchmark.layout_formal_raw.extract', return_value=formal_data), \
                 patch.object(qualification, 'analyze', side_effect=fast):
                self.assertEqual(qualification.main(), 0)
                published = json.loads(out_path.read_text())
                self.assertEqual(published['parent_policy_sha256'], parent_sha)
                self.assertTrue(published['qualified'])
                # Wrong formal schedule is rejected.
                (bundle_dir / 'summary.json').write_text(json.dumps({
                    'lane_schedule': 'serial', 'engines': {
                        'base': {'source_revision': 'c' * 40, 'binary_sha256': 'd' * 64},
                        'candidate': {'source_revision': 'c' * 40, 'binary_sha256': 'd' * 64},
                    },
                }))
                with self.assertRaisesRegex(ValueError, 'schedule mismatch'):
                    qualification.main()

    def test_development_timeout_manifest_uses_reference_rule_and_refuses_override(self):
        from tools.benchmark.external_timeouts import derive
        original = json.loads(MANIFEST_PATH.read_text())
        rows = [{'phase':'measurement', 'role':'quickjs-ng', 'status':'ok',
                 'binary_sha256':'a'*64, 'suite_id':s['id'], 'case_id':c['id'],
                 'block':b, 'duration_ns':20_000_000_000}
                for s in original['suites'] for c in s['cases'] for b in range(30)]
        provenance = {'job':'reference', 'raw_sha256':'b'*64, 'summary_sha256':'c'*64,
                      'reference_revision':'d'*40, 'reference_binary_sha256':'a'*64,
                      'blocks':30, 'selection':'latest-valid-canonical-NG'}
        new = copy.deepcopy(original)
        new.update(schema_version=2, preview_id='quickjs-development-preview-v2')
        new['measurement']['timeout_policy'] = derive(rows, provenance=provenance)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'manifest.json'
            path.write_text(json.dumps(new))
            manifest = load_development_manifest(path)
            self.assertEqual(set(manifest.measurement.case_timeouts.values()), {80.})
            case = next(iter(new['measurement']['timeout_policy']['cases']))
            new['measurement']['timeout_policy']['cases'][case]['timeout_seconds'] = 81
            path.write_text(json.dumps(new))
            with self.assertRaisesRegex(ValueError, 'reference derivation'):
                load_development_manifest(path)

    def test_committed_v8_policy_stays_loadable_as_an_archived_inventory(self):
        # v8 binds its own 11-case inventory; the live manifest has since grown (v9),
        # so only the archived-policy load applies.
        policy_dir = Path(__file__).resolve().parents[3] / 'benchmarks/policies'
        policy_path = policy_dir / 'imac-x86_64-rust1.95-fat1-layout-v8.json'
        sidecar_path = policy_dir / 'imac-x86_64-rust1.95-fat1-layout-v8.sha256'
        self.assertTrue(policy_path.is_file())
        self.assertTrue(sidecar_path.is_file())
        sidecar_hash, sidecar_name = sidecar_path.read_text().strip().split()
        self.assertEqual(sidecar_name, policy_path.name)
        self.assertEqual(sidecar_hash, digest(policy_path))
        loaded = load_policy(policy_path, sidecar_hash, live=False, live_development=False)
        self.assertTrue(loaded['qualified'])
        self.assertEqual(len(loaded['cases']), 87)
        self.assertEqual(len(loaded['held_out']), 9)
        self.assertIn('development/d3-delaunay/tessellate', loaded['cases'])

    def test_committed_v9_policy_loads_against_live_development_manifest(self):
        policy_dir = Path(__file__).resolve().parents[3] / 'benchmarks/policies'
        policy_path = policy_dir / 'imac-x86_64-rust1.95-fat1-layout-v9.json'
        sidecar_path = policy_dir / 'imac-x86_64-rust1.95-fat1-layout-v9.sha256'
        self.assertTrue(policy_path.is_file())
        self.assertTrue(sidecar_path.is_file())
        sidecar_hash, sidecar_name = sidecar_path.read_text().strip().split()
        self.assertEqual(sidecar_name, policy_path.name)
        self.assertEqual(sidecar_hash, digest(policy_path))
        loaded = load_policy(policy_path, sidecar_hash, live=False, live_development=True)
        self.assertTrue(loaded['qualified'])
        self.assertEqual(len(loaded['cases']), 89)
        self.assertEqual(len(loaded['held_out']), 10)
        self.assertIn('development/zod/validate', loaded['cases'])
        self.assertIn('development/jsonata/transform', loaded['cases'])
        self.assertIn('held-out/mobx/reactions', loaded['held_out'])


if __name__ == '__main__':
    unittest.main()
