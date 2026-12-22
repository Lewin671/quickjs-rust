// Development driver: zod (MIT) validates generated records against a varied schema set.
// Deterministic: every record is a pure function of an integer PRNG, and only integers
// and strings from the library's own results (parsed values, issue codes, paths and
// messages) enter the checksum. Written in post-ES2015 style: top-level const/let,
// destructuring, spread, template literals, optional chaining, classes and Map/Set.
// One line of output.
const { z } = Zod;

const ROUNDS = 6;
const RECORDS = 260;

let hash = 0;
const mix = (value) => {
  hash = (Math.imul(hash, 31) + (value | 0)) | 0;
};
const mixText = (text) => {
  mix(text.length);
  for (let i = 0; i < text.length; i += 3) mix(text.charCodeAt(i));
};

let seed = 20261221;
const nextInt = (bound) => {
  seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
  return (seed >>> 8) % bound;
};
const pick = (items) => items[nextInt(items.length)];
const chance = (percent) => nextInt(100) < percent;

// ---- Schemas --------------------------------------------------------------

const Role = z.enum(["admin", "editor", "viewer", "guest"]);

const Address = z.object({
  street: z.string().min(3).max(40),
  city: z.string().min(2),
  zip: z.string().regex(/^\d{5}(-\d{4})?$/, "Invalid ZIP code"),
  country: z.literal("US").default("US"),
});

const User = z
  .object({
    id: z.number().int().positive(),
    name: z.string().trim().min(2).max(24),
    email: z.string().email().transform((value) => value.toLowerCase()),
    age: z.number().int().min(13).max(120).optional(),
    role: Role.default("viewer"),
    tags: z.array(z.string().min(1).max(10)).max(4).default([]),
    address: Address.nullable(),
    score: z.coerce.number().min(0).max(1000),
  })
  .strict();

const Money = z.preprocess(
  (value) => (typeof value === "string" ? Number(value.replace(/^\$/, "")) : value),
  z.number().nonnegative().max(100000).transform((amount) => Math.round(amount * 100)),
);

const Line = z.object({
  sku: z.string().regex(/^[A-Z]{3}-\d{4}$/),
  qty: z.number().int().min(1).max(99),
  price: Money,
  note: z.string().max(20).optional(),
});

const Order = z
  .object({
    id: z.string().uuid(),
    customer: z.number().int().positive(),
    lines: z.array(Line).min(1).max(6),
    coupon: z.string().length(6).startsWith("C").nullish(),
    shipping: z.union([z.literal("pickup"), z.object({ days: z.number().int().min(1).max(14) })]),
  })
  .refine((order) => order.lines.reduce((sum, line) => sum + line.qty, 0) <= 200, {
    message: "Too many units",
    path: ["lines"],
  });

const Signup = z
  .object({
    username: z.string().min(3).max(16).regex(/^[a-z][a-z0-9_]*$/),
    password: z.string().min(8),
    confirm: z.string(),
  })
  .superRefine((value, context) => {
    if (value.password !== value.confirm) {
      context.addIssue({ code: z.ZodIssueCode.custom, message: "Passwords differ", path: ["confirm"] });
    }
    if (!/\d/.test(value.password)) {
      context.addIssue({ code: z.ZodIssueCode.custom, message: "Needs a digit", path: ["password"] });
    }
  });

const Range = z
  .object({ from: z.number().int(), to: z.number().int() })
  .refine(({ from, to }) => to >= from, { message: "to must not precede from", path: ["to"] })
  .transform(({ from, to }) => ({ from, to, length: to - from }));

const Csv = z
  .string()
  .transform((text) => text.split(",").map((part) => part.trim()))
  .pipe(z.array(z.string().regex(/^\d+$/).transform(Number)).min(1).max(8));

const Event = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("click"),
    x: z.number().int().min(0).max(1920),
    y: z.number().int().min(0).max(1080),
    target: z.string().min(1),
  }),
  z.object({
    kind: z.literal("key"),
    code: z.string().length(1),
    modifiers: z.array(z.enum(["ctrl", "alt", "shift"])).default([]),
  }),
  z.object({ kind: z.literal("scroll"), delta: z.number().min(-500).max(500) }),
  z.object({ kind: z.literal("batch"), events: z.lazy(() => z.array(Event).max(3)) }),
]);

const Config = z.record(z.string().regex(/^[a-z.]+$/), z.union([z.string(), z.number(), z.boolean(), z.null()]));
const Point = z.tuple([z.number().int(), z.number().int()]).rest(z.number().int().min(0));
const Unique = z.set(z.number().int().min(0).max(20)).min(1).max(6);
const Inventory = z.map(z.string().min(2), z.number().int().nonnegative());
const Tagged = z.intersection(
  z.object({ id: z.number().int() }),
  z.object({ label: z.string().min(1), weight: z.number().min(0).max(10).catch(1) }),
);
const Slug = z.string().min(3).max(30).regex(/^[a-z0-9-]+$/).brand("Slug");

// ---- Generators -----------------------------------------------------------

const WORDS = ["alpha", "bravo", "delta", "echo", "gamma", "kilo", "lima", "omega", "sigma", "tango"];
const word = () => pick(WORDS);
const hex = (count) => {
  let text = "";
  for (let i = 0; i < count; i++) text += "0123456789abcdef"[nextInt(16)];
  return text;
};
const uuid = () => `${hex(8)}-${hex(4)}-4${hex(3)}-a${hex(3)}-${hex(12)}`;

// Break a valid record with a library-visible fault about one time in three.
const damage = (value, faults) => (chance(34) ? pick(faults)(value) : value);

const makeUser = (n) =>
  damage(
    {
      id: n + 1,
      name: chance(10) ? ` ${word()} ` : `${word()}${nextInt(90)}`,
      email: `${word()}.${word()}@${word()}.example.com`,
      ...(chance(70) ? { age: 13 + nextInt(60) } : {}),
      ...(chance(60) ? { role: pick(["admin", "editor", "viewer", "guest"]) } : {}),
      ...(chance(60) ? { tags: Array.from({ length: nextInt(4) }, word) } : {}),
      address: chance(75)
        ? { street: `${nextInt(999)} ${word()} st`, city: word(), zip: String(10000 + nextInt(89999)) }
        : null,
      score: chance(50) ? nextInt(1000) : String(nextInt(1000)),
    },
    [
      (v) => ({ ...v, email: v.email.replace("@", "") }),
      (v) => ({ ...v, age: 5 }),
      (v) => ({ ...v, role: "root" }),
      (v) => ({ ...v, extra: true }),
      (v) => ({ ...v, id: -v.id }),
      (v) => ({ ...v, address: { ...v.address, zip: "12" } }),
      (v) => ({ ...v, tags: ["", "x".repeat(12), "a", "b", "c"] }),
      ({ score, ...rest }) => rest,
    ],
  );

const makeOrder = (n) =>
  damage(
    {
      id: uuid(),
      customer: 1 + nextInt(500),
      lines: Array.from({ length: 1 + nextInt(4) }, (_, i) => ({
        sku: `${"ABCDEFGH"[nextInt(8)]}${"XYZ"[nextInt(3)]}Q-${1000 + nextInt(8999)}`,
        qty: 1 + nextInt(30),
        price: chance(50) ? `$${nextInt(900)}.${10 + nextInt(89)}` : nextInt(900) + 0.25,
        ...(chance(20) ? { note: word() } : {}),
      })),
      ...(chance(50) ? { coupon: `C${hex(5)}` } : chance(50) ? { coupon: null } : {}),
      shipping: chance(30) ? "pickup" : { days: 1 + nextInt(10) },
    },
    [
      (v) => ({ ...v, id: v.id.slice(1) }),
      (v) => ({ ...v, lines: [] }),
      (v) => ({ ...v, lines: v.lines.map((line) => ({ ...line, qty: 99 })).concat(v.lines, v.lines) }),
      (v) => ({ ...v, shipping: { days: 30 } }),
      (v) => ({ ...v, coupon: "XYZ" }),
      (v) => ({ ...v, lines: [{ ...v.lines[0], sku: "bad" }] }),
    ],
  );

const makeSignup = () => {
  const password = `${word()}${nextInt(10)}${word()}`;
  return damage(
    { username: `${word()}_${nextInt(99)}`, password, confirm: password },
    [
      (v) => ({ ...v, confirm: v.confirm + "!" }),
      (v) => ({ ...v, password: "short", confirm: "short" }),
      (v) => ({ ...v, username: "9" + v.username }),
      (v) => ({ ...v, password: "nodigitshere", confirm: "nodigitshere" }),
    ],
  );
};

const makeEvent = (depth = 0) => {
  const kind = pick(depth < 2 ? ["click", "key", "scroll", "batch"] : ["click", "key", "scroll"]);
  const event =
    kind === "click"
      ? { kind, x: nextInt(1920), y: nextInt(1080), target: word() }
      : kind === "key"
        ? { kind, code: "abcdefgh"[nextInt(8)], ...(chance(50) ? { modifiers: [pick(["ctrl", "alt", "shift"])] } : {}) }
        : kind === "scroll"
          ? { kind, delta: nextInt(1000) - 500 }
          : { kind, events: Array.from({ length: nextInt(4) }, () => makeEvent(depth + 1)) };
  return depth === 0 ? damage(event, [(v) => ({ ...v, kind: "hover" }), (v) => ({ ...v, x: -1 }), () => ({})]) : event;
};

const makeMisc = (n) => ({
  range: chance(80) ? { from: nextInt(100), to: nextInt(200) } : { from: "1", to: 2 },
  csv: chance(80) ? Array.from({ length: 1 + nextInt(5) }, () => nextInt(500)).join(", ") : "1, x, 3",
  config: Object.fromEntries(
    Array.from({ length: 1 + nextInt(5) }, () => [
      chance(90) ? `${word()}.${word()}` : "Bad Key",
      pick([word(), nextInt(100), chance(50), null, [1]]),
    ]),
  ),
  point: chance(80) ? [nextInt(50) - 25, nextInt(50) - 25, ...Array.from({ length: nextInt(3) }, () => nextInt(9))] : [1],
  unique: chance(80) ? new Set(Array.from({ length: 1 + nextInt(7) }, () => nextInt(25))) : new Set(),
  inventory: new Map(Array.from({ length: 1 + nextInt(4) }, () => [chance(90) ? word() : "x", nextInt(40) - (chance(10) ? 50 : 0)])),
  tagged: { id: n, label: chance(90) ? word() : "", weight: chance(70) ? nextInt(10) : "heavy" },
  slug: chance(80) ? `${word()}-${word()}-${nextInt(99)}` : `${word()} ${word()}`,
});

// ---- Result folding ---------------------------------------------------------

class Tally {
  accepted = 0;
  rejected = 0;
  codes = new Map();

  record(result) {
    if (result.success) {
      this.accepted++;
      mixText(JSON.stringify(result.data, (key, value) => (value instanceof Set ? [...value] : value instanceof Map ? [...value] : value)));
      return;
    }
    this.rejected++;
    for (const { code, path, message } of result.error.issues) {
      this.codes.set(code, (this.codes.get(code) ?? 0) + 1);
      mixText(`${code}@${path.join(".")}:${message}`);
    }
    mix(result.error.issues.length);
    mix(result.error.format()._errors?.length ?? 0);
  }

  fold() {
    mix(this.accepted);
    mix(this.rejected);
    for (const [code, count] of [...this.codes].sort(([a], [b]) => (a < b ? -1 : 1))) {
      mixText(code);
      mix(count);
    }
  }
}

const schemas = [
  ["user", User, makeUser],
  ["order", Order, makeOrder],
  ["signup", Signup, makeSignup],
  ["event", Event, () => makeEvent()],
];

for (let round = 0; round < ROUNDS; round++) {
  const tally = new Tally();
  for (let n = 0; n < RECORDS; n++) {
    for (const [, schema, make] of schemas) tally.record(schema.safeParse(make(n)));
    const misc = makeMisc(n);
    tally.record(Range.safeParse(misc.range));
    tally.record(Csv.safeParse(misc.csv));
    tally.record(Config.safeParse(misc.config));
    tally.record(Point.safeParse(misc.point));
    tally.record(Unique.safeParse(misc.unique));
    tally.record(Inventory.safeParse(misc.inventory));
    tally.record(Tagged.safeParse(misc.tagged));
    tally.record(Slug.safeParse(misc.slug));
  }
  // A whole-collection schema, validated in one parse, and a thrown ZodError.
  const batch = z.array(User).min(1);
  tally.record(batch.safeParse(Array.from({ length: 40 }, (_, n) => makeUser(n))));
  try {
    User.parse(makeUser(round));
    mix(1);
  } catch (error) {
    mix(error instanceof z.ZodError ? error.issues.length : -1);
    mixText(error.message.length > 0 ? error.issues[0].code : "");
  }
  tally.fold();
  mix(round);
}

print("CHECKSUM " + (hash >>> 0).toString(16));
