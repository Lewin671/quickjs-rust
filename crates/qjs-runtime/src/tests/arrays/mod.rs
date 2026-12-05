mod builtins;
mod constructor;
mod flat_map;
mod flatten;
mod indexing;
mod iteration;
mod mutation;
mod search;
mod sequence;
mod sort;
mod splice;

#[test]
fn array_index_keys_accept_only_canonical_decimal_forms() {
    use crate::{Value, eval};
    // An array index property key is the canonical decimal form of its value.
    // Non-canonical spellings are ordinary string properties, so they must not
    // participate in indexed storage or in `length`.
    assert_eq!(
        eval("var a = []; a['0'] = 1; a.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("var a = []; a['00'] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a['01'] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a[' 1'] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a['1 '] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a['+1'] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a['-1'] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a['1.0'] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a['1e1'] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a[''] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a['4294967294'] = 1; a.length;"),
        Ok(Value::number(4294967295.0))
    );
    assert_eq!(
        eval("var a = []; a['4294967295'] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("var a = []; a['9999999999999'] = 1; a.length;"),
        Ok(Value::number(0.0))
    );
    // The non-canonical spellings are still readable as ordinary properties.
    assert_eq!(
        eval("var a = []; a['01'] = 7; a['01'] + ':' + Object.keys(a).join(',');"),
        Ok(Value::string("7:01".to_owned().into()))
    );
    // Typed arrays use the same canonical-form rule for integer indices.
    // `'00'` is not a canonical numeric index string, so on a typed array it
    // is an ordinary property rather than an integer-indexed element.
    assert_eq!(
        eval("var t = new Int32Array(2); t['0'] = 5; t['00'] = 9; t[0] + ':' + t['00'];"),
        Ok(Value::string("5:9".to_owned().into()))
    );
}

#[test]
fn large_array_and_object_literals_do_not_overflow_u16_registers() {
    use crate::{Value, eval};

    let const_elems = (0..70_000)
        .map(|i| (i % 256).to_string())
        .collect::<Vec<_>>()
        .join(",");
    let script = format!(
        "function make() {{ return [{const_elems}]; }} \
         var a = make(); a[0] = 999; var b = make(); \
         a.length + ':' + a[0] + ':' + b[0] + ':' + b[69999];"
    );
    assert_eq!(
        eval(&script),
        Ok(Value::string(
            format!("70000:999:0:{}", 69_999 % 256).into()
        ))
    );

    let mut dyn_elems = Vec::with_capacity(70_000);
    dyn_elems.push("x".to_owned());
    dyn_elems.push(String::new());
    dyn_elems.push("...[10, 20]".to_owned());
    for i in 0..69_996 {
        dyn_elems.push((i % 97).to_string());
    }
    let dyn_script = format!(
        "var x = 7; var arr = [{}]; \
         arr.length + ':' + arr[0] + ':' + (1 in arr) + ':' + arr[2] + ':' + arr[3] + ':' + arr[69999];",
        dyn_elems.join(",")
    );
    assert_eq!(
        eval(&dyn_script),
        Ok(Value::string(
            format!("70000:7:false:10:20:{}", 69_995 % 97).into()
        ))
    );

    let obj_props = (0..1_500)
        .map(|i| format!("k{i}:{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let obj_script = format!("var o = {{{obj_props}}}; o.k0 + ':' + o.k1499;");
    assert_eq!(
        eval(&obj_script),
        Ok(Value::string("0:1499".to_owned().into()))
    );

    let args = vec!["1"; 33_000].join(",");
    assert!(eval(&format!("function f() {{}} f({args});")).is_err());
}
