(() => {
  const out = [];
  const run = (src) => (0, eval)(src);
  const catchName = (src) => {
    try {
      run(src);
      return 'ok';
    } catch (e) {
      return e.name;
    }
  };

  for (const outer of ['', 'let x = 100;', 'const x = 100;', 'var x = 100;']) {
    const tail = outer ? 'x' : 'typeof x';
    out.push(run(`${outer} var a=[],f=[]; for (let x=0; x<2; x++) { a.push(x); f.push(()=>x); } a.join(',')+':'+f.map(g=>g()).join(',')+':'+${tail}`));
    out.push(run(`${outer} var a=[],f=[]; for (const x=5; a.length<1; ) { a.push(x); f.push(()=>x); } a.join(',')+':'+f.map(g=>g()).join(',')+':'+${tail}`));
    out.push(run(`${outer} var a=[],f=[]; for (const x of [10,20]) { a.push(x); f.push(()=>x); } a.join(',')+':'+f.map(g=>g()).join(',')+':'+${tail}`));
    out.push(run(`${outer} var a=[],f=[]; for (let x in {p:1,q:2}) { a.push(x); f.push(()=>x); } a.join(',')+':'+f.map(g=>g()).join(',')+':'+${tail}`));
    out.push(run(`${outer} var a=[],f=[]; switch (1) { case 1: let x=7; a.push(x); f.push(()=>x); break; } a.join(',')+':'+f.map(g=>g()).join(',')+':'+${tail}`));
    out.push(run(`${outer} var a=[],f=[]; switch (1) { case 1: const x=8; a.push(x); f.push(()=>x); break; } a.join(',')+':'+f.map(g=>g()).join(',')+':'+${tail}`));
    delete globalThis.x;
  }

  out.push(run('{ function sib1() { return 1; } } for (let sib1 = 0; sib1 < 1; sib1++) {} sib1();'));
  out.push(run('{ function sib2() { return 2; } } for (const sib2 of [1]) {} sib2();'));
  out.push(run('{ function sib3() { return 3; } } for (let sib3 in { a: 1 }) {} sib3();'));
  out.push(run('{ function sib4() { return 4; } } switch (1) { case 1: let sib4 = 9; break; } sib4();'));
  out.push(run('for (let enc1 = 0; enc1 < 1; enc1++) { { function enc1() { return 1; } } } typeof enc1;'));
  out.push(run('for (const enc2 of [1]) { { function enc2() { return 2; } } } typeof enc2;'));
  out.push(run('for (let enc3 in { a: 1 }) { { function enc3() { return 3; } } } typeof enc3;'));
  out.push(run('switch (1) { case 1: let enc4 = 9; { function enc4() { return 4; } } break; } typeof enc4;'));

  for (const bad of [
    'let dupA = 1; let dupA = 2;',
    'var dupB = 1; let dupB = 2;',
    'let dupC = 1; var dupC = 2;',
    'for (let dupD = 0, dupD = 1; false; ) {}',
    'for (let dupE = 0; false; ) { var dupE = 1; }',
    'for (let dupF of [1]) { var dupF = 2; }',
    'switch (1) { case 1: let dupG = 1; case 2: let dupG = 2; }',
    'switch (1) { case 1: let dupH = 1; case 2: var dupH = 2; }',
  ]) {
    out.push(catchName(bad));
  }

  return out.join('|');
})()
