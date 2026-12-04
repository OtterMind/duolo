//! `when` expressions: when a toolbar button is shown, e.g. `!task.inPlace && task.databases > 0`.
//!
//! The host evaluates them itself, so deciding which buttons to show never starts a plugin. The language is
//! deliberately small: fields, literals, `== != > < >= <=`, `&& || !` and parentheses, no function calls.
//! `app/src/lib/when.ts` implements the same rules; both run `fixtures/when.json`.

use std::collections::HashMap;
use std::fmt;

/// A value of a field or a literal.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Number(f64),
    Text(String),
}

impl Value {
    /// `false`, `0` and `""` are false; everything else is true.
    fn truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Number(n) => *n != 0.0,
            Self::Text(s) => !s.is_empty(),
        }
    }
}

/// The type of a field, for checking expressions before there is a task to evaluate them on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Number,
    Text,
}

/// The fields an expression may use. Additive-only.
pub const FIELDS: &[(&str, Kind)] = &[
    ("task.inPlace", Kind::Bool),
    ("task.isBot", Kind::Bool),
    // The older name of `task.grants`.
    ("task.databases", Kind::Number),
    // How many of the button's plugin's resources the task may use (`grants`).
    ("task.grants", Kind::Number),
    ("task.state", Kind::Text),
    ("agent.kind", Kind::Text),
    ("agent.surface", Kind::Text),
    ("agent.role", Kind::Text),
    ("agent.chat", Kind::Bool),
    ("agent.isShell", Kind::Bool),
    // Where the task is shown: inside a split pane, and whether another task can be opened beside it.
    ("view.inPane", Kind::Bool),
    ("view.canSplit", Kind::Bool),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Gt,
    Lt,
    Ge,
    Le,
}

#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Field(&'static str),
    Literal(Value),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Compare(Box<Expr>, Op, Box<Expr>),
}

/// A parsed expression.
#[derive(Debug, Clone, PartialEq)]
pub struct When(Expr);

/// Why an expression could not be parsed. The text is English: it is a detail for plugin authors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// Character offset where the problem is.
    pub at: usize,
    pub message: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at character {}", self.message, self.at + 1)
    }
}

impl std::error::Error for Error {}

/// Longer expressions are almost certainly a mistake, and a bound keeps parsing cheap.
const MAX_LEN: usize = 512;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Number(f64),
    Text(String),
    Op(&'static str),
    Open,
    Close,
}

fn tokenize(text: &str) -> Result<Vec<(usize, Token)>, Error> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let err = |at: usize, message: &str| Error { at, message: message.into() };
    while i < chars.len() {
        let c = chars[i];
        let start = i;
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '(' || c == ')' {
            out.push((start, if c == '(' { Token::Open } else { Token::Close }));
            i += 1;
        } else if c == '"' || c == '\'' {
            let end = chars[i + 1..].iter().position(|&x| x == c).ok_or_else(|| err(start, "unterminated string"))?;
            out.push((start, Token::Text(chars[i + 1..i + 1 + end].iter().collect())));
            i += end + 2;
        } else if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let number: String = chars[start..i].iter().collect();
            out.push((start, Token::Number(number.parse().map_err(|_| err(start, "bad number"))?)));
        } else if c.is_ascii_alphabetic() {
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.' || chars[i] == '_') {
                i += 1;
            }
            out.push((start, Token::Ident(chars[start..i].iter().collect())));
        } else {
            let two: String = chars[i..chars.len().min(i + 2)].iter().collect();
            let op = ["&&", "||", "==", "!=", ">=", "<="].into_iter().find(|op| two == *op);
            let op = op.or_else(|| ["!", ">", "<"].into_iter().find(|op| c.to_string() == *op));
            let op = op.ok_or_else(|| err(start, &format!("unexpected {c:?}")))?;
            i += op.len();
            out.push((start, Token::Op(op)));
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<(usize, Token)>,
    pos: usize,
    end: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos).map(|(_, t)| t)
    }

    fn at(&self) -> usize {
        self.tokens.get(self.pos).map_or(self.end, |(at, _)| *at)
    }

    fn error<T>(&self, message: &str) -> Result<T, Error> {
        Err(Error { at: self.at(), message: message.into() })
    }

    fn eat(&mut self, op: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Op(o)) if *o == op);
        if found {
            self.pos += 1;
        }
        found
    }

    fn or(&mut self) -> Result<Expr, Error> {
        let mut left = self.and()?;
        while self.eat("||") {
            left = Expr::Or(Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, Error> {
        let mut left = self.unary()?;
        while self.eat("&&") {
            left = Expr::And(Box::new(left), Box::new(self.unary()?));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, Error> {
        if self.eat("!") {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        self.compare()
    }

    fn compare(&mut self) -> Result<Expr, Error> {
        let left = self.primary()?;
        let at = self.at();
        let op = match self.peek() {
            Some(Token::Op("==")) => Op::Eq,
            Some(Token::Op("!=")) => Op::Ne,
            Some(Token::Op(">")) => Op::Gt,
            Some(Token::Op("<")) => Op::Lt,
            Some(Token::Op(">=")) => Op::Ge,
            Some(Token::Op("<=")) => Op::Le,
            _ => return Ok(left),
        };
        self.pos += 1;
        let right = self.primary()?;
        // Checked here, so a button that could never show (a text compared with a number) is a check error
        // for its author rather than a button that silently never appears.
        let (a, b) = (kind_of(&left), kind_of(&right));
        if a != b {
            return Err(Error { at, message: format!("cannot compare {a:?} with {b:?}").to_lowercase() });
        }
        if !matches!(op, Op::Eq | Op::Ne) && a != Kind::Number {
            return Err(Error { at, message: "only numbers can be ordered".into() });
        }
        Ok(Expr::Compare(Box::new(left), op, Box::new(right)))
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        let Some(token) = self.peek().cloned() else { return self.error("expected a value") };
        let expr = match token {
            Token::Open => {
                self.pos += 1;
                let inner = self.or()?;
                if self.peek() != Some(&Token::Close) {
                    return self.error("expected )");
                }
                inner
            }
            Token::Number(n) => Expr::Literal(Value::Number(n)),
            Token::Text(s) => Expr::Literal(Value::Text(s)),
            Token::Ident(name) if name == "true" || name == "false" => Expr::Literal(Value::Bool(name == "true")),
            Token::Ident(name) => match FIELDS.iter().find(|(f, _)| *f == name) {
                Some((field, _)) => Expr::Field(field),
                None => return self.error(&format!("unknown field {name}")),
            },
            Token::Close | Token::Op(_) => return self.error("expected a value"),
        };
        self.pos += 1;
        Ok(expr)
    }
}

/// The type an expression evaluates to: a field's declared kind, a literal's, `Bool` for logic.
fn kind_of(expr: &Expr) -> Kind {
    match expr {
        Expr::Field(name) => FIELDS.iter().find(|(f, _)| f == name).map_or(Kind::Bool, |(_, k)| *k),
        Expr::Literal(Value::Bool(_)) => Kind::Bool,
        Expr::Literal(Value::Number(_)) => Kind::Number,
        Expr::Literal(Value::Text(_)) => Kind::Text,
        Expr::Not(_) | Expr::And(..) | Expr::Or(..) | Expr::Compare(..) => Kind::Bool,
    }
}

impl When {
    pub fn parse(text: &str) -> Result<Self, Error> {
        if text.chars().count() > MAX_LEN {
            return Err(Error { at: MAX_LEN, message: format!("longer than {MAX_LEN} characters") });
        }
        let tokens = tokenize(text)?;
        let mut parser = Parser { tokens, pos: 0, end: text.chars().count() };
        let expr = parser.or()?;
        if parser.pos < parser.tokens.len() {
            return parser.error("unexpected text after the expression");
        }
        Ok(Self(expr))
    }

    /// Evaluates against the values of the fields. A field that is missing from `context` is `false`;
    /// comparing values of different types is `false` (`!=` is `true`); `<` and friends need numbers.
    pub fn eval(&self, context: &HashMap<&str, Value>) -> bool {
        eval(&self.0, context).truthy()
    }
}

fn eval(expr: &Expr, context: &HashMap<&str, Value>) -> Value {
    match expr {
        Expr::Field(name) => context.get(name).cloned().unwrap_or(Value::Bool(false)),
        Expr::Literal(value) => value.clone(),
        Expr::Not(inner) => Value::Bool(!eval(inner, context).truthy()),
        Expr::And(a, b) => Value::Bool(eval(a, context).truthy() && eval(b, context).truthy()),
        Expr::Or(a, b) => Value::Bool(eval(a, context).truthy() || eval(b, context).truthy()),
        Expr::Compare(a, op, b) => {
            let (a, b) = (eval(a, context), eval(b, context));
            Value::Bool(match (op, &a, &b) {
                (Op::Eq, _, _) => a == b,
                (Op::Ne, _, _) => a != b,
                (_, Value::Number(x), Value::Number(y)) => match op {
                    Op::Gt => x > y,
                    Op::Lt => x < y,
                    Op::Ge => x >= y,
                    _ => x <= y,
                },
                _ => false,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value as Json;

    fn context(json: &Json) -> HashMap<&'static str, Value> {
        let mut out = HashMap::new();
        for (name, _) in FIELDS {
            let value = match &json[*name] {
                Json::Bool(b) => Value::Bool(*b),
                Json::Number(n) => Value::Number(n.as_f64().unwrap()),
                Json::String(s) => Value::Text(s.clone()),
                _ => continue,
            };
            out.insert(*name, value);
        }
        out
    }

    /// The cases shared with `app/src/lib/when.ts`.
    #[test]
    fn shared_fixtures() {
        let fixtures: Json = serde_json::from_str(include_str!("../fixtures/when.json")).unwrap();
        for case in fixtures["eval"].as_array().unwrap() {
            let expr = case["expr"].as_str().unwrap();
            let when = When::parse(expr).unwrap_or_else(|e| panic!("{expr}: {e}"));
            assert_eq!(when.eval(&context(&case["context"])), case["result"].as_bool().unwrap(), "{expr}");
        }
        for case in fixtures["errors"].as_array().unwrap() {
            let expr = case["expr"].as_str().unwrap();
            let err = When::parse(expr).expect_err(expr);
            assert_eq!(err.at, case["at"].as_u64().unwrap() as usize, "{expr}: {err}");
        }
    }
}
