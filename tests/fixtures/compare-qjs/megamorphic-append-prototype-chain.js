(() => {
    const N = 24;
    const shapes = (proto, tag) => {
        const list = [];
        for (let i = 0; i < N; i++) { const o = Object.create(proto); o[tag + i] = i; list.push(o); }
        return list;
    };
    const sibling = (proto, tag, i) => { const o = Object.create(proto); o[tag + i] = i; return o; };
    const sum = (list, f) => list.reduce((acc, o) => acc + String(f(o)) + ',', '');
    const out = [];
    {
        const proto = { a: 5 };
        const readA = o => o.a;
        const writeA = (o, v) => { o.a = v; };
        const before = shapes(proto, 'pa');
        before.forEach(readA);
        for (let i = 0; i < N; i++) writeA(sibling(proto, 'pa', i), 1);
        out.push('shadow:' + sum(before, readA));
    }
    {
        let hits = 0;
        const proto = {};
        Object.defineProperty(proto, 'b', { set(v) { hits += v; }, get() { return 'g'; }, configurable: true });
        const writeB = (o, v) => { o.b = v; };
        const readB = o => o.b;
        const list = shapes(proto, 'sb');
        for (const o of list) writeB(o, 1);
        for (const o of list) writeB(o, 1);
        out.push('setter:' + hits + ':' + list.filter(o => Object.hasOwn(o, 'b')).length + ':' + readB(list[3]));
    }
    {
        const proto = {};
        Object.defineProperty(proto, 'c', { value: 'ro', writable: false, configurable: true });
        const writeC = (o, v) => { o.c = v; };
        const readC = o => o.c;
        const list = shapes(proto, 'rc');
        for (const o of list) writeC(o, 1);
        for (const o of list) writeC(o, 1);
        out.push('readonly:' + list.filter(o => Object.hasOwn(o, 'c')).length + ':' + readC(list[5]));
    }
    {
        const proto = {};
        const writeD = (o, v) => { o.d = v; };
        const readD = o => o.d;
        const before = shapes(proto, 'ld');
        before.forEach(readD);
        for (let r = 0; r < 2; r++) for (let i = 0; i < N; i++) writeD(sibling(proto, 'ld', i), 2);
        proto.d = 'late';
        const appended = [];
        for (let i = 0; i < N; i++) { const o = sibling(proto, 'ld', i); writeD(o, 3); appended.push(o); }
        out.push('late-data:' + sum(before.slice(0, 4), readD) + appended.filter(o => Object.hasOwn(o, 'd') && o.d === 3).length);
    }
    {
        let hits = 0;
        const proto = {};
        const writeE = (o, v) => { o.e = v; };
        const readE = o => o.e;
        const before = shapes(proto, 'le');
        before.forEach(readE);
        for (let r = 0; r < 2; r++) for (let i = 0; i < N; i++) writeE(sibling(proto, 'le', i), 2);
        Object.defineProperty(proto, 'e', { set(v) { hits += v; }, get() { return 'ge'; }, configurable: true });
        const fresh = [];
        for (let i = 0; i < N; i++) { const o = sibling(proto, 'le', i); writeE(o, 1); fresh.push(o); }
        out.push('late-setter:' + hits + ':' + fresh.filter(o => Object.hasOwn(o, 'e')).length + ':' + readE(before[2]));
    }
    {
        const proto = {};
        const writeF = (o, v) => { o.f = v; };
        const readF = o => o.f;
        const before = shapes(proto, 'lf');
        before.forEach(readF);
        for (let r = 0; r < 2; r++) for (let i = 0; i < N; i++) writeF(sibling(proto, 'lf', i), 2);
        Object.defineProperty(proto, 'f', { value: 'frozen', writable: false, configurable: true });
        const fresh = [];
        for (let i = 0; i < N; i++) { const o = sibling(proto, 'lf', i); writeF(o, 1); fresh.push(o); }
        out.push('late-readonly:' + fresh.filter(o => Object.hasOwn(o, 'f')).length + ':' + readF(before[1]));
    }
    {
        let hits = 0;
        const upper = {};
        const proto = Object.create(upper);
        const writeG = (o, v) => { o.g = v; };
        const readG = o => o.g;
        const before = shapes(proto, 'sp');
        before.forEach(readG);
        for (let r = 0; r < 2; r++) for (let i = 0; i < N; i++) writeG(sibling(proto, 'sp', i), 2);
        const replacement = { get g() { return 'swapped'; }, set g(v) { hits += v; } };
        Object.setPrototypeOf(proto, replacement);
        const fresh = [];
        for (let i = 0; i < N; i++) { const o = sibling(proto, 'sp', i); writeG(o, 1); fresh.push(o); }
        out.push('setproto:' + hits + ':' + fresh.filter(o => Object.hasOwn(o, 'g')).length + ':' + readG(before[0]));
    }
    {
        const proto = { tmp: 1, keep: 2 };
        delete proto.tmp;
        const writeH = (o, v) => { o.h = v; };
        const readH = o => o.h;
        const before = shapes(proto, 'dp');
        before.forEach(readH);
        for (let r = 0; r < 2; r++) for (let i = 0; i < N; i++) writeH(sibling(proto, 'dp', i), 2);
        proto.h = 'dict';
        out.push('dictionary-proto:' + sum(before.slice(0, 3), readH));
    }
    {
        let hits = 0;
        const proto = {};
        const writeI = (o, v) => { o.i = v; };
        for (let r = 0; r < 2; r++) for (let i = 0; i < N; i++) writeI(sibling(proto, 'rp', i), 2);
        const other = { set i(v) { hits += v; } };
        const moved = [];
        for (let i = 0; i < N; i++) { const o = sibling(proto, 'rp', i); Object.setPrototypeOf(o, other); writeI(o, 1); moved.push(o); }
        out.push('receiver-setproto:' + hits + ':' + moved.filter(o => Object.hasOwn(o, 'i')).length);
    }
    return out.join('|');
})()
