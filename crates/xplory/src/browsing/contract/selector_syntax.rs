use std::iter::Peekable;
use std::str::Chars;

const FUNCTIONS_OF_SELECTORS: [&str; 2] = ["not", "has"];
const MAX_DEPTH: usize = 16;
const LONGEST_ESCAPE: usize = 6;

struct SelectorReader<'a> {
    rest: Peekable<Chars<'a>>,
}

pub(super) fn is_well_formed(selector: &str) -> bool {
    let mut reader = SelectorReader {
        rest: selector.chars().peekable(),
    };
    reader.selectors(0, false).is_some() && reader.rest.peek().is_none()
}

fn starts_a_name(letter: char) -> bool {
    letter.is_ascii_alphabetic() || letter == '_' || !letter.is_ascii()
}

fn continues_a_name(letter: char) -> bool {
    starts_a_name(letter) || letter.is_ascii_digit() || letter == '-'
}

impl SelectorReader<'_> {
    fn selectors(&mut self, depth: usize, is_relative: bool) -> Option<()> {
        loop {
            self.selector(depth, is_relative)?;
            if !self.takes(',') {
                return Some(());
            }
        }
    }

    fn selector(&mut self, depth: usize, is_relative: bool) -> Option<()> {
        self.space()?;
        if is_relative && self.takes_a_combinator() {
            self.space()?;
        }
        self.compound(depth)?;
        loop {
            let was_spaced = self.space()?;
            let is_combined = self.takes_a_combinator();
            if is_combined {
                self.space()?;
            }
            let has_ended = matches!(self.rest.peek(), None | Some(',' | ')'));
            if has_ended {
                return (!is_combined).then_some(());
            }
            if !was_spaced && !is_combined {
                return None;
            }
            self.compound(depth)?;
        }
    }

    fn compound(&mut self, depth: usize) -> Option<()> {
        let mut has_something = self.element()?;
        loop {
            while self.rest.peek() == Some(&'/') {
                self.comment()?;
            }
            match self.rest.peek() {
                Some('#' | '.') => {
                    self.rest.next();
                    self.name()?;
                }
                Some('[') => {
                    self.rest.next();
                    self.attribute()?;
                }
                Some(':') => {
                    self.rest.next();
                    self.takes(':');
                    self.pseudo(depth)?;
                }
                Some('&') => {
                    self.rest.next();
                }
                _ => return has_something.then_some(()),
            }
            has_something = true;
        }
    }

    fn element(&mut self) -> Option<bool> {
        let has_a_first = self.element_name()?;
        if !self.takes('|') {
            return Some(has_a_first);
        }
        self.element_name()?.then_some(true)
    }

    fn element_name(&mut self) -> Option<bool> {
        if self.takes('*') {
            return Some(true);
        }
        match self.rest.peek() {
            Some(letter) if starts_a_name(*letter) || matches!(letter, '-' | '\\') => {
                self.name().map(|_| true)
            }
            _ => Some(false),
        }
    }

    fn name(&mut self) -> Option<String> {
        let mut name = String::new();
        while let Some(letter) = self.rest.peek().copied() {
            if letter == '\\' {
                self.rest.next();
                self.escaped()?;
                name.push(letter);
                continue;
            }
            let is_named = match name.as_str() {
                "" => starts_a_name(letter) || letter == '-',
                "-" => starts_a_name(letter) || letter == '-',
                _ => continues_a_name(letter),
            };
            if !is_named {
                break;
            }
            name.push(letter);
            self.rest.next();
        }
        (!matches!(name.as_str(), "" | "-")).then_some(name)
    }

    fn escaped(&mut self) -> Option<()> {
        let first = self.rest.next().filter(|escaped| *escaped != '\n')?;
        if !first.is_ascii_hexdigit() {
            return Some(());
        }
        for _ in 1..LONGEST_ESCAPE {
            if self.rest.next_if(char::is_ascii_hexdigit).is_none() {
                break;
            }
        }
        self.rest.next_if(char::is_ascii_whitespace);
        Some(())
    }

    fn attribute(&mut self) -> Option<()> {
        self.space()?;
        self.takes('*');
        if self.rest.peek() != Some(&'|') {
            self.name_or_nothing()?;
        }
        let mut has_an_operator = false;
        if self.takes('|') {
            if self.takes('=') {
                has_an_operator = true;
            } else {
                self.name()?;
            }
        }
        self.space()?;
        if !has_an_operator {
            if self.takes(']') {
                return Some(());
            }
            if !matches!(self.rest.peek(), Some('=')) {
                self.rest
                    .next()
                    .filter(|sign| matches!(sign, '~' | '|' | '^' | '$' | '*'))?;
            }
            self.takes('=').then_some(())?;
        }
        self.space()?;
        match self.rest.peek().copied()? {
            quote @ ('"' | '\'') => {
                self.rest.next();
                self.text_until(quote)?;
            }
            _ => {
                self.name()?;
            }
        }
        self.space()?;
        if self.rest.peek().is_some_and(char::is_ascii_alphabetic) {
            self.name()?;
            self.space()?;
        }
        self.takes(']').then_some(())
    }

    fn name_or_nothing(&mut self) -> Option<()> {
        if self.rest.peek() == Some(&'|') {
            return Some(());
        }
        self.name().map(|_| ())
    }

    fn pseudo(&mut self, depth: usize) -> Option<()> {
        let name = self.name()?.to_ascii_lowercase();
        if !self.takes('(') {
            return Some(());
        }
        if depth >= MAX_DEPTH {
            return None;
        }
        if FUNCTIONS_OF_SELECTORS.contains(&name.as_str()) {
            self.selectors(depth + 1, name == "has")?;
            return self.takes(')').then_some(());
        }
        self.arguments()
    }

    fn arguments(&mut self) -> Option<()> {
        let mut closers = vec![')'];
        while let Some(expected) = closers.last().copied() {
            match self.rest.next()? {
                '(' => closers.push(')'),
                '[' => closers.push(']'),
                quote @ ('"' | '\'') => self.text_until(quote)?,
                '\\' => {
                    self.rest.next()?;
                }
                closer @ (')' | ']') => {
                    if closer != expected {
                        return None;
                    }
                    closers.pop();
                }
                '{' | '}' | ';' => return None,
                _ => {}
            }
        }
        Some(())
    }

    fn text_until(&mut self, quote: char) -> Option<()> {
        loop {
            match self.rest.next()? {
                '\\' => {
                    self.rest.next()?;
                }
                '\n' => return None,
                letter if letter == quote => return Some(()),
                _ => {}
            }
        }
    }

    fn space(&mut self) -> Option<bool> {
        let mut was_spaced = false;
        loop {
            if self
                .rest
                .next_if(|letter| letter.is_ascii_whitespace())
                .is_some()
            {
                was_spaced = true;
                continue;
            }
            if self.rest.peek() != Some(&'/') {
                return Some(was_spaced);
            }
            self.comment()?;
        }
    }

    fn comment(&mut self) -> Option<()> {
        self.rest.next();
        self.takes('*').then_some(())?;
        let mut last = ' ';
        loop {
            let letter = self.rest.next()?;
            if last == '*' && letter == '/' {
                return Some(());
            }
            last = letter;
        }
    }

    fn takes_a_combinator(&mut self) -> bool {
        self.rest
            .next_if(|letter| matches!(letter, '>' | '+' | '~'))
            .is_some()
    }

    fn takes(&mut self, wanted: char) -> bool {
        self.rest.next_if_eq(&wanted).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_a_browser_takes_is_taken() {
        for selector in [
            "*",
            "h1",
            "my-element",
            "#a.b.c",
            "div/**/.item",
            "a > b + c ~ d e",
            "a>b,c , d",
            "a[href]",
            "a[ href ^= 'https://' i ]",
            "a[data-x=\"]\"]",
            "a[lang|=en]",
            "*|a",
            "[*|href]",
            "[xlink|href]",
            "li:nth-child(2n + 1 of .on)",
            "p:not(.a, #b > c)::before",
            "div:has(> img, + p)",
            ":is()",
            ":where(a, [b])",
            "div:state(open)",
            ":popover-open",
            ":lang(\"es\")",
            "::part(label)",
            "#\\31 23",
            ".md\\:flex",
            ".niño",
            "--custom",
            "a /* why */ b",
            " h1 ",
        ] {
            assert!(is_well_formed(selector), "{selector}");
        }
    }

    #[test]
    fn what_no_browser_takes_is_refused() {
        let deep = ":not(".repeat(40) + "a" + &")".repeat(40);
        for selector in [
            "[",
            "]",
            "[]",
            "(",
            "div:foo((",
            "div:not(",
            "div:not()",
            "div:not(..a)",
            "a)",
            "a >",
            "> a",
            "a > > b",
            "a,",
            ",a",
            "a,,b",
            "..a",
            "#",
            "#1a",
            "a:",
            "a[href",
            "a[=b]",
            "a[b=]",
            "a[b='c]",
            "a[b=1]",
            "a[b]c",
            "a { color: red }",
            "a; b",
            "12",
            "%",
            "a\\",
            "/* a",
            "",
            deep.as_str(),
        ] {
            assert!(!is_well_formed(selector), "{selector}");
        }
    }
}
