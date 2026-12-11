// Development driver: d3-delaunay (ISC) triangulates and tessellates point sets.
// Deterministic: every point is a pure function of an integer LCG, and every
// mixed value is an integer, so no float formatting enters the checksum.
// Unlike the ten older drivers this one is written in post-ES2015 style on
// purpose: top-level `const`/`let`, `for (let ...)` loops, loop-body `const`,
// closures capturing the loop binding, and `for-of` over the library's
// generators. One line of output.
const POINTS = 6000;
const QUERIES = 2200;
const ROUNDS = 8;

let hash = 0;
const mix = (value) => {
  hash = ((hash << 5) - hash + (value | 0)) | 0;
};

// Integer LCG: identical point sets on every engine.
let seed = 20261211;
const nextInt = (bound) => {
  seed = (seed * 1103515245 + 12345) & 0x7fffffff;
  return seed % bound;
};

const makePoints = (count) => {
  const flat = new Float64Array(count * 2);
  for (let i = 0; i < count; i++) {
    const x = nextInt(4096);
    const y = nextInt(4096);
    flat[i * 2] = x;
    flat[i * 2 + 1] = y;
  }
  return flat;
};

for (let round = 0; round < ROUNDS; round++) {
  const flat = makePoints(POINTS);
  const delaunay = new d3.Delaunay(flat);

  mix(delaunay.triangles.length);
  mix(delaunay.halfedges.length);
  mix(delaunay.hull.length);

  // Triangle indices are integers; fold a strided sample of them.
  const triangles = delaunay.triangles;
  for (let i = 0; i < triangles.length; i += 7) {
    const a = triangles[i];
    mix(a);
  }

  // Closures created per iteration capturing the loop binding: the per-iteration
  // scope is observable here, so this is not elidable.
  const probes = [];
  for (let q = 0; q < QUERIES; q++) {
    const x = nextInt(4096);
    const y = nextInt(4096);
    probes.push(() => delaunay.find(x, y) + q);
  }
  for (const probe of probes) mix(probe());

  // Generators: `for-of` over neighbors, with a loop-body `const`.
  let neighborSum = 0;
  for (let i = 0; i < POINTS; i += 3) {
    for (const j of delaunay.neighbors(i)) {
      const delta = j - i;
      neighborSum = (neighborSum + delta) | 0;
    }
  }
  mix(neighborSum);

  const voronoi = delaunay.voronoi([0, 0, 4096, 4096]);
  let cells = 0;
  let area2 = 0;
  for (let i = 0; i < POINTS; i += 2) {
    const polygon = voronoi.cellPolygon(i);
    if (polygon === null) continue;
    cells++;
    // Shoelace on clipped, bounded coordinates, rounded to an integer.
    let acc = 0;
    for (let k = 0, n = polygon.length - 1; k < n; k++) {
      const p = polygon[k];
      const r = polygon[k + 1];
      acc += p[0] * r[1] - r[0] * p[1];
    }
    area2 = (area2 + (Math.round(acc) % 1000003)) | 0;
  }
  mix(cells);
  mix(area2);

  for (let i = 0; i < POINTS; i += 11) {
    const inside = voronoi.contains(i, (i * 37) % 4096, (i * 53) % 4096);
    mix(inside ? 1 : 0);
  }

  const hull = delaunay.hullPolygon();
  let hullAcc = 0;
  for (const point of hull) {
    const x = Math.round(point[0]);
    hullAcc = (hullAcc * 31 + x) | 0;
  }
  mix(hullAcc);
  mix(round);
}

print("CHECKSUM " + (hash >>> 0).toString(16));
