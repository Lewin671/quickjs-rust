pub(super) const ASCII_WS: u8 = 1 << 0;
pub(super) const ASCII_ID_START: u8 = 1 << 1;
pub(super) const ASCII_ID_CONT: u8 = 1 << 2;

pub(super) const ASCII_CLASS: [u8; 256] = {
    let mut table = [0_u8; 256];
    table[b' ' as usize] = ASCII_WS;
    table[b'\t' as usize] = ASCII_WS;
    table[b'\n' as usize] = ASCII_WS;
    table[b'\r' as usize] = ASCII_WS;
    table[0x0b] = ASCII_WS;
    table[0x0c] = ASCII_WS;
    table[b'_' as usize] = ASCII_ID_START | ASCII_ID_CONT;
    table[b'$' as usize] = ASCII_ID_START | ASCII_ID_CONT;
    let mut b = b'a';
    while b <= b'z' {
        table[b as usize] = ASCII_ID_START | ASCII_ID_CONT;
        b += 1;
    }
    let mut b = b'A';
    while b <= b'Z' {
        table[b as usize] = ASCII_ID_START | ASCII_ID_CONT;
        b += 1;
    }
    let mut b = b'0';
    while b <= b'9' {
        table[b as usize] = ASCII_ID_CONT;
        b += 1;
    }
    table
};

#[inline(always)]
pub(super) fn is_ascii_ws(byte: u8) -> bool {
    (ASCII_CLASS[byte as usize] & ASCII_WS) != 0
}

#[inline(always)]
pub(super) fn is_ascii_id_start(byte: u8) -> bool {
    (ASCII_CLASS[byte as usize] & ASCII_ID_START) != 0
}

#[inline(always)]
pub(super) fn is_ascii_id_cont(byte: u8) -> bool {
    (ASCII_CLASS[byte as usize] & ASCII_ID_CONT) != 0
}

/// Reports whether `ch` may begin an `IdentifierName`.
///
/// The ASCII fast path (`_`, `$`, letters) covers the common case. Non-ASCII
/// characters use the Unicode 17.0.0 `ID_Start` table shared with RegExp
/// group-name validation.
pub(super) fn is_identifier_start(ch: char) -> bool {
    if ch.is_ascii() {
        return is_ascii_id_start(ch as u8);
    }
    qjs_unicode::is_id_start(ch as u32)
}

/// Reports whether `ch` may continue an `IdentifierName`.
///
/// The ASCII fast path covers the common case. Non-ASCII characters use the
/// Unicode 17.0.0 `ID_Continue` table plus the ECMAScript ZWNJ/ZWJ additions.
pub(super) fn is_identifier_continue(ch: char) -> bool {
    if ch.is_ascii() {
        return is_ascii_id_cont(ch as u8);
    }
    qjs_unicode::is_id_continue(ch as u32) || matches!(ch, '\u{200C}' | '\u{200D}')
}

pub(super) fn is_js_whitespace_or_line_terminator(ch: char) -> bool {
    matches!(
        ch,
        // WhiteSpace
        '\u{0009}'  // TAB
            | '\u{000B}'  // VT
            | '\u{000C}'  // FF
            | '\u{0020}'  // SPACE
            | '\u{00A0}'  // NBSP
            | '\u{FEFF}'  // ZWNBSP (BOM)
            | '\u{1680}'  // OGHAM SPACE MARK
            | '\u{2000}'  // EN QUAD
            | '\u{2001}'  // EM QUAD
            | '\u{2002}'  // EN SPACE
            | '\u{2003}'  // EM SPACE
            | '\u{2004}'  // THREE-PER-EM SPACE
            | '\u{2005}'  // FOUR-PER-EM SPACE
            | '\u{2006}'  // SIX-PER-EM SPACE
            | '\u{2007}'  // FIGURE SPACE
            | '\u{2008}'  // PUNCTUATION SPACE
            | '\u{2009}'  // THIN SPACE
            | '\u{200A}'  // HAIR SPACE
            | '\u{202F}'  // NARROW NO-BREAK SPACE
            | '\u{205F}'  // MEDIUM MATHEMATICAL SPACE
            | '\u{3000}'  // IDEOGRAPHIC SPACE
            // LineTerminator
            | '\u{000A}'  // LF
            | '\u{000D}'  // CR
            | '\u{2028}'  // LS
            | '\u{2029}' // PS
    )
}
