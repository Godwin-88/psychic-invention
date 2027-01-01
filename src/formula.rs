//! Formulas that run (GraphAlpha plan GDR1). A small language and nothing more: named inputs, numbers, `lag(name, n)`,
//! + − × ÷ and brackets. A formula is read once into a tree; no text is ever executed. Anything else is "not computable",
//! with the reason, and so is a formula whose input is missing or too short: it never answers 0 for "I do not know".

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::BTreeMap;

const LONGEST: usize = 500;
const DEEPEST: usize = 40;

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Number(f64),
    /// Value of an input `n` days ago.
    Input(String, usize),
    Minus(Box<Node>),
    Two(char, Box<Node>, Box<Node>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Formula {
    root: Node,
    /// Inputs and the oldest day that each is asked for.
    pub inputs: BTreeMap<String, usize>,
}

struct Reader<'a> {
    t: Vec<char>,
    at: usize,
    inputs: BTreeMap<String, usize>,
    text: &'a str,
}

impl Reader<'_> {
    fn skip(&mut self) {
        while self.t.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    fn take(&mut self, any: &[char]) -> Option<char> {
        self.skip();
        let c = *self.t.get(self.at)?;
        any.contains(&c).then(|| { self.at += 1; c })
    }

    fn need(&mut self, c: char) -> Result<(), String> {
        self.take(&[c]).map(|_| ()).ok_or_else(|| self.wrong(&format!("'{c}' is missing")))
    }

    fn wrong(&self, what: &str) -> String {
        format!("not computable: {what} at character {} of \"{}\"", self.at + 1, self.text)
    }

    fn sum(&mut self, depth: usize) -> Result<Node, String> {
        let mut a = self.product(depth)?;
        while let Some(c) = self.take(&['+', '-', '−']) {
            a = Node::Two(if c == '+' { '+' } else { '-' }, Box::new(a), Box::new(self.product(depth)?));
        }
        Ok(a)
    }

    fn product(&mut self, depth: usize) -> Result<Node, String> {
        let mut a = self.one(depth)?;
        while let Some(c) = self.take(&['*', '/', '×', '÷']) {
            a = Node::Two(if matches!(c, '*' | '×') { '*' } else { '/' }, Box::new(a), Box::new(self.one(depth)?));
        }
        Ok(a)
    }

    fn one(&mut self, depth: usize) -> Result<Node, String> {
        if depth >= DEEPEST {
            return Err(self.wrong("too many brackets"));
        }
        if self.take(&['-', '−']).is_some() {
            return Ok(Node::Minus(Box::new(self.one(depth + 1)?)));
        }
        if self.take(&['(']).is_some() {
            let a = self.sum(depth + 1)?;
            self.need(')')?;
            return Ok(a);
        }
        self.skip();
        let from = self.at;
        match self.t.get(self.at) {
            Some(c) if c.is_ascii_digit() || *c == '.' => {
                while self.t.get(self.at).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
                    self.at += 1;
                }
                let s: String = self.t[from..self.at].iter().collect();
                s.parse::<f64>().ok().filter(|v| v.is_finite()).map(Node::Number).ok_or_else(|| self.wrong("this is not a number"))
            }
            Some(c) if c.is_ascii_alphabetic() => {
                while self.t.get(self.at).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') {
                    self.at += 1;
                }
                let name: String = self.t[from..self.at].iter().collect();
                if self.take(&['(']).is_none() {
                    self.inputs.entry(name.clone()).or_insert(0);
                    return Ok(Node::Input(name, 0));
                }
                if name != "lag" {
                    return Err(self.wrong(&format!("the function {name} is not part of the language")));
                }
                let Node::Input(of, 0) = self.one(depth + 1)? else { return Err(self.wrong("lag needs the name of an input")) };
                self.need(',')?;
                let Node::Number(n) = self.one(depth + 1)? else { return Err(self.wrong("lag needs a number of days")) };
                self.need(')')?;
                if n.fract() != 0.0 || !(0.0..=2_520.0).contains(&n) {
                    return Err(self.wrong("a lag is a whole number of days up to 2,520"));
                }
                let d = self.inputs.entry(of.clone()).or_insert(0);
                *d = (*d).max(n as usize);
                Ok(Node::Input(of, n as usize))
            }
            Some(_) => Err(self.wrong("this sign is not part of the language")),
            None => Err(self.wrong("the formula ends too soon")),
        }
    }
}

pub fn read(text: &str) -> Result<Formula, String> {
    if text.trim().is_empty() || text.chars().count() > LONGEST {
        return Err(format!("not computable: a formula has 1 to {LONGEST} characters"));
    }
    let mut r = Reader { t: text.chars().collect(), at: 0, inputs: BTreeMap::new(), text };
    let root = r.sum(0)?;
    r.skip();
    if r.at < r.t.len() {
        return Err(r.wrong("this is not part of the language"));
    }
    Ok(Formula { root, inputs: r.inputs })
}

/// The value now. Each input is its history, oldest first.
pub fn value(f: &Formula, inputs: &BTreeMap<String, Vec<f64>>) -> Result<f64, String> {
    for (name, back) in &f.inputs {
        let v = inputs.get(name).ok_or_else(|| format!("no value for {name}"))?;
        if v.len() <= *back {
            return Err(format!("{name}: {} days known, {} needed", v.len(), back + 1));
        }
    }
    fn go(n: &Node, x: &BTreeMap<String, Vec<f64>>) -> Result<f64, String> {
        let v = match n {
            Node::Number(v) => *v,
            Node::Input(name, back) => x[name][x[name].len() - 1 - back],
            Node::Minus(a) => -go(a, x)?,
            Node::Two(op, a, b) => {
                let (a, b) = (go(a, x)?, go(b, x)?);
                match op {
                    '+' => a + b,
                    '-' => a - b,
                    '*' => a * b,
                    _ if b == 0.0 => return Err("division by zero".into()),
                    _ => a / b,
                }
            }
        };
        if v.is_finite() { Ok(v) } else { Err("a value is not a finite number".into()) }
    }
    go(&f.root, inputs)
}

/// Inputs of a formula and the oldest day each is asked for; an error says why it is not computable.
#[pyfunction]
pub fn formula_inputs(text: &str) -> PyResult<BTreeMap<String, usize>> {
    read(text).map(|f| f.inputs).map_err(PyValueError::new_err)
}

/// The value of a formula now; each input is its history, oldest first.
#[pyfunction]
pub fn formula_value(text: &str, inputs: BTreeMap<String, Vec<f64>>) -> PyResult<f64> {
    read(text).and_then(|f| value(&f, &inputs)).map_err(PyValueError::new_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, price: &[f64]) -> Result<f64, String> {
        value(&read(text)?, &BTreeMap::from([("price".to_string(), price.to_vec()), ("vol".to_string(), vec![0.2])]))
    }

    #[test]
    fn a_rule_gives_its_number() {
        let p: Vec<f64> = (0..=20).map(|i| 500.0 - 0.8 * i as f64).collect(); // 500 twenty days ago, 484 now
        assert!((at("price / lag(price, 20) - 1", &p).unwrap() + 0.032).abs() < 1e-15);
        assert_eq!(at("2 + 3 * 4 - 10 / 5", &p).unwrap(), 12.0);
        assert_eq!(at("-(2 − 5) × 2 ÷ 4", &p).unwrap(), 1.5);
        assert_eq!(at("8 / 4 / 2 - 3 - 4", &p).unwrap(), -6.0); // from left to right
        assert!((at("(price / lag(price, 20) - 1) / vol", &p).unwrap() + 0.16).abs() < 1e-14);
        assert_eq!(read("lag(price, 5) + lag(price, 20)").unwrap().inputs["price"], 20);
    }

    #[test]
    fn anything_else_is_not_computable_and_nothing_is_run() {
        for t in ["__import__('os').system('ls')", "exp(price)", "price ** 2", "price; 1", "lag(price, x)", "lag(price, -1)", "lag(2, 3)", "price +", "(price", "1.2.3", "", "σ √ T", "lag(price, 1.5)"] {
            assert!(read(t).unwrap_err().starts_with("not computable"), "{t}");
        }
        assert!(read(&"(".repeat(100)).is_err() && read(&"-".repeat(400)).is_err() && read(&"1+".repeat(400)).is_err());
    }

    #[test]
    fn what_is_not_known_is_an_error_and_never_a_zero() {
        assert!(at("price / lag(price, 20)", &[1.0; 20]).unwrap_err().contains("20 days known, 21 needed"));
        assert!(at("volume", &[1.0]).unwrap_err().contains("no value"));
        assert!(at("1 / (price - price)", &[1.0]).unwrap_err().contains("zero"));
        assert!(at("price", &[f64::NAN]).is_err());
    }
}
