// Development driver: jsonata (MIT) compiles and evaluates query/transform expressions
// over a generated order document. Deterministic: the document is a pure function of an
// integer PRNG; no clock, random or locale function of the library is called, and the
// base64 helpers (which probe `window`/`Buffer`) are left out. Written in post-ES2015
// style: top-level const/let, async/await, destructuring, template literals, classes.
//
// jsonata evaluates asynchronously, so every result arrives through the microtask queue
// after this script's synchronous part. The bundle prints its completion sentinel at the
// end of that part and the output contract is CHECKSUM first, so the sentinel print the
// bundle captured is deferred until the checksum has been printed.
const ROUNDS = 4;
const CUSTOMERS = 36;

let hash = 0;
const mix = (value) => {
  hash = (Math.imul(hash, 31) + (value | 0)) | 0;
};
const mixText = (text) => {
  mix(text.length);
  for (let i = 0; i < text.length; i += 2) mix(text.charCodeAt(i));
};

let seed = 20261222;
const nextInt = (bound) => {
  seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
  return (seed >>> 8) % bound;
};
const pick = (items) => items[nextInt(items.length)];

const REGIONS = ["north", "south", "east", "west", "central"];
const TIERS = ["gold", "silver", "bronze"];
const STATUSES = ["open", "paid", "shipped", "returned"];
const FIRST = ["Ada", "Alan", "Grace", "Linus", "Edsger", "Barbara", "Ken", "Donald", "Margaret", "Dennis"];
const LAST = ["Lovelace", "Turing", "Hopper", "Torvalds", "Dijkstra", "Liskov", "Thompson", "Knuth", "Hamilton", "Ritchie"];
const CATALOG = Array.from({ length: 24 }, (_, i) => ({
  sku: `SKU-${String(100 + i)}`,
  title: `${pick(["Widget", "Gadget", "Gizmo", "Doohickey"])} ${i}`,
  price: 250 + nextInt(9000),
  category: pick(["tools", "toys", "books", "garden"]),
}));

class Generator {
  constructor() {
    this.nextOrder = 1;
  }

  item() {
    const { sku, price, category } = pick(CATALOG);
    return { sku, price, category, qty: 1 + nextInt(6) };
  }

  order() {
    return {
      id: this.nextOrder++,
      status: pick(STATUSES),
      items: Array.from({ length: 1 + nextInt(4) }, () => this.item()),
      note: nextInt(4) === 0 ? `rush ${pick(LAST).toLowerCase()}` : undefined,
    };
  }

  customer(n) {
    return {
      id: n,
      name: `${pick(FIRST)} ${pick(LAST)}`,
      region: pick(REGIONS),
      tier: pick(TIERS),
      email: `user${n}@${pick(REGIONS)}.example.org`,
      orders: Array.from({ length: nextInt(5) }, () => this.order()),
    };
  }

  document() {
    return {
      customers: Array.from({ length: CUSTOMERS }, (_, n) => this.customer(n + 1)),
      catalog: CATALOG,
      settings: { currency: "USD", minimum: 2, limit: 5 },
    };
  }
}

// [source, optional extra bindings]. Together they cover paths, predicates, wildcards
// and descendants, grouping, sorting, arithmetic, string and regex functions, user
// defined (recursive and signature-checked) functions, higher-order functions and the
// transform operator.
const EXPRESSIONS = [
  `customers[tier = "gold"].orders.items[qty > 2].(price * qty)`,
  `$sum(customers.orders.items.(price * qty))`,
  `customers.orders[status = "paid" and $count(items) > $$.settings.minimum].id`,
  `customers.{ "name": name, "orders": $count(orders), "units": $sum(orders.items.qty) }[orders > 1]`,
  `$sort(customers.{ "name": name, "total": $sum(orders.items.(price * qty)) }, function($l, $r) { $l.total > $r.total })[[0..4]]`,
  `customers{ region: $sum(orders.items.(price * qty)) }`,
  `customers.orders.items{ category: $sum(qty) }`,
  `$map(customers[$count(orders) > 2], function($c) { $c.name & " <" & $uppercase($c.region) & ">" })`,
  `$filter(customers.orders, function($o, $i) { $i % 2 = 0 and $count($o.items) > 1 }).id`,
  `$reduce(customers.orders.items, function($acc, $i) { $acc + $i.qty * $i.price }, 0)`,
  `$each(customers{ tier: $count($) }, function($v, $k) { $k & "=" & $v })`,
  `$sift(customers{ region: $average(orders.items.price) }, function($v) { $v > 2000 })`,
  `$zip(customers.name, customers.region)[[0..5]]`,
  `(
    $fact := function($n) { $n <= 1 ? 1 : $n * $fact($n - 1) };
    $fib := function($n) { $n < 2 ? $n : $fib($n - 1) + $fib($n - 2) };
    $compose := function($f, $g) { function($x) { $g($f($x)) } };
    $inc := function($x) <n:n> { $x + 1 };
    $dbl := function($x) <n:n> { $x * 2 };
    [$fact(12), $fib(15), $compose($inc, $dbl)(20), $map([1..6], $compose($dbl, $inc))]
  )`,
  `(
    $totals := customers.{ "id": id, "total": $sum(orders.items.(price * qty)) };
    $top := $totals[total > $average($totals.total)];
    { "count": $count($top), "ids": $top.id, "max": $max($totals.total), "min": $min($totals.total) }
  )`,
  `customers.name.$replace($, /([A-Z])[a-z]+/, function($m) { $m.groups[0] & "." })`,
  `customers[$contains(email, /^user1\\d@/)].{ "who": $substringBefore(email, "@"), "pad": $pad(name, 20, "*") }`,
  `$join(customers[region = "east"].$split(name, " ")[1], ", ")`,
  `$distinct(customers.orders.items.category) ~> $sort() ~> $join("|")`,
  `$merge(customers[[0..3]].{ $string(id): { "n": $count(orders), "t": tier } })`,
  `customers ~> | orders | { "flag": $count(items) > 2 }, ["note"] | ~> $count()`,
  `customers.orders.items.sku ~> $distinct() ~> $map(function($s) { $s & ":" & $string($sum($$.customers.orders.items[sku = $s].qty)) }) ~> $join(";")`,
  `customers.orders.items.{ "line": sku & "x" & $string(qty), "cents": price * qty, "label": $formatBase(qty * 7, 16) }[cents > 12000][[0..7]]`,
  `**.price ~> $sum()`,
  `customers.*.id[$type($) = "number"] ~> $count()`,
  `$lookup(customers[0], "name") & " " & ($keys(customers[0]).$uppercase() ~> $join("/"))`,
  `$round($average(customers.orders.items.price) / 3, 2) + $floor($power(2, 10) / 7) + $abs(-4) + $sqrt(144)`,
  `customers.orders[$exists(note)].{ "id": id, "note": note, "n": $length(note) }`,
  `{ "gold": $count(customers[tier = "gold"]), "orders": $count(customers.orders), "limit": settings.limit, "items": $count(**.items) }`,
];

const fold = (value) => {
  if (value === undefined) {
    mix(-7);
    return;
  }
  mixText(JSON.stringify(value));
};

const run = async () => {
  const generator = new Generator();
  let evaluated = 0;
  for (let round = 0; round < ROUNDS; round++) {
    const document = generator.document();
    for (const source of EXPRESSIONS) {
      const expression = jsonata(source);
      expression.registerFunction("clamp", (value, low, high) => Math.min(Math.max(value, low), high), "<nnn:n>");
      const result = await expression.evaluate(document, { limit: 3 + (round % 3) });
      fold(result);
      evaluated++;
    }
    // A host function bound at evaluation time and a failing expression.
    const extra = jsonata(`$map(customers.orders.items.qty, function($q) { $clamp($q, $limit, 4) })`);
    extra.registerFunction("clamp", (value, low, high) => Math.min(Math.max(value, low), high), "<nnn:n>");
    fold(await extra.evaluate(document, { limit: 2 }));
    try {
      await jsonata(`customers.orders.items.($undefinedFunction(qty))`).evaluate(document);
    } catch (error) {
      mixText(`${error.code}:${error.token ?? ""}`);
    }
    try {
      jsonata(`customers[`);
    } catch (error) {
      mixText(`${error.code}:${error.position}`);
    }
    mix(round);
  }
  mix(evaluated);
};

const finished = run().then(() => print("CHECKSUM " + (hash >>> 0).toString(16)));
if (typeof __qjsExternalHostPrint === "function") {
  const hostPrint = __qjsExternalHostPrint;
  __qjsExternalHostPrint = (text) => {
    finished.then(() => hostPrint(text));
  };
}
