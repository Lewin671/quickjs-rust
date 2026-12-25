use crate::{Value, eval};

#[test]
fn uint8_array_from_base64_decodes_with_options() {
    assert_eq!(
        eval(
            "let a = Uint8Array.fromBase64('Zm9vYmFy'); \
             (Object.getPrototypeOf(a) === Uint8Array.prototype) + ':' + \
             a.length + ':' + a.buffer.byteLength + ':' + a.join(',');"
        ),
        Ok(Value::string(
            "true:6:6:102,111,111,98,97,114".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "let a = Uint8Array.fromBase64('x-_y', { alphabet: 'base64url' }); \
             a.join(',');"
        ),
        Ok(Value::string("199,239,242".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let loose = Uint8Array.fromBase64('ZXhhZg'); \
             let stop = Uint8Array.fromBase64('ZXhhZg', { lastChunkHandling: 'stop-before-partial' }); \
             loose.join(',') + '|' + stop.join(',');"
        ),
        Ok(Value::string("101,120,97,102|101,120,97".to_owned().into()))
    );
}

#[test]
fn uint8_array_from_base64_surface_and_errors() {
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Uint8Array, 'fromBase64'); \
             d.writable + ':' + d.enumerable + ':' + d.configurable + ':' \
             + Uint8Array.fromBase64.name + ':' + Uint8Array.fromBase64.length;"
        ),
        Ok(Value::string(
            "true:false:true:fromBase64:1".to_owned().into()
        ))
    );
    assert!(eval("new Uint8Array.fromBase64('');").is_err());
    assert_eq!(
        eval(
            "class Subclass extends Uint8Array { constructor() { throw 'bad'; } }; \
             Object.getPrototypeOf(Subclass.fromBase64('Zg==')) === Uint8Array.prototype;"
        ),
        Ok(Value::boolean(true))
    );
    assert!(eval("Uint8Array.fromBase64({ toString() { throw 'no'; } });").is_err());
    assert!(eval("Uint8Array.fromBase64('AA==', { alphabet: Object('base64') });").is_err());
    assert!(
        eval("Uint8Array.fromBase64('AA==', { lastChunkHandling: Object('strict') });").is_err()
    );
    assert!(eval("Uint8Array.fromBase64('x-_y');").is_err());
    assert_eq!(
        eval(
            "Uint8Array.fromBase64('AA=', { lastChunkHandling: 'stop-before-partial' }).length + ':' + \
             Uint8Array.fromBase64('ABCDAA=', { lastChunkHandling: 'stop-before-partial' }).join(',');"
        ),
        Ok(Value::string("0:0,16,131".to_owned().into()))
    );
    assert!(
        eval("Uint8Array.fromBase64('AAAA=', { lastChunkHandling: 'stop-before-partial' });")
            .is_err()
    );
}

#[test]
fn uint8_array_set_from_base64_decodes_with_options() {
    assert_eq!(
        eval(
            "let a = new Uint8Array([255,255,255,255,255,255]); \
             let r = a.setFromBase64('Zm9vYmE='); \
             r.read + ':' + r.written + ':' + a.join(',');"
        ),
        Ok(Value::string("8:5:102,111,111,98,97,255".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let a = new Uint8Array([255,255,255,255]); \
             let r = a.setFromBase64('x-_y', { alphabet: 'base64url' }); \
             r.read + ':' + r.written + ':' + a.join(',');"
        ),
        Ok(Value::string("4:3:199,239,242,255".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let a = new Uint8Array([255,255,255,255,255,255]); \
             let loose = a.setFromBase64('ZXhhZg'); \
             let b = new Uint8Array([255,255,255,255,255,255]); \
             let stop = b.setFromBase64('ZXhhZg', { lastChunkHandling: 'stop-before-partial' }); \
             loose.read + ':' + loose.written + ':' + a.join(',') + '|' + \
             stop.read + ':' + stop.written + ':' + b.join(',');"
        ),
        Ok(Value::string(
            "6:4:101,120,97,102,255,255|4:3:101,120,97,255,255,255"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn uint8_array_set_from_base64_surface_and_errors() {
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Uint8Array.prototype, 'setFromBase64'); \
             d.writable + ':' + d.enumerable + ':' + d.configurable + ':' \
             + Uint8Array.prototype.setFromBase64.name + ':' \
             + Uint8Array.prototype.setFromBase64.length;"
        ),
        Ok(Value::string(
            "true:false:true:setFromBase64:1".to_owned().into()
        ))
    );
    assert!(eval("new Uint8Array.prototype.setFromBase64('');").is_err());
    assert!(eval("Uint8Array.prototype.setFromBase64.call(new Int8Array(1), 'AA==');").is_err());
    assert!(eval("new Uint8Array(1).setFromBase64({ toString() { throw 'no'; } });").is_err());
    assert!(
        eval("new Uint8Array(1).setFromBase64('AA==', { alphabet: Object('base64') });").is_err()
    );
    assert!(
        eval("new Uint8Array(1).setFromBase64('AA==', { lastChunkHandling: Object('strict') });")
            .is_err()
    );
    assert!(eval("new Uint8Array(1).setFromBase64('A');").is_err());
    assert!(
        eval("new Uint8Array(1).setFromBase64('AA=', { lastChunkHandling: 'loose' });").is_err()
    );
}

#[test]
fn uint8_array_set_from_base64_target_size_and_error_writes() {
    assert_eq!(
        eval(
            "let a = new Uint8Array([255,255,255,255,255]); \
             let r = a.setFromBase64('Zm9vYmFy'); \
             r.read + ':' + r.written + ':' + a.join(',');"
        ),
        Ok(Value::string("4:3:102,111,111,255,255".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let a = new Uint8Array([255,255,255,255,255]); \
             try { a.setFromBase64('MjYyZm.9v'); } catch (e) { (e instanceof SyntaxError) + ':' + a.join(','); }"
        ),
        Ok(Value::string("true:50,54,50,255,255".to_owned().into()))
    );
    assert_eq!(
        crate::eval_test262(
            "let a = new Uint8Array([255,255,255]); \
             let r = a.setFromBase64('aaaa#', { lastChunkHandling: 'strict' }); \
             r.read + ':' + r.written + ':' + a.join(',');"
        ),
        Ok(Value::string("4:3:105,166,154".to_owned().into()))
    );
}

#[test]
fn uint8_array_set_from_base64_validation_order() {
    assert_eq!(
        eval(
            "let a = new Uint8Array(new ArrayBuffer(4).transferToImmutable()); \
             let calls = 0; \
             let options = { get alphabet() { calls++; return 'base64'; } }; \
             try { a.setFromBase64('AA==', options); } catch (e) { (e instanceof TypeError) + ':' + calls + ':' + a[0]; }"
        ),
        Ok(Value::string("true:0:0".to_owned().into()))
    );
    assert_eq!(
        crate::eval_test262(
            "let a = new Uint8Array([255,255,255]); \
             let calls = 0; \
             let options = {}; \
             Object.defineProperty(options, 'alphabet', { get() { calls++; __quickjsRustDetachArrayBuffer(a.buffer); return 'base64'; } }); \
             try { a.setFromBase64('Zg==', options); } catch (e) { (e instanceof TypeError) + ':' + calls; }"
        ),
        Ok(Value::string("true:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let optionCalls = 0; \
             let options = { get alphabet() { optionCalls++; throw 'no'; } }; \
             let arg = { toString() { throw 'no'; } }; \
             try { new Uint8Array(1).setFromBase64(arg, options); } catch (e) { (e instanceof TypeError) + ':' + optionCalls; }"
        ),
        Ok(Value::string("true:0".to_owned().into()))
    );
}
