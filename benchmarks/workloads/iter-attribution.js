/*
 * Attribution-only workload for T082 Stage Iter (never a portfolio case,
 * never cited by a policy, never a gate).
 *
 * Isolates iteration-protocol costs across built-in iterators (Array, String
 * BMP and astral code points, Map entries/keys, Set), generator and custom
 * generic-protocol guards, loop binding forms (var / let / const), array size
 * scaling (8 / 64 / 512 elements to separate per-loop setup from per-element
 * cost), and non-loop iteration consumers (spread call, spread literal,
 * array destructuring).
 *
 * Follows the exact host contract of `benchmarks/workloads/generic-sentinels.js`
 * and runs unmodified on both quickjs-rust and QuickJS-NG. Every case reports
 * `operations` equal to the number of elements actually consumed per iteration
 * so instructions/operation reads directly as instructions per element.
 *
 * The host measures process wall time and counters. This program contains no
 * timer.
 */

function fail(message) {
    throw new Error("iter attribution workload: " + message);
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

function buildIntArray(n) {
    var a = [];
    for (var k = 1; k <= n; k++) {
        a.push(k);
    }
    return a;
}

function buildBmpString() {
    var chunk = "aB3z\u00e9\u03b1\u4e2d\u20ac";
    var out = "";
    for (var i = 0; i < 64; i++) {
        out += chunk;
    }
    return out;
}

function buildAstralString() {
    /*
     * 8 Unicode code points per chunk (4 BMP + 4 astral surrogate pairs = 12
     * UTF-16 code units), repeated 64 times = 512 code points (768 code units).
     * Summing `ch.codePointAt(0)` detects any broken code-unit fast path:
     * surrogate pairs sum to 451863/chunk as code points vs 448974/chunk as
     * lone UTF-16 code units.
     */
    var chunk = "a\uD83D\uDE00b\uD83C\uDF0Dc\uD83D\uDE80d\uD801\uDC00";
    var out = "";
    for (var i = 0; i < 64; i++) {
        out += chunk;
    }
    return out;
}

function buildIntMap(n) {
    var map = new Map();
    for (var k = 1; k <= n; k++) {
        map.set(k, k * 2 + 1);
    }
    return map;
}

function buildIntSet(n) {
    var set = new Set();
    for (var k = 1; k <= n; k++) {
        set.add(k);
    }
    return set;
}

function* rangeGen(n) {
    for (var k = 1; k <= n; k++) {
        yield k;
    }
}

function makeRangeIterable(n) {
    return {
        [Symbol.iterator]: function () {
            var cur = 0;
            return {
                next: function () {
                    if (cur < n) {
                        cur += 1;
                        return { value: cur, done: false };
                    }
                    return { value: undefined, done: true };
                }
            };
        }
    };
}

function sum8(a, b, c, d, e, f, g, h) {
    return a + b + c + d + e + f + g + h;
}

/* Floor: indexed array traversal over 512 elements. */
function runArrayIndexLoop(iterations) {
    var a = buildIntArray(512);
    var n = a.length;
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (var k = 0; k < n; k++) {
            checksum += a[k];
        }
    }
    return result(iterations * 512, checksum);
}

/* Array for-of across three pool sizes (8, 64, 512), 512 elements/iteration. */
function runArrayForOf8(iterations) {
    var a = buildIntArray(8);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (var r = 0; r < 64; r++) {
            for (const v of a) {
                checksum += v;
            }
        }
    }
    return result(iterations * 512, checksum);
}

function runArrayForOf64(iterations) {
    var a = buildIntArray(64);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (var r = 0; r < 8; r++) {
            for (const v of a) {
                checksum += v;
            }
        }
    }
    return result(iterations * 512, checksum);
}

function runArrayForOf512(iterations) {
    var a = buildIntArray(512);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (const v of a) {
            checksum += v;
        }
    }
    return result(iterations * 512, checksum);
}

/* Loop binding forms over the same 512-element array: var vs let vs const. */
function runArrayForOfVar(iterations) {
    var a = buildIntArray(512);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (var v of a) {
            checksum += v;
        }
    }
    return result(iterations * 512, checksum);
}

function runArrayForOfLet(iterations) {
    var a = buildIntArray(512);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (let v of a) {
            checksum += v;
        }
    }
    return result(iterations * 512, checksum);
}

/* String code-point iteration: BMP-only vs surrogate pairs (512 code points). */
function runStringForOf(iterations) {
    var text = buildBmpString();
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (const ch of text) {
            checksum += ch.codePointAt(0);
        }
    }
    return result(iterations * 512, checksum);
}

function runStringForOfAstral(iterations) {
    var text = buildAstralString();
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (const ch of text) {
            checksum += ch.codePointAt(0);
        }
    }
    return result(iterations * 512, checksum);
}

/* Built-in Map and Set iterators (512 entries/keys/values per iteration). */
function runMapForOfEntries(iterations) {
    var map = buildIntMap(512);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (const [k, v] of map) {
            checksum += k + v;
        }
    }
    return result(iterations * 512, checksum);
}

function runMapForOfKeys(iterations) {
    var map = buildIntMap(512);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (const k of map.keys()) {
            checksum += k;
        }
    }
    return result(iterations * 512, checksum);
}

function runSetForOf(iterations) {
    var set = buildIntSet(512);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (const v of set) {
            checksum += v;
        }
    }
    return result(iterations * 512, checksum);
}

/* Generic-protocol guards: generator and custom [Symbol.iterator] object. */
function runGeneratorForOf(iterations) {
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (const v of rangeGen(512)) {
            checksum += v;
        }
    }
    return result(iterations * 512, checksum);
}

function runCustomIteratorForOf(iterations) {
    var iterable = makeRangeIterable(512);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (const v of iterable) {
            checksum += v;
        }
    }
    return result(iterations * 512, checksum);
}

/* Non-loop iteration consumers: spread call, spread literal, destructuring. */
function runArraySpreadCall(iterations) {
    var a = buildIntArray(8);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (var r = 0; r < 64; r++) {
            checksum += sum8(...a);
        }
    }
    return result(iterations * 512, checksum);
}

function runArraySpreadLiteral(iterations) {
    var a = buildIntArray(512);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        var copy = [...a];
        checksum += copy.length + copy[0] + copy[255] + copy[511];
    }
    return result(iterations * 512, checksum);
}

function runArrayDestructure(iterations) {
    var a = buildIntArray(3);
    var checksum = 0;
    for (var i = 0; i < iterations; i++) {
        for (var r = 0; r < 128; r++) {
            const [x, y, z] = a;
            checksum += x + y + z;
        }
    }
    return result(iterations * 384, checksum);
}

function run(caseId, iterations) {
    if (caseId === "array_index_loop") return runArrayIndexLoop(iterations);
    if (caseId === "array_forof_8") return runArrayForOf8(iterations);
    if (caseId === "array_forof_64") return runArrayForOf64(iterations);
    if (caseId === "array_forof_512") return runArrayForOf512(iterations);
    if (caseId === "array_forof_var") return runArrayForOfVar(iterations);
    if (caseId === "array_forof_let") return runArrayForOfLet(iterations);
    if (caseId === "string_forof") return runStringForOf(iterations);
    if (caseId === "string_forof_astral") return runStringForOfAstral(iterations);
    if (caseId === "map_forof_entries") return runMapForOfEntries(iterations);
    if (caseId === "map_forof_keys") return runMapForOfKeys(iterations);
    if (caseId === "set_forof") return runSetForOf(iterations);
    if (caseId === "generator_forof") return runGeneratorForOf(iterations);
    if (caseId === "custom_iterator_forof") return runCustomIteratorForOf(iterations);
    if (caseId === "array_spread_call") return runArraySpreadCall(iterations);
    if (caseId === "array_spread_literal") return runArraySpreadLiteral(iterations);
    if (caseId === "array_destructure") return runArrayDestructure(iterations);
    fail("unknown case " + caseId);
}

if (scriptArgs.length !== 3) {
    fail("expected CASE ITERATIONS arguments");
}

var caseId = scriptArgs[1];
var iterations = parseIterations(scriptArgs[2]);
var benchmarkResult = run(caseId, iterations);
var benchmarkOutput = "QJS_BENCH_RESULT " + JSON.stringify({
    case_id: caseId,
    iterations: iterations,
    operations: benchmarkResult.operations,
    checksum: benchmarkResult.checksum
});
if (typeof console !== "undefined") {
    console.log(benchmarkOutput);
}
benchmarkOutput;
