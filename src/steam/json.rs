//! Minimal JSON reader (std only) for Steam Web API responses.

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(a) => Some(a),
            _ => None,
        }
    }
}

const MAX_DEPTH: usize = 64;

pub fn parse(input: &str) -> Result<Value, &'static str> {
    let mut p = Parser {
        b: input.as_bytes(),
        i: 0,
        depth: 0,
    };
    let v = p.value()?;
    p.ws();
    if p.i == p.b.len() {
        Ok(v)
    } else {
        Err("trailing characters")
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.b.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn next(&mut self) -> Result<u8, &'static str> {
        let c = *self.b.get(self.i).ok_or("unexpected end of input")?;
        self.i += 1;
        Ok(c)
    }

    fn eat(&mut self, lit: &[u8]) -> Result<(), &'static str> {
        if self.b[self.i..].starts_with(lit) {
            self.i += lit.len();
            Ok(())
        } else {
            Err("unexpected token")
        }
    }

    fn value(&mut self) -> Result<Value, &'static str> {
        self.ws();
        let c = *self.b.get(self.i).ok_or("unexpected end of input")?;
        match c {
            b'{' | b'[' => {
                if self.depth >= MAX_DEPTH {
                    return Err("nesting too deep");
                }
                self.depth += 1;
                let v = if c == b'{' {
                    self.object()?
                } else {
                    self.array()?
                };
                self.depth -= 1;
                Ok(v)
            }
            b'"' => Ok(Value::Str(self.string()?)),
            b't' => self.eat(b"true").map(|_| Value::Bool(true)),
            b'f' => self.eat(b"false").map(|_| Value::Bool(false)),
            b'n' => self.eat(b"null").map(|_| Value::Null),
            _ => self.number(),
        }
    }

    fn object(&mut self) -> Result<Value, &'static str> {
        self.i += 1;
        let mut kv = Vec::new();
        self.ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Ok(Value::Obj(kv));
        }
        loop {
            self.ws();
            let k = self.string()?;
            self.ws();
            self.eat(b":")?;
            kv.push((k, self.value()?));
            self.ws();
            match self.next()? {
                b',' => {}
                b'}' => return Ok(Value::Obj(kv)),
                _ => return Err("expected ',' or '}'"),
            }
        }
    }

    fn array(&mut self) -> Result<Value, &'static str> {
        self.i += 1;
        let mut items = Vec::new();
        self.ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            return Ok(Value::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.ws();
            match self.next()? {
                b',' => {}
                b']' => return Ok(Value::Arr(items)),
                _ => return Err("expected ',' or ']'"),
            }
        }
    }

    fn string(&mut self) -> Result<String, &'static str> {
        self.eat(b"\"")?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            match self.next()? {
                b'"' => return String::from_utf8(out).map_err(|_| "invalid UTF-8"),
                b'\\' => {
                    let ch = match self.next()? {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hex = self.b.get(self.i..self.i + 4).ok_or("short \\u escape")?;
                            let hex = std::str::from_utf8(hex).map_err(|_| "bad \\u escape")?;
                            let cp = u32::from_str_radix(hex, 16).map_err(|_| "bad \\u escape")?;
                            self.i += 4;
                            // Lone surrogates (and surrogate pairs) become U+FFFD; Steam data is not relied on for them.
                            char::from_u32(cp).unwrap_or('\u{FFFD}')
                        }
                        _ => return Err("bad escape"),
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                c => out.push(c),
            }
        }
    }

    fn number(&mut self) -> Result<Value, &'static str> {
        let start = self.i;
        while self
            .b
            .get(self.i)
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E'))
        {
            self.i += 1;
        }
        std::str::from_utf8(&self.b[start..self.i])
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .map(Value::Num)
            .ok_or("invalid value")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steam_like_nested_object() {
        let v =
            parse(r#"{"response":{"players":[{"VACBanned":true,"n":-1.5e2,"x":null}]}}"#).unwrap();
        let p = v
            .get("response")
            .and_then(|r| r.get("players"))
            .and_then(Value::as_arr)
            .unwrap();
        assert_eq!(p[0].get("VACBanned").and_then(Value::as_bool), Some(true));
        assert_eq!(p[0].get("n").and_then(Value::as_f64), Some(-150.0));
        assert_eq!(p[0].get("x"), Some(&Value::Null));
    }

    #[test]
    fn decodes_escapes_and_raw_utf8() {
        let v = parse(r#""a\"b\\c\n\u00e9 é""#).unwrap();
        assert_eq!(v, Value::Str("a\"b\\c\n\u{e9} é".into()));
    }

    #[test]
    fn empty_containers() {
        assert_eq!(parse("{}"), Ok(Value::Obj(vec![])));
        assert_eq!(parse(" [ ] "), Ok(Value::Arr(vec![])));
    }

    #[test]
    fn rejects_trailing_garbage_and_truncation() {
        assert!(parse("{} x").is_err());
        assert!(parse(r#"{"a":"#).is_err());
        assert!(parse("[1,").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn deep_nesting_is_rejected_without_overflow() {
        assert!(parse(&"[".repeat(10_000)).is_err());
    }
}
