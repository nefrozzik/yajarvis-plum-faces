// Seven segments, bits A through G. Mirror vertical strokes toward the centre.
fn glyph(c: char, left: bool) -> Result<u8, String> {
    Ok(match c {
        '0' | 'O' | 'О' | '○' => 63,
        'o' | 'о' => 92,
        '°' | '*' | '•' => 99,
        '^' | '∩' | '⌢' => 35,
        'u' | 'U' | '∪' | 'v' | 'V' | '‿' | '⌣' | 'w' | 'W' | 'ω' | 'ш' | 'Ш' => 28,
        '-' | '−' | '–' | '—' => 64,
        '_' | '.' => 8,
        '=' => 72,
        '~' => 65,
        'T' | 'Т' | 't' | 'т' => {
            if left {
                7
            } else {
                49
            }
        }
        '|' | 'I' | '!' => {
            if left {
                6
            } else {
                48
            }
        }
        '[' | '(' | '<' => 57,
        ']' | ')' | '>' => 15,
        'x' | 'X' | 'х' | 'Х' | 'H' | 'Н' => 118,
        'P' | 'Р' => 115,
        'C' | 'С' => 57,
        '1' => 6,
        '2' => 91,
        '3' => 79,
        '4' => 102,
        '5' => 109,
        '6' => 125,
        '7' => 7,
        '8' => 127,
        '9' => 111,
        _ => {
            return Err(format!(
                "Знак «{c}» не поддерживается. Попробуйте ^_^, O_o или -__-."
            ));
        }
    })
}
pub fn parse(input: &str) -> Result<[u8; 4], String> {
    let mut digits = [0; 4];
    for (i, ch) in input.chars().enumerate() {
        if i >= 4 {
            return Err("На дисплее четыре места. Учитывайте пробелы.".into());
        }
        if !ch.is_whitespace() && ch != '·' {
            digits[i] = glyph(ch, i < 2)?;
        }
    }
    if digits == [0; 4] {
        return Err("Введите хотя бы один видимый знак.".into());
    }
    Ok(digits)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positions() {
        for (text, mask) in [
            ("oo", [92, 92, 0, 0]),
            ("оо", [92, 92, 0, 0]),
            (" oo", [0, 92, 92, 0]),
            ("  oo", [0, 0, 92, 92]),
            ("o o", [92, 0, 92, 0]),
            ("o  o", [92, 0, 0, 92]),
            (" oo ", [0, 92, 92, 0]),
            ("··oo", [0, 0, 92, 92]),
            ("o)o", [92, 15, 92, 0]),
            ("(oo)", [57, 92, 92, 15]),
            ("o", [92, 0, 0, 0]),
            ("   o", [0, 0, 0, 92]),
            ("T_T", [7, 8, 49, 0]),
        ] {
            assert_eq!(parse(text).unwrap(), mask, "{text:?}");
        }
    }
    #[test]
    fn each_symbol_occupies_one_digit() {
        for c in "0OО○oо°*•^∩⌢uU∪vV‿⌣wWωшШ-−–—_.=~TТtт|I![(<])>xXхХHНPРCС123456789".chars()
        {
            for i in 0..4 {
                let mut expected = [0; 4];
                expected[i] = glyph(c, i < 2).unwrap();
                assert_eq!(parse(&format!("{}{c}", " ".repeat(i))).unwrap(), expected);
            }
        }
    }
    #[test]
    fn invalid() {
        for x in ["", "    ", "··", "a", "12345", " o o ", "😊_😊", "^^?"] {
            assert!(parse(x).is_err());
        }
    }
}
