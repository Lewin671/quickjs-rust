// Held-out driver: mobx (MIT) runs observable stores with computed values, actions and
// reactions. Deterministic: every step is a pure function of an integer PRNG, reactions
// run synchronously (no scheduler delay, timers or promises), and only integers and
// strings derived from the library's own results enter the checksum. Written in
// post-ES2015 style: top-level const/let, classes with fields and getters, destructuring,
// spread, template literals, Map/Set, for-of. One line of output.
const {
  observable, computed, action, autorun, reaction, when, runInAction, makeAutoObservable,
  toJS, observe, intercept, comparer, untracked,
} = mobx;

const ROUNDS = 6;
const STEPS = 600;
const GRID = 9;

let hash = 0;
const mix = (value) => {
  hash = (Math.imul(hash, 31) + (value | 0)) | 0;
};
const mixText = (text) => {
  mix(text.length);
  for (let i = 0; i < text.length; i += 2) mix(text.charCodeAt(i));
};

let seed = 20261223;
const nextInt = (bound) => {
  seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
  return (seed >>> 8) % bound;
};
const pick = (items) => items[nextInt(items.length)];

const WORDS = ["write", "review", "deploy", "plan", "test", "refactor", "document", "triage"];
const TAGS = ["urgent", "backend", "ui", "infra", "docs"];

class Todo {
  id;
  title;
  done = false;
  priority;
  tags = [];

  constructor(id, title, priority, tags) {
    this.id = id;
    this.title = title;
    this.priority = priority;
    this.tags = tags;
    makeAutoObservable(this, { id: false });
  }

  get label() {
    return `${this.done ? "x" : "-"} ${this.title} (${this.priority})`;
  }

  toggle() {
    this.done = !this.done;
  }

  retag(tag) {
    this.tags.includes(tag) ? this.tags.remove(tag) : this.tags.push(tag);
  }
}

class TodoStore {
  todos = [];
  filter = "all";
  query = "";
  nextId = 1;

  constructor() {
    makeAutoObservable(this, { nextId: false }, { autoBind: true });
  }

  get open() {
    return this.todos.filter((todo) => !todo.done);
  }

  get visible() {
    const needle = this.query.toLowerCase();
    return this.todos.filter(
      (todo) =>
        (this.filter === "all" || (this.filter === "open") === !todo.done) &&
        (needle === "" || todo.title.includes(needle)),
    );
  }

  get byPriority() {
    const groups = new Map();
    for (const todo of this.todos) {
      const group = groups.get(todo.priority) ?? { open: 0, done: 0 };
      todo.done ? group.done++ : group.open++;
      groups.set(todo.priority, group);
    }
    return groups;
  }

  get stats() {
    const tags = {};
    for (const { tags: list } of this.todos) for (const tag of list) tags[tag] = (tags[tag] ?? 0) + 1;
    return { total: this.todos.length, open: this.open.length, visible: this.visible.length, tags };
  }

  add(title, priority, tags) {
    this.todos.push(new Todo(this.nextId++, title, priority, tags));
  }

  toggle(index) {
    this.todos[index % this.todos.length]?.toggle();
  }

  completeWhere(priority) {
    for (const todo of this.todos) if (todo.priority === priority) todo.done = true;
  }

  clearDone() {
    this.todos = this.todos.filter((todo) => !todo.done);
  }

  setFilter(filter) {
    this.filter = filter;
  }

  setQuery(query) {
    this.query = query;
  }
}

class Ledger {
  balances = observable.map({}, { deep: false });
  history = observable.array([], { deep: false });

  constructor(accounts) {
    for (const name of accounts) this.balances.set(name, 100);
    makeAutoObservable(this, { balances: false, history: false });
  }

  get total() {
    let sum = 0;
    for (const value of this.balances.values()) sum += value;
    return sum;
  }

  get overdrawn() {
    return [...this.balances].filter(([, value]) => value < 0).map(([name]) => name);
  }

  transfer(from, to, amount) {
    this.balances.set(from, this.balances.get(from) - amount);
    this.balances.set(to, this.balances.get(to) + amount);
    this.history.push(`${from}>${to}:${amount}`);
  }

  deposit(name, amount) {
    this.balances.set(name, this.balances.get(name) + amount);
  }
}

// A small spreadsheet: every cell is a computed over the cells above and to its left.
class Sheet {
  inputs = observable.array([], { deep: false });
  cells = [];

  constructor() {
    for (let i = 0; i < GRID; i++) this.inputs.push(observable.box(i + 1));
    for (let row = 0; row < GRID; row++) {
      const line = [];
      for (let col = 0; col < GRID; col++) {
        const up = row > 0 ? this.cells[row - 1][col] : this.inputs[col];
        const left = col > 0 ? line[col - 1] : this.inputs[(col + row) % GRID];
        line.push(computed(() => (up.get() * 3 + left.get() * 5 + row + col) % 1009));
      }
      this.cells.push(line);
    }
  }

  get corner() {
    return this.cells[GRID - 1][GRID - 1].get();
  }

  set(index, value) {
    this.inputs[index].set(value);
  }
}

const run = (round) => {
  const store = new TodoStore();
  const ledger = new Ledger(["ann", "bob", "cy", "dee"]);
  const sheet = new Sheet();
  const setSheet = action((index, value) => sheet.set(index, value));
  const disposers = [];

  // Reactions: an autorun over derived stats, a reaction with a data function and
  // comparer, a one-shot when, a deep array observer and an interceptor.
  disposers.push(autorun(() => {
    const { total, open, visible, tags } = store.stats;
    mix(total * 7 + open * 3 + visible);
    for (const [name, count] of Object.entries(tags)) mix(name.length * count);
  }));
  disposers.push(reaction(
    () => store.byPriority.get(1)?.open ?? 0,
    (open, previous) => mix(open - previous + 11),
    { equals: comparer.default },
  ));
  disposers.push(reaction(
    () => store.visible.map((todo) => todo.id),
    (ids) => mix(ids.length),
    { equals: comparer.structural },
  ));
  disposers.push(when(() => store.todos.length >= 60, () => mix(600 + round)));
  disposers.push(observe(store.todos, (change) => {
    mix(change.type === "splice" ? change.addedCount * 5 + change.removedCount : 17);
  }));
  disposers.push(autorun(() => mix(sheet.corner)));
  disposers.push(autorun(() => mixText(ledger.overdrawn.join(","))));
  // Overdrafts are repaired from a reaction, so one action triggers another.
  disposers.push(reaction(
    () => ledger.overdrawn.length,
    () => {
      for (const name of untracked(() => ledger.overdrawn)) ledger.deposit(name, 150);
    },
  ));
  disposers.push(intercept(ledger.balances, (change) => {
    if (change.type === "update" && change.newValue > 5000) change.newValue = 5000;
    return change;
  }));

  const names = [...ledger.balances.keys()];
  for (let step = 0; step < STEPS; step++) {
    switch (nextInt(12)) {
      case 0:
      case 1:
      case 2:
        store.add(`${pick(WORDS)} ${step}`, 1 + nextInt(3), Array.from({ length: nextInt(3) }, () => pick(TAGS)));
        break;
      case 3:
      case 4:
        if (store.todos.length > 0) store.toggle(nextInt(1000));
        break;
      case 5:
        store.setFilter(pick(["all", "open", "done"]));
        break;
      case 6:
        store.setQuery(nextInt(3) === 0 ? "" : pick(WORDS).slice(0, 3));
        break;
      case 7:
        if (store.todos.length > 0) runInAction(() => pick(store.todos).retag(pick(TAGS)));
        break;
      case 8:
        if (store.todos.length > 40) store.clearDone();
        else store.completeWhere(1 + nextInt(3));
        break;
      case 9:
      case 10:
        ledger.transfer(pick(names), pick(names), 20 + nextInt(120));
        break;
      default:
        setSheet(nextInt(GRID), nextInt(500));
        break;
    }
    if (step % 100 === 99) {
      // A batched burst: reactions see only the final state of the action.
      runInAction(() => {
        for (let i = 0; i < 5; i++) store.add(`batch ${step} ${i}`, 2, []);
        for (let i = 0; i < GRID; i++) sheet.inputs[i].set((step + i * 7) % 311);
      });
      mixText(JSON.stringify(toJS({ stats: store.stats, total: ledger.total, balances: Object.fromEntries(ledger.balances) })));
      mixText(store.visible.slice(0, 5).map((todo) => todo.label).join("|"));
    }
  }
  mix(ledger.history.length);
  mixText(ledger.history.slice(-3).join(";"));
  mix(computed(() => store.open.length + sheet.corner).get());
  for (const dispose of disposers) dispose();
  // After disposal the store is plain again: further changes trigger no reaction.
  store.add("after", 1, []);
  mix(store.todos.length);
};

for (let round = 0; round < ROUNDS; round++) {
  run(round);
  mix(round);
}

print("CHECKSUM " + (hash >>> 0).toString(16));
