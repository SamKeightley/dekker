//! Recursive SMT-LIB2 S-expression parsing.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sexp {
    Atom(String),
    List(Vec<Sexp>),
}

impl Sexp {
    pub fn atom(&self) -> Option<&str> {
        match self {
            Self::Atom(atom) => Some(atom),
            Self::List(_) => None,
        }
    }

    pub fn list(&self) -> Option<&[Sexp]> {
        match self {
            Self::List(items) => Some(items),
            Self::Atom(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseError;

pub fn parse(input: &str) -> std::result::Result<Vec<Sexp>, ParseError> {
    parse_with_limit(input, 100_000)
}

pub fn parse_with_limit(
    input: &str,
    max_nodes: usize,
) -> std::result::Result<Vec<Sexp>, ParseError> {
    if max_nodes == 0 {
        return Err(ParseError);
    }
    let mut parser = Parser {
        bytes: input.as_bytes(),
        pos: 0,
        nodes_left: max_nodes,
    };
    let mut expressions = Vec::new();
    loop {
        parser.skip_space_and_comments();
        if parser.pos == parser.bytes.len() {
            return Ok(expressions);
        }
        expressions.push(parser.expression(0)?);
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    nodes_left: usize,
}

impl Parser<'_> {
    fn skip_space_and_comments(&mut self) {
        loop {
            while self
                .bytes
                .get(self.pos)
                .is_some_and(u8::is_ascii_whitespace)
            {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) != Some(&b';') {
                break;
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                self.pos += 1;
            }
        }
    }

    fn expression(&mut self, depth: usize) -> std::result::Result<Sexp, ParseError> {
        if self.nodes_left == 0 || depth > 256 {
            return Err(ParseError);
        }
        self.nodes_left -= 1;
        self.skip_space_and_comments();
        match self.bytes.get(self.pos).copied() {
            Some(b'(') => self.list(depth),
            Some(b')') | None => Err(ParseError),
            Some(b'|') => self.quoted_symbol(),
            Some(b'"') => self.string(),
            Some(_) => self.atom(),
        }
    }

    fn list(&mut self, depth: usize) -> std::result::Result<Sexp, ParseError> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_space_and_comments();
            match self.bytes.get(self.pos) {
                Some(b')') => {
                    self.pos += 1;
                    return Ok(Sexp::List(items));
                }
                None => return Err(ParseError),
                _ => items.push(self.expression(depth + 1)?),
            }
        }
    }

    fn quoted_symbol(&mut self) -> std::result::Result<Sexp, ParseError> {
        self.pos += 1;
        let start = self.pos;
        while let Some(&byte) = self.bytes.get(self.pos) {
            if byte == b'|' {
                let symbol = std::str::from_utf8(&self.bytes[start..self.pos])
                    .map_err(|_| ParseError)?
                    .to_owned();
                self.pos += 1;
                return Ok(Sexp::Atom(symbol));
            }
            if byte == b'\\' {
                return Err(ParseError);
            }
            self.pos += 1;
        }
        Err(ParseError)
    }

    fn string(&mut self) -> std::result::Result<Sexp, ParseError> {
        self.pos += 1;
        let mut value = String::new();
        while let Some(&byte) = self.bytes.get(self.pos) {
            self.pos += 1;
            match byte {
                b'"' if self.bytes.get(self.pos) == Some(&b'"') => {
                    value.push('"');
                    self.pos += 1;
                }
                b'"' => return Ok(Sexp::Atom(value)),
                _ => value.push(byte as char),
            }
        }
        Err(ParseError)
    }

    fn atom(&mut self) -> std::result::Result<Sexp, ParseError> {
        let start = self.pos;
        while let Some(&byte) = self.bytes.get(self.pos) {
            if byte.is_ascii_whitespace() || matches!(byte, b'(' | b')' | b';') {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return Err(ParseError);
        }
        let atom = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| ParseError)?
            .to_owned();
        Ok(Sexp::Atom(atom))
    }
}

#[cfg(test)]
mod tests {
    use super::{parse, Sexp};

    #[test]
    fn parses_nested_expressions_and_comments() {
        assert_eq!(
            parse("; leading comment\n(assert (and true (not false)))").unwrap(),
            vec![Sexp::List(vec![
                Sexp::Atom("assert".into()),
                Sexp::List(vec![
                    Sexp::Atom("and".into()),
                    Sexp::Atom("true".into()),
                    Sexp::List(vec![Sexp::Atom("not".into()), Sexp::Atom("false".into())]),
                ]),
            ])]
        );
    }

    #[test]
    fn rejects_unbalanced_input() {
        assert!(parse("(assert true").is_err());
        assert!(parse(")").is_err());
    }

    #[test]
    fn enforces_node_and_nesting_limits_during_parsing() {
        assert!(super::parse_with_limit("(a b)", 2).is_err());
        let nested = format!("{}x{}", "(".repeat(258), ")".repeat(258));
        assert!(parse(&nested).is_err());
    }
}
