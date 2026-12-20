//! The JSON5 the SDK's reader accepts, as a tree that keeps member order, duplicate keys and offsets.
//!
//! The SDK parses with `json_parse_flags_allow_json5` (`jsoncxx.h:217`), which is `json.h:129-138`: trailing
//! commas, unquoted keys, `//` and `/* */` comments, single-quoted strings, hexadecimal numbers, a leading `+`,
//! a leading or trailing decimal point, `Infinity` and `NaN`, and a raw line break inside a string. This reader
//! accepts those and the same string escapes (`\" \\ \/ \b \f \n \r \t \uXXXX` with surrogate pairs; any other
//! escape is an error, as in `json.h:700-780`), and a raw tab or NUL inside a string is an error as there
//! (`json.h:685-691`).
//!
//! Where it differs from `json.h`, all in text no tool writes: a lone `/` is an error here (the SDK steps over
//! it), an empty unquoted key is an error here (the SDK reads an empty name), an unterminated `/*` comment is
//! an error here, and arrays and objects nested more than 64 deep are an error (the SDK recurses without a
//! bound).

/// A value and where it starts (a byte offset into the text).
#[derive(Debug)]
pub(super) struct Value {
    pub(super) at: usize,
    pub(super) node: Node,
}

#[derive(Debug)]
pub(super) enum Node {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Value>),
    /// The members in file order; a key may repeat.
    Object(Vec<Member>),
}

#[derive(Debug)]
pub(super) struct Member {
    pub(super) name: String,
    pub(super) name_at: usize,
    pub(super) value: Value,
}

/// A number token: its integer reading as the SDK's `Number::getInteger` takes it, and its value as a double
/// (`getDouble`, `std::stod`).
///
/// `getInteger` is `std::from_chars` on the token (`jsoncxx.h`, `Number::getInteger`): an optional `-` (no `+`)
/// and the decimal digits that follow, stopping at the first other character without an error. So `1.0`, `1e2`
/// and `1.5` read as 1, `0x10` as 0 (it stops after the `0`), and `+3`, `.5`, `Infinity` and `NaN` have no
/// integer reading. A value that does not fit `i64` has none either.
#[derive(Debug, Clone, Copy)]
pub(super) struct Number {
    pub(super) integer: Option<i64>,
    pub(super) double: f64,
}

#[derive(Debug)]
pub(super) struct SyntaxError {
    pub(super) at: usize,
    pub(super) message: &'static str,
}

/// How deeply arrays and objects may nest: a bound on the recursion, far above anything the SDK writes.
const MAX_DEPTH: usize = 64;

/// Reads one JSON5 value and nothing after it but whitespace and comments.
pub(super) fn parse(text: &str) -> Result<Value, SyntaxError> {
    let mut reader = Reader {
        text,
        bytes: text.as_bytes(),
        at: 0,
    };
    let value = reader.value(0)?;
    reader.skip()?;
    if reader.at < reader.bytes.len() {
        return Err(reader.error("unexpected text after the value"));
    }
    Ok(value)
}

struct Reader<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn error(&self, message: &'static str) -> SyntaxError {
        SyntaxError {
            at: self.at,
            message,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// Whitespace (space, tab, CR, LF) and comments.
    fn skip(&mut self) -> Result<(), SyntaxError> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.at += 1,
                Some(b'/') => match self.bytes.get(self.at + 1) {
                    Some(b'/') => {
                        while self.peek().is_some_and(|b| b != b'\n') {
                            self.at += 1;
                        }
                    }
                    Some(b'*') => {
                        let open = self.at;
                        let rest = &self.text[open + 2..];
                        match rest.find("*/") {
                            Some(end) => self.at = open + 2 + end + 2,
                            None => {
                                return Err(SyntaxError {
                                    at: open,
                                    message: "a comment is not closed",
                                });
                            }
                        }
                    }
                    _ => return Err(self.error("a lone '/' is not a comment")),
                },
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, SyntaxError> {
        self.skip()?;
        let at = self.at;
        let node = match self.peek() {
            None => return Err(self.error("the text ends where a value is expected")),
            Some(b'"' | b'\'') => Node::String(self.string()?),
            Some(b'[') => Node::Array(self.array(depth)?),
            Some(b'{') => Node::Object(self.object(depth)?),
            Some(b't') => self.keyword("true", Node::Bool(true))?,
            Some(b'f') => self.keyword("false", Node::Bool(false))?,
            Some(b'n') => self.keyword("null", Node::Null)?,
            Some(b'-' | b'+' | b'.' | b'0'..=b'9' | b'I' | b'N') => Node::Number(self.number()?),
            Some(_) => return Err(self.error("a value is expected")),
        };
        Ok(Value { at, node })
    }

    fn keyword(&mut self, word: &str, node: Node) -> Result<Node, SyntaxError> {
        if self.text[self.at..].starts_with(word) {
            self.at += word.len();
            Ok(node)
        } else {
            Err(self.error("a value is expected"))
        }
    }

    fn array(&mut self, depth: usize) -> Result<Vec<Value>, SyntaxError> {
        if depth >= MAX_DEPTH {
            return Err(self.error("arrays and objects nest too deeply"));
        }
        self.at += 1;
        let mut items = Vec::new();
        let mut comma_allowed = false;
        loop {
            self.skip()?;
            match self.peek() {
                None => return Err(self.error("the text ends inside an array")),
                Some(b']') => {
                    self.at += 1;
                    return Ok(items);
                }
                Some(b',') if comma_allowed => {
                    self.at += 1;
                    comma_allowed = false;
                    continue;
                }
                Some(_) if comma_allowed => {
                    return Err(self.error("a ',' or ']' is expected"));
                }
                Some(_) => {}
            }
            items.push(self.value(depth + 1)?);
            comma_allowed = true;
        }
    }

    fn object(&mut self, depth: usize) -> Result<Vec<Member>, SyntaxError> {
        if depth >= MAX_DEPTH {
            return Err(self.error("arrays and objects nest too deeply"));
        }
        self.at += 1;
        let mut members = Vec::new();
        let mut comma_allowed = false;
        loop {
            self.skip()?;
            match self.peek() {
                None => return Err(self.error("the text ends inside an object")),
                Some(b'}') => {
                    self.at += 1;
                    return Ok(members);
                }
                Some(b',') if comma_allowed => {
                    self.at += 1;
                    comma_allowed = false;
                    continue;
                }
                Some(_) if comma_allowed => {
                    return Err(self.error("a ',' or '}' is expected"));
                }
                Some(_) => {}
            }
            let name_at = self.at;
            let name = self.key()?;
            self.skip()?;
            if self.peek() != Some(b':') {
                return Err(self.error("a ':' is expected after a key"));
            }
            self.at += 1;
            let value = self.value(depth + 1)?;
            members.push(Member {
                name,
                name_at,
                value,
            });
            comma_allowed = true;
        }
    }

    /// A quoted key, or an unquoted one of `[0-9A-Za-z_]` (`json.h:850-862`).
    fn key(&mut self) -> Result<String, SyntaxError> {
        if matches!(self.peek(), Some(b'"' | b'\'')) {
            return self.string();
        }
        let start = self.at;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.at += 1;
        }
        if self.at == start {
            return Err(self.error("a key is expected"));
        }
        Ok(self.text[start..self.at].to_owned())
    }

    /// A string in `"` or `'`; a raw line break is part of it (`json_parse_flags_allow_multi_line_strings`).
    fn string(&mut self) -> Result<String, SyntaxError> {
        let quote = self.bytes[self.at];
        let open = self.at;
        self.at += 1;
        let mut out = String::new();
        loop {
            let Some(b) = self.peek() else {
                return Err(SyntaxError {
                    at: open,
                    message: "a string is not closed",
                });
            };
            if b == quote {
                self.at += 1;
                return Ok(out);
            }
            if b == b'\0' || b == b'\t' {
                return Err(self.error("a string holds a raw tab or NUL"));
            }
            if b == b'\\' {
                self.at += 1;
                let escape = self.peek();
                self.at += 1;
                match escape {
                    Some(b'"') => out.push('"'),
                    Some(b'\\') => out.push('\\'),
                    Some(b'/') => out.push('/'),
                    Some(b'b') => out.push('\u{8}'),
                    Some(b'f') => out.push('\u{c}'),
                    Some(b'n') => out.push('\n'),
                    Some(b'r') => out.push('\r'),
                    Some(b't') => out.push('\t'),
                    Some(b'u') => out.push(self.unicode_escape()?),
                    _ => {
                        self.at -= 1;
                        return Err(self.error("a string has an invalid escape"));
                    }
                }
                continue;
            }
            // Copy the run up to the next quote or backslash whole (both are ASCII).
            let rest = &self.text[self.at..];
            let run = rest
                .find(|c: char| matches!(c, '\\' | '\0' | '\t') || c == char::from(quote))
                .unwrap_or(rest.len());
            out.push_str(&rest[..run]);
            self.at += run;
        }
    }

    /// The four hexadecimal digits after `\u`, and for a high surrogate the `\uXXXX` low half that must follow.
    fn unicode_escape(&mut self) -> Result<char, SyntaxError> {
        let first = self.hex4()?;
        let code = match first {
            0xD800..=0xDBFF => {
                if !self.text[self.at..].starts_with("\\u") {
                    return Err(self.error("a high surrogate escape needs a low one after it"));
                }
                self.at += 2;
                let low = self.hex4()?;
                if !(0xDC00..=0xDFFF).contains(&low) {
                    return Err(self.error("a high surrogate escape needs a low one after it"));
                }
                0x10000 + ((first - 0xD800) << 10) + (low - 0xDC00)
            }
            0xDC00..=0xDFFF => {
                return Err(self.error("a low surrogate escape has no high one before it"));
            }
            code => code,
        };
        char::from_u32(code).ok_or_else(|| self.error("a string has an invalid escape"))
    }

    fn hex4(&mut self) -> Result<u32, SyntaxError> {
        let digits = self
            .text
            .get(self.at..self.at + 4)
            .filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| self.error("a \\u escape needs four hexadecimal digits"))?;
        self.at += 4;
        Ok(u32::from_str_radix(digits, 16).expect("four hexadecimal digits"))
    }

    /// A number as `json_get_number_size` reads it (`json.h:1099-1290`).
    fn number(&mut self) -> Result<Number, SyntaxError> {
        let start = self.at;
        let rest = &self.text[start..];
        let number = if rest.starts_with("0x") || rest.starts_with("0X") {
            self.at += 2;
            let digits_at = self.at;
            while self.peek().is_some_and(|b| b.is_ascii_hexdigit()) {
                self.at += 1;
            }
            let digits = &self.text[digits_at..self.at];
            if digits.is_empty() {
                return Err(self.error("a hexadecimal number has no digits"));
            }
            let hex_value = i64::from_str_radix(digits, 16).ok();
            let double = hex_value.map_or_else(
                || {
                    digits
                        .bytes()
                        .fold(0.0, |v, d| v * 16.0 + f64::from(hex_digit(d)))
                },
                // A hexadecimal integer that fits `i64` is exact in `f64` up to 2^53, as the SDK's `stod` reads it.
                |i| i as f64,
            );
            Number {
                integer: from_chars(&self.text[start..self.at]),
                double,
            }
        } else {
            let negative = match self.peek() {
                Some(b'-') => {
                    self.at += 1;
                    true
                }
                Some(b'+') => {
                    self.at += 1;
                    false
                }
                _ => false,
            };
            let signed = self.at > start;
            let word_at = self.at;
            if self.text[word_at..].starts_with("Infinity")
                || self.text[word_at..].starts_with("NaN")
            {
                let infinity = self.text[word_at..].starts_with("Infinity");
                self.at += if infinity { 8 } else { 3 };
                let magnitude = if infinity { f64::INFINITY } else { f64::NAN };
                Number {
                    integer: None,
                    double: if negative { -magnitude } else { magnitude },
                }
            } else {
                self.decimal(start, signed)?
            }
        };
        // After a number only whitespace, `}`, `,` or `]` may follow (`json.h:1281-1296`): not a comment.
        if !matches!(
            self.peek(),
            None | Some(b' ' | b'\t' | b'\r' | b'\n' | b'}' | b',' | b']')
        ) {
            return Err(self.error("a number is followed by something that is not a separator"));
        }
        Ok(number)
    }

    /// `digits [. digits] [e [sign] digits]`, where the leading digits or the fraction may be absent but not
    /// both, after an optional sign already skipped.
    fn decimal(&mut self, start: usize, signed: bool) -> Result<Number, SyntaxError> {
        let digits = |r: &mut Self| {
            let from = r.at;
            while r.peek().is_some_and(|b| b.is_ascii_digit()) {
                r.at += 1;
            }
            r.at - from
        };
        if signed && !matches!(self.peek(), Some(b'0'..=b'9' | b'.')) {
            return Err(self.error("a sign must be followed by a digit"));
        }
        let leading_zero = self.peek() == Some(b'0');
        let int_digits = digits(self);
        if leading_zero && int_digits > 1 {
            return Err(self.error("a number must not start with a zero digit before another"));
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            let fraction = digits(self);
            if fraction == 0 && int_digits == 0 {
                return Err(self.error("a decimal point needs a digit on one side"));
            }
        } else if int_digits == 0 {
            return Err(self.error("a number is expected"));
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if digits(self) == 0 {
                return Err(self.error("an exponent needs a digit"));
            }
        }
        let token = &self.text[start..self.at];
        let double = token
            .parse::<f64>()
            .map_err(|_| self.error("a number is not valid"))?;
        Ok(Number {
            integer: from_chars(token),
            double,
        })
    }
}

/// `std::from_chars` into an `i64`: see [`Number`].
fn from_chars(token: &str) -> Option<i64> {
    let negative = usize::from(token.starts_with('-'));
    let digits = token[negative..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    if digits == 0 {
        return None;
    }
    token[..negative + digits].parse().ok()
}

fn hex_digit(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        _ => byte - b'A' + 10,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> Value {
        parse(text).unwrap_or_else(|e| panic!("{text:?}: {} at {}", e.message, e.at))
    }

    fn number(text: &str) -> Number {
        match ok(text).node {
            Node::Number(n) => n,
            other => panic!("{text:?} is {other:?}"),
        }
    }

    fn string(text: &str) -> String {
        match ok(text).node {
            Node::String(s) => s,
            other => panic!("{text:?} is {other:?}"),
        }
    }

    #[test]
    fn the_sdks_json5_extensions_are_accepted() {
        // json.h:129-138: trailing commas, unquoted keys, comments, single quotes, hex, a leading plus,
        // a leading and trailing decimal point, Infinity and NaN, a raw line break in a string.
        for text in [
            "{ \"a\": [1, 2,], }",
            "{ a: 1, _b9: 2 }",
            "// c\n{ /* c */ \"a\" /* c */ : /* c */ 1 // c\n }",
            "{ 'a': 'b' }",
            "{ \"a\": 0x1F }",
            "{ \"a\": +1 }",
            "{ \"a\": .5, \"b\": 5. }",
            "{ \"a\": Infinity, \"b\": -Infinity, \"c\": NaN, \"d\": -NaN }",
            "{ \"a\": \"two\nlines\" }",
            "[]",
            "null",
        ] {
            ok(text);
        }
    }

    #[test]
    fn what_the_sdk_refuses_is_refused() {
        for (text, why) in [
            ("{\"a\": 1,, }", "a double comma"),
            ("{,}", "a leading comma"),
            ("[,]", "a leading comma in an array"),
            ("[1 2]", "a missing comma"),
            ("{\"a\" 1}", "a missing colon"),
            ("{\"a\": }", "a missing value"),
            ("{\"a\": 1} x", "text after the value"),
            ("{\"a\": 1", "an open object"),
            ("{\"a\": \"x}", "an open string"),
            ("/* open", "an open comment"),
            ("{\"a\": 01}", "a leading zero"),
            ("{\"a\": 1/*c*/}", "a comment straight after a number"),
            ("{\"a\": 1e}", "an empty exponent"),
            ("{\"a\": -x}", "a sign without a digit"),
            ("{\"a\": 0x}", "a hexadecimal number without digits"),
            ("{\"a\": .}", "a lone decimal point"),
            ("{\"a\": \"\\x41\"}", "a \\x escape"),
            ("{\"a\": \"\\'\"}", "an escaped single quote"),
            ("{\"a\": \"\\ud800\"}", "a lone high surrogate"),
            ("{\"a\": \"\\udc00\"}", "a lone low surrogate"),
            ("{\"a\": \"\\u12\"}", "a short \\u escape"),
            ("{a-b: 1}", "an unquoted key with a dash"),
            ("{\"a\": tru}", "a broken literal"),
            ("{\"a\": undefined}", "an unknown word"),
            ("", "no value"),
            ("\u{feff}{}", "a byte order mark"),
            ("{\"a\": \"x\ty\"}", "a raw tab in a string"),
            ("{\"a\": \"x\0y\"}", "a raw NUL in a string"),
            // The SDK steps over a lone '/' and reads an empty unquoted key; the reader refuses both (module docs).
            ("{ / \"a\": 1}", "a lone slash"),
            ("{: 1}", "an empty unquoted key"),
        ] {
            assert!(parse(text).is_err(), "{why}: {text:?}");
        }
    }

    #[test]
    fn nesting_is_bounded() {
        let deep = "[".repeat(MAX_DEPTH + 1) + &"]".repeat(MAX_DEPTH + 1);
        assert!(parse(&deep).is_err());
        let fine = "[".repeat(MAX_DEPTH) + &"]".repeat(MAX_DEPTH);
        ok(&fine);
    }

    #[test]
    fn the_integer_reading_is_the_sdks_from_chars() {
        // jsoncxx.h `Number::getInteger`: `std::from_chars` on the token, stopping at the first character
        // that is not a digit.
        for (text, integer) in [
            ("42", Some(42)),
            ("-7", Some(-7)),
            ("0", Some(0)),
            ("-0", Some(0)),
            ("1.0", Some(1)),
            ("1.5", Some(1)),
            ("1e3", Some(1)),
            ("12E-1", Some(12)),
            ("0x10", Some(0)),
            ("0X1f", Some(0)),
            ("5.", Some(5)),
            ("+7", None),
            (".5", None),
            ("-.5", None),
            ("Infinity", None),
            ("-Infinity", None),
            ("NaN", None),
            ("9223372036854775807", Some(i64::MAX)),
            ("9223372036854775808", None),
        ] {
            assert_eq!(number(text).integer, integer, "{text}");
        }
    }

    #[test]
    fn the_double_reading_is_stods() {
        for (text, double) in [
            ("1e3", 1000.0),
            (".5", 0.5),
            ("5.", 5.0),
            ("+7", 7.0),
            ("-2.5", -2.5),
            ("0x10", 16.0),
            ("0X1f", 31.0),
            ("5e-1", 0.5),
        ] {
            assert!(
                (number(text).double - double).abs() < f64::EPSILON,
                "{text}"
            );
        }
        assert!(number("Infinity").double.is_infinite());
        assert!(number("-Infinity").double < 0.0);
        assert!(number("NaN").double.is_nan());
        assert!(number("1e999").double.is_infinite());
    }

    #[test]
    fn strings_decode_the_sdks_escapes() {
        assert_eq!(string(r#""a\"\\\/\b\f\n\r\t""#), "a\"\\/\u{8}\u{c}\n\r\t");
        assert_eq!(string(r#""\u0041\u00e9""#), "Aé");
        assert_eq!(string(r#""\ud83d\udd25""#), "\u{1f525}");
        assert_eq!(string("'it\"s'"), "it\"s");
        assert_eq!(string("\"é\u{1f525}\""), "é\u{1f525}");
    }

    #[test]
    fn objects_keep_order_duplicates_and_offsets() {
        let Node::Object(members) = ok("{a: 1, a: 2, \"b\": []}").node else {
            panic!("an object");
        };
        let names: Vec<_> = members
            .iter()
            .map(|m| (m.name.as_str(), m.name_at))
            .collect();
        assert_eq!(names, [("a", 1), ("a", 7), ("b", 13)]);
    }
}
