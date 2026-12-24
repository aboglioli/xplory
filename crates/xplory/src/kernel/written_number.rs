pub fn written_number(text: &str) -> Option<f64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let is_negative = text[..start]
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '$' | '€' | '£' | '¥'))
        .strip_suffix(['-', '\u{2212}'])
        .is_some_and(|before| !before.ends_with(char::is_alphanumeric));
    let written: String = text[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '\u{a0}' | '\u{202f}' | '\''))
        .filter(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
        .collect();
    let written = written.trim_end_matches(['.', ',']);
    let decimal = decimal_mark(written);
    let plain: String = written
        .char_indices()
        .filter_map(|(index, c)| match c {
            '.' | ',' if Some(index) == decimal => Some('.'),
            '.' | ',' => None,
            digit => Some(digit),
        })
        .collect();
    let number: f64 = plain.parse().ok()?;
    Some(if is_negative { -number } else { number })
}

fn decimal_mark(written: &str) -> Option<usize> {
    let last = written.rfind(['.', ','])?;
    let mark = &written[last..=last];
    let other = if mark == "." { "," } else { "." };
    let is_repeated = written.matches(mark).count() > 1;
    let digits_after = written.len() - last - 1;
    let groups_thousands =
        is_repeated || (digits_after == 3 && !written.contains(other) && &written[..last] != "0");
    (!groups_thousands).then_some(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_read_however_its_country_writes_it() {
        for (text, number) in [
            ("$ 1.234,56", 1234.56),
            ("US$1,234.56", 1234.56),
            ("EUR 98.999", 98999.0),
            ("1.234.567", 1_234_567.0),
            ("12,5 %", 12.5),
            ("19.99.", 19.99),
            ("0.125", 0.125),
            ("-3,20", -3.2),
            ("- $ 5", -5.0),
            ("SKU-123", 123.0),
            ("7", 7.0),
            ("1\u{a0}299,00 €", 1299.0),
        ] {
            assert_eq!(written_number(text), Some(number), "{text}");
        }
        assert_eq!(written_number("sold out"), None);
    }
}
