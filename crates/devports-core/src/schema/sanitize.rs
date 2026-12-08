//! Text from local processes is data, not instructions: strip anything a terminal or a model
//! could read as control input (spec 7.1, 7.4).

const MAX_CHARS: usize = 512;

/// Strips C0/C1 controls and ANSI escape sequences, turns line breaks and tabs into single
/// spaces, trims, and caps the length at 512 characters.
pub fn text(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(MAX_CHARS * 4));
    let mut chars = s.chars().peekable();
    let mut pending_space = false;
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => skip_escape(&mut chars),
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' | '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => skip_osc(&mut chars),
            // Bidi controls, zero-width and other invisible format characters.
            '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
            | '\u{2060}'..='\u{2064}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{ad}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{e0000}'..='\u{e007f}'
            | '\u{e0100}'..='\u{e01ef}' => {}
            '\n' | '\r' | '\t' | ' ' | '\u{2028}' | '\u{2029}' => pending_space = !out.is_empty(),
            c if c.is_control() => {}
            c => {
                if pending_space {
                    out.push(' ');
                    pending_space = false;
                }
                out.push(c);
            }
        }
        if out.chars().count() >= MAX_CHARS {
            break;
        }
    }
    out.chars().take(MAX_CHARS).collect()
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn skip_escape(it: &mut Chars) {
    match it.peek() {
        Some('[') => {
            it.next();
            skip_csi(it);
        }
        Some(']') => {
            it.next();
            skip_osc(it);
        }
        // DCS, SOS, PM and APC strings run to the string terminator.
        Some('P' | 'X' | '^' | '_') => {
            it.next();
            skip_osc(it);
        }
        // Two-character escape such as ESC c.
        Some(_) => {
            it.next();
        }
        None => {}
    }
}

/// Parameter and intermediate bytes, then one final byte in 0x40..=0x7e.
fn skip_csi(it: &mut Chars) {
    for c in it.by_ref() {
        if ('\u{40}'..='\u{7e}').contains(&c) {
            break;
        }
    }
}

/// Until BEL or the string terminator (ESC \ or U+009C).
fn skip_osc(it: &mut Chars) {
    while let Some(c) = it.next() {
        match c {
            '\x07' | '\u{9c}' => break,
            '\x1b' => {
                if it.peek() == Some(&'\\') {
                    it.next();
                }
                break;
            }
            _ => {}
        }
    }
}
