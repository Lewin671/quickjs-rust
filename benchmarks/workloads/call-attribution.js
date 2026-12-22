/*
 * Attribution-only workload for call forms (never a portfolio case, never
 * cited by a policy, never a gate).
 *
 * One case per call form, each a loop inside a function over ordinary
 * idiomatic JavaScript, so wall ns per operation reads as the cost of that
 * form against `empty_loop` and the `plain_call` control. Families:
 * controls, exception, parameters, indirection, accessors, classes,
 * callbacks, suspension.
 *
 * Follows the host contract of `benchmarks/workloads/iter-attribution.js` and
 * runs unmodified on quickjs-rust and QuickJS-NG. Scalar cases perform one
 * operation per iteration and fold the call result into the checksum, so a
 * skipped or wrong call changes it. Array cases perform one operation per
 * element of a 64-element array. `async_call` awaits one call to an async
 * function per iteration and reports from a promise reaction once the job
 * queue has drained (`console` is undefined in quickjs-rust, so it falls back
 * to `print`; the host accepts exactly one result line anywhere in stdout).
 *
 * The host measures process wall time and counters. This program contains no
 * timer.
 */

function fail(message) {
    throw new Error("call attribution workload: " + message);
}

function parseIterations(text) {
    var value = Number(text);
    if (!Number.isFinite(value) || value < 0 || Math.floor(value) !== value) {
        fail("iterations must be a non-negative integer");
    }
    return value;
}

function result(operations, checksum) {
    return { operations: operations, checksum: checksum };
}

function addOne(v) {
    return v + 1;
}

function add2(a, b) {
    return a + b;
}

function buildArray64() {
    var a = [];
    for (var k = 1; k <= 64; k++) {
        a.push(k);
    }
    return a;
}

/* 37 is coprime to 64, so this is a permutation of 1..64. */
function buildPermutation64() {
    var a = [];
    for (var k = 0; k < 64; k++) {
        a.push((k * 37) % 64 + 1);
    }
    return a;
}

/*
 * Controls. The two call-free loops add 1 per iteration (linear checksum, so
 * the iteration cap can be high); every other scalar case adds i + 1 unless
 * noted (zero-based triangular, factor 1).
 */
function runEmptyLoop(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += 1;
    }
    return result(n, checksum);
}

function runPlainCall(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += addOne(i);
    }
    return result(n, checksum);
}

function runMethodCall(n) {
    var receiver = { addOne: function (v) { return v + 1; } };
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += receiver.addOne(i);
    }
    return result(n, checksum);
}

/* 64 elements, a hand-written loop calling a function per element: 2144. */
function runIndexLoopCall(n) {
    var a = buildArray64();
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        for (var k = 0; k < 64; k++) {
            checksum += addOne(a[k]);
        }
    }
    return result(n * 64, checksum);
}

/* Exceptions. */
function runTryInLoop(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        try {
            checksum += 1;
        } catch (e) {
            checksum = -1;
        }
    }
    return result(n, checksum);
}

function tryAddOne(v) {
    try {
        return v + 1;
    } catch (e) {
        return -1;
    }
}

function runTryInCallee(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += tryAddOne(i);
    }
    return result(n, checksum);
}

/* The finally block counts runs; the count is added once at the end (factor 2). */
function runFinallyInCallee(n) {
    var finals = 0;
    function finallyAddOne(v) {
        try {
            return v + 1;
        } finally {
            finals += 1;
        }
    }
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += finallyAddOne(i);
    }
    return result(n, checksum + finals);
}

/* Throws a small fresh object, not an Error, so stack capture does not dominate. */
function thrower(v) {
    throw { value: v + 1 };
}

function runThrowCatch(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        try {
            thrower(i);
        } catch (e) {
            checksum += e.value;
        }
    }
    return result(n, checksum);
}

/* Parameter forms. Each call returns i + 1. */
function withDefault(a, b = 1) {
    return a + b;
}

function runDefaultParam(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += withDefault(i);
    }
    return result(n, checksum);
}

function fromPair({ a, b }) {
    return a + b;
}

function runDestructuredParam(n) {
    var source = { a: 0, b: 1 };
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        source.a = i;
        checksum += fromPair(source);
    }
    return result(n, checksum);
}

function restSum(...r) {
    return r[0] + r[1];
}

function runRestParam(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += restSum(i, 1);
    }
    return result(n, checksum);
}

function runSpreadCall(n) {
    var pair = [0, 1];
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        pair[0] = i;
        checksum += add2(...pair);
    }
    return result(n, checksum);
}

/* arguments.length of a three-argument call: linear, factor 3. */
function argumentCount() {
    return arguments.length;
}

function runArgumentsLength(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += argumentCount(i, 1, 2);
    }
    return result(n, checksum);
}

function sumArguments() {
    var s = 0;
    for (var j = 0; j < arguments.length; j++) {
        s += arguments[j];
    }
    return s;
}

function runArgumentsLoop(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += sumArguments(i, 1);
    }
    return result(n, checksum);
}

/* Indirection. Each call returns i + 1. */
function runBoundCall(n) {
    var inc = add2.bind(null, 1);
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += inc(i);
    }
    return result(n, checksum);
}

function runCallJs(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += add2.call(null, i, 1);
    }
    return result(n, checksum);
}

function runApplyArray(n) {
    var pair = [0, 1];
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        pair[0] = i;
        checksum += add2.apply(null, pair);
    }
    return result(n, checksum);
}

function forwardArguments() {
    return add2.apply(this, arguments);
}

function runApplyArguments(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += forwardArguments(i, 1);
    }
    return result(n, checksum);
}

/* Accessors: getter adds its stored base (1) to i; setter stores i + 1. */
class GetterHolder {
    constructor() {
        this._base = 1;
    }
    get base() {
        return this._base;
    }
}

function runGetter(n) {
    var holder = new GetterHolder();
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += i + holder.base;
    }
    return result(n, checksum);
}

class SetterHolder {
    constructor() {
        this._v = 0;
    }
    set value(v) {
        this._v = v + 1;
    }
}

function runSetter(n) {
    var holder = new SetterHolder();
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        holder.value = i;
        checksum += holder._v;
    }
    return result(n, checksum);
}

/* `x${i}` has two strings, so the tag returns i + 2 (factor 2). */
function tagPlusLength(strings, v) {
    return v + strings.length;
}

function runTaggedTemplate(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += tagPlusLength`x${i}`;
    }
    return result(n, checksum);
}

/* Classes. Each iteration adds i + 1 unless noted. */
class SuperBase {
    m(v) {
        return v + 1;
    }
}

class SuperDerived extends SuperBase {
    m(v) {
        return super.m(v);
    }
}

function runSuperMethod(n) {
    var o = new SuperDerived();
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += o.m(i);
    }
    return result(n, checksum);
}

class ConstructBase {
    constructor(v) {
        this.v = v;
    }
}

class ConstructDerived extends ConstructBase {
    constructor(v) {
        super(v + 1);
    }
}

function runDerivedConstruct(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += new ConstructDerived(i).v;
    }
    return result(n, checksum);
}

class PlainConstruct {
    constructor(v) {
        this.v = v + 1;
    }
}

function runBaseConstruct(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += new PlainConstruct(i).v;
    }
    return result(n, checksum);
}

/* Two field initializers contribute 1 + 2: i + 3 (factor 3). */
class FieldConstruct {
    x = 1;
    y = 2;
    constructor(v) {
        this.v = v;
    }
}

function runClassFieldsConstruct(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        var f = new FieldConstruct(i);
        checksum += f.v + f.x + f.y;
    }
    return result(n, checksum);
}

class PrivateHolder {
    #base = 1;
    read(v) {
        return v + this.#base;
    }
}

function runPrivateFieldMethod(n) {
    var o = new PrivateHolder();
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += o.read(i);
    }
    return result(n, checksum);
}

/* Callbacks over a 64-element array holding 1..64 (sum 2080). */
function runArrayForEach(n) {
    var a = buildArray64();
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        a.forEach(function (v) {
            checksum += v + 1;
        });
    }
    return result(n * 64, checksum);
}

/* The callback adds each element; the result array adds length and last: 2209. */
function runArrayMap(n) {
    var a = buildArray64();
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        var m = a.map(function (v) {
            checksum += v;
            return v + 1;
        });
        checksum += m.length + m[63];
    }
    return result(n * 64, checksum);
}

function runArrayReduce(n) {
    var a = buildArray64();
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += a.reduce(function (acc, v) {
            return acc + v + 1;
        }, 0);
    }
    return result(n * 64, checksum);
}

/* Sorts a permuted copy; the sorted array is 1..64, probed at four positions: 130. */
function runArraySort(n) {
    var p = buildPermutation64();
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        var s = p.slice().sort(function (x, y) {
            return x - y;
        });
        checksum += s[0] + s[21] + s[42] + s[63];
    }
    return result(n * 64, checksum);
}

/* Creates a closure over i and passes it to a function that calls it. */
function invokeCallback(cb) {
    return cb();
}

function runClosureCallback(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += invokeCallback(function () {
            return i + 1;
        });
    }
    return result(n, checksum);
}

/* Suspension: a generator yielding 8 values summing to 36 per iteration. */
function* range8() {
    for (var k = 1; k <= 8; k++) {
        yield k;
    }
}

function runGeneratorForOf(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        for (const v of range8()) {
            checksum += v;
        }
    }
    return result(n * 8, checksum);
}

/*
 * One awaited call to an async function per iteration (call, promise,
 * resumption job), driven by one async function so pending jobs stay bounded.
 * Returns a promise of the result.
 */
async function asyncAddOne(v) {
    return v + 1;
}

async function driveAsyncCalls(n) {
    var checksum = 0;
    for (var i = 0; i < n; i++) {
        checksum += await asyncAddOne(i);
    }
    return result(n, checksum);
}

var cases = {
    empty_loop: runEmptyLoop,
    plain_call: runPlainCall,
    method_call: runMethodCall,
    index_loop_call: runIndexLoopCall,
    try_in_loop: runTryInLoop,
    try_in_callee: runTryInCallee,
    finally_in_callee: runFinallyInCallee,
    throw_catch: runThrowCatch,
    default_param: runDefaultParam,
    destructured_param: runDestructuredParam,
    rest_param: runRestParam,
    spread_call: runSpreadCall,
    arguments_length: runArgumentsLength,
    arguments_loop: runArgumentsLoop,
    bound_call: runBoundCall,
    call_js: runCallJs,
    apply_array: runApplyArray,
    apply_arguments: runApplyArguments,
    getter: runGetter,
    setter: runSetter,
    tagged_template: runTaggedTemplate,
    super_method: runSuperMethod,
    derived_construct: runDerivedConstruct,
    base_construct: runBaseConstruct,
    class_fields_construct: runClassFieldsConstruct,
    private_field_method: runPrivateFieldMethod,
    array_foreach: runArrayForEach,
    array_map: runArrayMap,
    array_reduce: runArrayReduce,
    array_sort: runArraySort,
    closure_callback: runClosureCallback,
    generator_forof: runGeneratorForOf,
    async_call: driveAsyncCalls
};

function format(caseId, iterations, benchmarkResult) {
    return "QJS_BENCH_RESULT " + JSON.stringify({
        case_id: caseId,
        iterations: iterations,
        operations: benchmarkResult.operations,
        checksum: benchmarkResult.checksum
    });
}

function report(caseId, iterations, benchmarkResult) {
    var output = format(caseId, iterations, benchmarkResult);
    if (typeof console !== "undefined") {
        console.log(output);
    }
    return output;
}

if (scriptArgs.length !== 3) {
    fail("expected CASE ITERATIONS arguments");
}

var caseId = scriptArgs[1];
var iterations = parseIterations(scriptArgs[2]);
if (!Object.prototype.hasOwnProperty.call(cases, caseId)) {
    fail("unknown case " + caseId);
}
var outcome = cases[caseId](iterations);
var benchmarkOutput;
if (outcome instanceof Promise) {
    outcome.then(function (value) {
        var line = format(caseId, iterations, value);
        if (typeof console !== "undefined") {
            console.log(line);
        } else {
            print(line);
        }
    });
    benchmarkOutput = "pending";
} else {
    benchmarkOutput = report(caseId, iterations, outcome);
}
benchmarkOutput;
