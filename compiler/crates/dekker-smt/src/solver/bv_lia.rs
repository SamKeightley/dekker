#![forbid(unsafe_code)]

//! Builtin SMT-LIB2 parser and QF_BV / QF_LIA / QF_BOOL CDCL(T) solver engine.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use super::rat::{format_smt_int, LiaSolveResult, LinConstraintKind, NamedLinConstraint, Rat};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SmtAnswer {
    Unsat,
    Sat,
    Unknown,
}

#[cfg(test)]
pub(crate) fn interpret_smt2(script: &str) -> SmtAnswer {
    interpret_smt2_with_model(script).0
}

#[cfg(test)]
pub(crate) fn interpret_smt2_with_model(
    script: &str,
) -> (SmtAnswer, Option<BTreeMap<String, String>>) {
    interpret_smt2_with_model_deadline(script, None)
}

pub(crate) fn interpret_smt2_with_model_deadline(
    script: &str,
    deadline: Option<Instant>,
) -> (SmtAnswer, Option<BTreeMap<String, String>>) {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return (SmtAnswer::Unknown, None);
    }
    let Some(parsed) = parse_smt_script(script) else {
        if let Ok(commands) = super::sexpr::parse(script) {
            if super::uf::has_qf_uf_logic(&commands) {
                return match super::uf::solve_commands_with_deadline(
                    &commands,
                    MAX_CDCL_CONFLICTS,
                    deadline,
                ) {
                    super::Result::Sat(model) => (SmtAnswer::Sat, Some(model.values)),
                    super::Result::Unsat => (SmtAnswer::Unsat, None),
                    super::Result::Unknown => (SmtAnswer::Unknown, None),
                };
            }
        }
        return (SmtAnswer::Unknown, None);
    };
    if !parsed.saw_check_sat {
        return (SmtAnswer::Unknown, None);
    }
    if super::is_pure_boolean(&parsed) {
        return match super::solve_boolean_with_deadline(&parsed, MAX_CDCL_CONFLICTS, deadline) {
            super::Result::Sat(model) => (SmtAnswer::Sat, Some(model.values)),
            super::Result::Unsat => (SmtAnswer::Unsat, None),
            super::Result::Unknown => (SmtAnswer::Unknown, None),
        };
    }
    solve_parsed_with_model_deadline(&parsed, MAX_CDCL_CONFLICTS, deadline)
}

// ---------------------------------------------------------------------------
// Builtin SMT-LIB2 solver (parser + QF_BV bit-blast/CDCL + QF_LIA CDCL(T))
// ---------------------------------------------------------------------------

const MAX_BV_WIDTH: u32 = 256;
const MAX_SAT_VARS: usize = 250_000;
const MAX_SAT_CLAUSES: usize = 1_000_000;
const MAX_CDCL_CONFLICTS: usize = 100_000;
const MAX_PARSE_DEPTH: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Sexp {
    Atom(String),
    List(Vec<Sexp>),
}

impl Sexp {
    fn atom(&self) -> Option<&str> {
        match self {
            Self::Atom(s) => Some(s.as_str()),
            Self::List(_) => None,
        }
    }

    fn list(&self) -> Option<&[Sexp]> {
        match self {
            Self::List(xs) => Some(xs.as_slice()),
            Self::Atom(_) => None,
        }
    }
}

struct SexpParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> SexpParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn parse_all(&mut self) -> Option<Vec<Sexp>> {
        let mut out = Vec::new();
        loop {
            self.skip_ws_and_comments();
            if self.pos >= self.bytes.len() {
                return Some(out);
            }
            out.push(self.parse_sexp(0)?);
        }
    }

    fn parse_sexp(&mut self, depth: usize) -> Option<Sexp> {
        if depth > MAX_PARSE_DEPTH {
            return None;
        }
        self.skip_ws_and_comments();
        if self.pos >= self.bytes.len() {
            return None;
        }
        match self.bytes[self.pos] {
            b'(' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_ws_and_comments();
                    if self.pos >= self.bytes.len() {
                        return None;
                    }
                    if self.bytes[self.pos] == b')' {
                        self.pos += 1;
                        return Some(Sexp::List(items));
                    }
                    items.push(self.parse_sexp(depth + 1)?);
                }
            }
            b')' => None,
            b'|' => self.parse_quoted_symbol().map(Sexp::Atom),
            b'"' => self.parse_string().map(Sexp::Atom),
            _ => self.parse_atom().map(Sexp::Atom),
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b';' {
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            break;
        }
    }

    fn parse_quoted_symbol(&mut self) -> Option<String> {
        self.pos += 1;
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos] != b'|' {
            if self.bytes[self.pos] == b'\\' {
                return None;
            }
            self.pos += 1;
        }
        if self.pos >= self.bytes.len() {
            return None;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .to_string();
        self.pos += 1;
        Some(s)
    }

    fn parse_string(&mut self) -> Option<String> {
        self.pos += 1;
        let mut out = String::from("\"");
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                if self.pos < self.bytes.len() && self.bytes[self.pos] == b'"' {
                    out.push('"');
                    self.pos += 1;
                    continue;
                }
                out.push('"');
                return Some(out);
            }
            out.push(b as char);
        }
        None
    }

    fn parse_atom(&mut self) -> Option<String> {
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace()
                || b == b'('
                || b == b')'
                || b == b';'
                || b == b'"'
                || b == b'|'
            {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()
            .map(|s| s.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    Bool,
    Int,
    BitVec(u32),
}

#[derive(Debug, Clone)]
pub(super) struct DefineFun {
    pub(super) sort: Sort,
    pub(super) body: Sexp,
    pub(super) params: Vec<(String, Sort)>,
}

pub(super) struct ParsedScript {
    pub(super) logic: Option<String>,
    pub(super) decls: BTreeMap<String, Sort>,
    pub(super) defs: BTreeMap<String, DefineFun>,
    pub(super) asserts: Vec<Sexp>,
    pub(super) saw_check_sat: bool,
}

pub(super) fn parse_smt_script(src: &str) -> Option<ParsedScript> {
    let mut parser = SexpParser::new(src);
    let commands = parser.parse_all()?;
    let mut script = ParsedScript {
        logic: None,
        decls: BTreeMap::new(),
        defs: BTreeMap::new(),
        asserts: Vec::new(),
        saw_check_sat: false,
    };
    for cmd in commands {
        let list = cmd.list()?;
        let head = list.first()?.atom()?;
        match head {
            "set-logic" => {
                script.logic = Some(list.get(1)?.atom()?.to_string());
            }
            "set-info" | "set-option" | "exit" => {}
            "declare-const" => {
                let name = list.get(1)?.atom()?.to_string();
                let sort = parse_sort(list.get(2)?)?;
                if script.decls.contains_key(&name) || script.defs.contains_key(&name) {
                    return None;
                }
                script.decls.insert(name, sort);
            }
            "declare-fun" => {
                let name = list.get(1)?.atom()?.to_string();
                let args = list.get(2)?.list()?;
                if !args.is_empty() {
                    return None;
                }
                let sort = parse_sort(list.get(3)?)?;
                if script.decls.contains_key(&name) || script.defs.contains_key(&name) {
                    return None;
                }
                script.decls.insert(name, sort);
            }
            "define-fun" => {
                let name = list.get(1)?.atom()?.to_string();
                let args = list.get(2)?.list()?;
                let mut params = Vec::new();
                let mut param_names = BTreeSet::new();
                for arg in args {
                    let pair = arg.list()?;
                    if pair.len() != 2 {
                        return None;
                    }
                    let pname = pair[0].atom()?.to_string();
                    if !param_names.insert(pname.clone()) {
                        return None;
                    }
                    params.push((pname, parse_sort(&pair[1])?));
                }
                let sort = parse_sort(list.get(3)?)?;
                let body = list.get(4)?.clone();
                if script.decls.contains_key(&name) || script.defs.contains_key(&name) {
                    return None;
                }
                script.defs.insert(name, DefineFun { sort, body, params });
            }
            "assert" => {
                script.asserts.push(list.get(1)?.clone());
            }
            "check-sat" => {
                script.saw_check_sat = true;
            }
            "reset" | "reset-assertions" => {
                script.asserts.clear();
                if head == "reset" {
                    script.decls.clear();
                    script.defs.clear();
                    script.logic = None;
                    script.saw_check_sat = false;
                }
            }
            _ => return None,
        }
    }
    Some(script)
}

fn parse_sort(sexp: &Sexp) -> Option<Sort> {
    if let Some(a) = sexp.atom() {
        return match a {
            "Bool" => Some(Sort::Bool),
            "Int" => Some(Sort::Int),
            _ => None,
        };
    }
    let list = sexp.list()?;
    if list.len() == 3 && list[0].atom() == Some("_") && list[1].atom() == Some("BitVec") {
        let n: u32 = list[2].atom()?.parse().ok()?;
        if n == 0 || n > MAX_BV_WIDTH {
            return None;
        }
        return Some(Sort::BitVec(n));
    }
    None
}

#[allow(dead_code)]
pub(super) fn solve_parsed_with_model(
    script: &ParsedScript,
    max_decisions: usize,
) -> (SmtAnswer, Option<BTreeMap<String, String>>) {
    solve_parsed_with_model_deadline(script, max_decisions, None)
}

pub(super) fn solve_parsed_with_model_deadline(
    script: &ParsedScript,
    max_decisions: usize,
    deadline: Option<Instant>,
) -> (SmtAnswer, Option<BTreeMap<String, String>>) {
    if !script.saw_check_sat
        || max_decisions == 0
        || deadline.is_some_and(|dl| Instant::now() >= dl)
    {
        return (SmtAnswer::Unknown, None);
    }
    let logic = script.logic.as_deref().unwrap_or("");
    match logic {
        "QF_BV" => solve_qf_bv_with_model(script, max_decisions, deadline),
        "QF_LIA" => solve_qf_lia_with_model(script, max_decisions, deadline),
        "QF_UF" | "QF_BOOL" | "QF_UF_BOOL" => {
            (solve_qf_bool(script, max_decisions, deadline), None)
        }
        "" => {
            let mut has_bv = false;
            let mut has_int = false;
            for sort in script
                .decls
                .values()
                .chain(script.defs.values().map(|d| &d.sort))
            {
                match sort {
                    Sort::BitVec(_) => has_bv = true,
                    Sort::Int => has_int = true,
                    Sort::Bool => {}
                }
            }
            if has_bv && has_int {
                (SmtAnswer::Unknown, None)
            } else if has_bv {
                solve_qf_bv_with_model(script, max_decisions, deadline)
            } else if has_int {
                solve_qf_lia_with_model(script, max_decisions, deadline)
            } else {
                (solve_qf_bool(script, max_decisions, deadline), None)
            }
        }
        _ => (SmtAnswer::Unknown, None),
    }
}

#[cfg(test)]
pub(super) fn solve_smt_script_with_limit(src: &str, max_decisions: usize) -> SmtAnswer {
    let Some(script) = parse_smt_script(src) else {
        if let Ok(commands) = super::sexpr::parse(src) {
            if super::uf::has_qf_uf_logic(&commands) {
                return match super::uf::solve_commands(&commands, max_decisions) {
                    super::Result::Sat(_) => SmtAnswer::Sat,
                    super::Result::Unsat => SmtAnswer::Unsat,
                    super::Result::Unknown => SmtAnswer::Unknown,
                };
            }
        }
        return SmtAnswer::Unknown;
    };
    solve_parsed_with_model_deadline(&script, max_decisions, None).0
}

#[cfg(test)]
pub(super) fn smt_model_with_limit(
    src: &str,
    max_decisions: usize,
) -> Option<BTreeMap<String, String>> {
    let script = parse_smt_script(src)?;
    solve_parsed_with_model_deadline(&script, max_decisions, None).1
}

// ---------------------------------------------------------------------------
// QF_BOOL
// ---------------------------------------------------------------------------

fn solve_qf_bool(
    script: &ParsedScript,
    max_decisions: usize,
    deadline: Option<Instant>,
) -> SmtAnswer {
    for sort in script
        .decls
        .values()
        .chain(script.defs.values().map(|d| &d.sort))
    {
        if *sort != Sort::Bool {
            return SmtAnswer::Unknown;
        }
    }
    let mut env = BoolEnv::new(&script.decls, &script.defs);
    let mut formula = BoolForm::True;
    for a in &script.asserts {
        let Some(f) = env.elab(a) else {
            return SmtAnswer::Unknown;
        };
        formula = BoolForm::And(vec![formula, f]);
    }
    sat_bool_formula(&formula, max_decisions, deadline)
}

pub(super) struct BoolEnv<'a> {
    pub(super) decls: &'a BTreeMap<String, Sort>,
    pub(super) defs: &'a BTreeMap<String, DefineFun>,
    pub(super) expanding: BTreeSet<String>,
    pub(super) locals: BTreeMap<String, BoolForm>,
}

#[derive(Debug, Clone)]
pub(super) enum BoolForm {
    True,
    False,
    Var(String),
    Not(Box<BoolForm>),
    And(Vec<BoolForm>),
    Or(Vec<BoolForm>),
    Imp(Box<BoolForm>, Box<BoolForm>),
    Eq(Box<BoolForm>, Box<BoolForm>),
    Ite(Box<BoolForm>, Box<BoolForm>, Box<BoolForm>),
}

impl<'a> BoolEnv<'a> {
    pub(super) fn new(
        decls: &'a BTreeMap<String, Sort>,
        defs: &'a BTreeMap<String, DefineFun>,
    ) -> Self {
        Self {
            decls,
            defs,
            expanding: BTreeSet::new(),
            locals: BTreeMap::new(),
        }
    }

    pub(super) fn elab(&mut self, sexp: &Sexp) -> Option<BoolForm> {
        if let Some(a) = sexp.atom() {
            return match a {
                "true" => Some(BoolForm::True),
                "false" => Some(BoolForm::False),
                name => {
                    if let Some(local) = self.locals.get(name) {
                        return Some(local.clone());
                    }
                    if let Some(def) = self.defs.get(name) {
                        if def.sort != Sort::Bool || !def.params.is_empty() {
                            return None;
                        }
                        if !self.expanding.insert(name.to_string()) {
                            return None;
                        }
                        let body = def.body.clone();
                        let saved_locals = std::mem::take(&mut self.locals);
                        let out = self.elab(&body);
                        self.locals = saved_locals;
                        self.expanding.remove(name);
                        return out;
                    }
                    match self.decls.get(name) {
                        Some(Sort::Bool) => Some(BoolForm::Var(name.to_string())),
                        _ => None,
                    }
                }
            };
        }
        let list = sexp.list()?;
        if list.is_empty() {
            return None;
        }
        if list[0].atom() == Some("let") {
            return self.elab_let(list);
        }
        let op = list[0].atom()?;
        if let Some(def) = self.defs.get(op) {
            if !def.params.is_empty() {
                if def.sort != Sort::Bool || def.params.len() != list.len() - 1 {
                    return None;
                }
                let params = def.params.clone();
                let body = def.body.clone();
                let mut call_locals = BTreeMap::new();
                for ((pname, psort), arg) in params.iter().zip(&list[1..]) {
                    if *psort != Sort::Bool {
                        return None;
                    }
                    call_locals.insert(pname.clone(), self.elab(arg)?);
                }
                if !self.expanding.insert(op.to_string()) {
                    return None;
                }
                let saved_locals = std::mem::replace(&mut self.locals, call_locals);
                let out = self.elab(&body);
                self.locals = saved_locals;
                self.expanding.remove(op);
                return out;
            }
        }
        match op {
            "not" if list.len() == 2 => Some(BoolForm::Not(Box::new(self.elab(&list[1])?))),
            "and" => {
                let mut xs = Vec::new();
                for x in &list[1..] {
                    xs.push(self.elab(x)?);
                }
                Some(BoolForm::And(xs))
            }
            "or" => {
                let mut xs = Vec::new();
                for x in &list[1..] {
                    xs.push(self.elab(x)?);
                }
                Some(BoolForm::Or(xs))
            }
            "=>" if list.len() >= 3 => {
                let mut acc = self.elab(list.last()?)?;
                for x in list[1..list.len() - 1].iter().rev() {
                    acc = BoolForm::Imp(Box::new(self.elab(x)?), Box::new(acc));
                }
                Some(acc)
            }
            "xor" if list.len() >= 3 => {
                let mut acc = self.elab(&list[1])?;
                for x in &list[2..] {
                    let rhs = self.elab(x)?;
                    acc = BoolForm::And(vec![
                        BoolForm::Or(vec![acc.clone(), rhs.clone()]),
                        BoolForm::Not(Box::new(BoolForm::And(vec![acc, rhs]))),
                    ]);
                }
                Some(acc)
            }
            "=" if list.len() >= 3 => {
                let first = self.elab(&list[1])?;
                let mut parts = Vec::new();
                for x in &list[2..] {
                    parts.push(BoolForm::Eq(
                        Box::new(first.clone()),
                        Box::new(self.elab(x)?),
                    ));
                }
                Some(BoolForm::And(parts))
            }
            "distinct" if list.len() >= 3 => {
                let mut items = Vec::with_capacity(list.len() - 1);
                for x in &list[1..] {
                    items.push(self.elab(x)?);
                }
                let mut parts = Vec::new();
                for i in 0..items.len() {
                    for j in (i + 1)..items.len() {
                        parts.push(BoolForm::Not(Box::new(BoolForm::Eq(
                            Box::new(items[i].clone()),
                            Box::new(items[j].clone()),
                        ))));
                    }
                }
                Some(BoolForm::And(parts))
            }
            "ite" if list.len() == 4 => Some(BoolForm::Ite(
                Box::new(self.elab(&list[1])?),
                Box::new(self.elab(&list[2])?),
                Box::new(self.elab(&list[3])?),
            )),
            _ => None,
        }
    }

    fn elab_let(&mut self, list: &[Sexp]) -> Option<BoolForm> {
        if list.len() != 3 {
            return None;
        }
        let binds = list[1].list()?;
        if binds.is_empty() {
            return None;
        }
        // Parallel SMT-LIB2 `let`: evaluate all RHS expressions in the outer scope first.
        let mut evaluated = Vec::with_capacity(binds.len());
        let mut seen = BTreeSet::new();
        for b in binds {
            let pair = b.list()?;
            if pair.len() != 2 {
                return None;
            }
            let name = pair[0].atom()?.to_string();
            if !seen.insert(name.clone()) {
                return None;
            }
            let val = self.elab(&pair[1])?;
            evaluated.push((name, val));
        }
        let mut next_locals = self.locals.clone();
        for (name, val) in evaluated {
            next_locals.insert(name, val);
        }
        let saved = std::mem::replace(&mut self.locals, next_locals);
        let out = self.elab(&list[2]);
        self.locals = saved;
        out
    }
}

fn sat_bool_formula(
    formula: &BoolForm,
    max_decisions: usize,
    deadline: Option<Instant>,
) -> SmtAnswer {
    let mut blaster = SatBlaster::new();
    let Some(lit) = blast_bool_form(formula, &mut blaster) else {
        return SmtAnswer::Unknown;
    };
    match lit {
        BlastLit::Const(true) => SmtAnswer::Sat,
        BlastLit::Const(false) => SmtAnswer::Unsat,
        BlastLit::Lit(l) => {
            if !blaster.add_clause(vec![l]) {
                return SmtAnswer::Unknown;
            }
            blaster.solve_with_limit(max_decisions, deadline)
        }
    }
}

fn blast_bool_form(form: &BoolForm, sat: &mut SatBlaster) -> Option<BlastLit> {
    match form {
        BoolForm::True => Some(BlastLit::Const(true)),
        BoolForm::False => Some(BlastLit::Const(false)),
        BoolForm::Var(v) => Some(BlastLit::Lit(sat.bool_var(v)?)),
        BoolForm::Not(x) => Some(blast_bool_form(x, sat)?.negate()),
        BoolForm::And(xs) => {
            let mut acc = BlastLit::Const(true);
            for x in xs {
                let rhs = blast_bool_form(x, sat)?;
                acc = sat.blast_and(acc, rhs)?;
            }
            Some(acc)
        }
        BoolForm::Or(xs) => {
            let mut acc = BlastLit::Const(false);
            for x in xs {
                let rhs = blast_bool_form(x, sat)?;
                acc = sat.blast_or(acc, rhs)?;
            }
            Some(acc)
        }
        BoolForm::Imp(a, b) => {
            let na = blast_bool_form(a, sat)?.negate();
            let rhs = blast_bool_form(b, sat)?;
            sat.blast_or(na, rhs)
        }
        BoolForm::Eq(a, b) => {
            let la = blast_bool_form(a, sat)?;
            let lb = blast_bool_form(b, sat)?;
            sat.blast_eq_lit(la, lb)
        }
        BoolForm::Ite(c, t, e) => {
            let lc = blast_bool_form(c, sat)?;
            let lt = blast_bool_form(t, sat)?;
            let le = blast_bool_form(e, sat)?;
            sat.blast_ite(lc, lt, le)
        }
    }
}

// ---------------------------------------------------------------------------
// QF_BV (up to 256-bit, arbitrary-width LSB-first bit-slices, CnfSolver CDCL)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum BvTerm {
    Const { width: u32, bits: Vec<bool> },
    Var { width: u32, name: String },
    Not(Box<BvTerm>),
    And(Box<BvTerm>, Box<BvTerm>),
    Or(Box<BvTerm>, Box<BvTerm>),
    Xor(Box<BvTerm>, Box<BvTerm>),
    Neg(Box<BvTerm>),
    Add(Box<BvTerm>, Box<BvTerm>),
    Sub(Box<BvTerm>, Box<BvTerm>),
    Mul(Box<BvTerm>, Box<BvTerm>),
    ZeroExtend { extra: u32, arg: Box<BvTerm> },
    SignExtend { extra: u32, arg: Box<BvTerm> },
    Extract { hi: u32, lo: u32, arg: Box<BvTerm> },
    Repeat { count: u32, arg: Box<BvTerm> },
    RotateLeft { amount: u32, arg: Box<BvTerm> },
    RotateRight { amount: u32, arg: Box<BvTerm> },
    Concat(Box<BvTerm>, Box<BvTerm>),
    Ite(Box<BvBool>, Box<BvTerm>, Box<BvTerm>),
    Shl(Box<BvTerm>, Box<BvTerm>),
    Lshr(Box<BvTerm>, Box<BvTerm>),
    Ashr(Box<BvTerm>, Box<BvTerm>),
    Udiv(Box<BvTerm>, Box<BvTerm>),
    Urem(Box<BvTerm>, Box<BvTerm>),
    Sdiv(Box<BvTerm>, Box<BvTerm>),
    Srem(Box<BvTerm>, Box<BvTerm>),
    Smod(Box<BvTerm>, Box<BvTerm>),
}

impl BvTerm {
    fn width(&self) -> u32 {
        match self {
            Self::Const { width, .. } | Self::Var { width, .. } => *width,
            Self::ZeroExtend { extra, arg } | Self::SignExtend { extra, arg } => {
                arg.width() + extra
            }
            Self::Repeat { count, arg } => arg.width() * count,
            Self::Not(a)
            | Self::Neg(a)
            | Self::RotateLeft { arg: a, .. }
            | Self::RotateRight { arg: a, .. } => a.width(),
            Self::And(a, _)
            | Self::Or(a, _)
            | Self::Xor(a, _)
            | Self::Add(a, _)
            | Self::Sub(a, _)
            | Self::Mul(a, _)
            | Self::Shl(a, _)
            | Self::Lshr(a, _)
            | Self::Ashr(a, _)
            | Self::Udiv(a, _)
            | Self::Urem(a, _)
            | Self::Sdiv(a, _)
            | Self::Srem(a, _)
            | Self::Smod(a, _)
            | Self::Ite(_, a, _) => a.width(),
            Self::Extract { hi, lo, .. } => hi - lo + 1,
            Self::Concat(a, b) => a.width() + b.width(),
        }
    }

    fn is_const(&self) -> bool {
        matches!(self, Self::Const { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum BvBool {
    True,
    False,
    Var(String),
    Not(Box<BvBool>),
    And(Vec<BvBool>),
    Or(Vec<BvBool>),
    Imp(Box<BvBool>, Box<BvBool>),
    EqBool(Box<BvBool>, Box<BvBool>),
    EqBv(Box<BvTerm>, Box<BvTerm>),
    Ult(Box<BvTerm>, Box<BvTerm>),
    Ule(Box<BvTerm>, Box<BvTerm>),
    Ugt(Box<BvTerm>, Box<BvTerm>),
    Uge(Box<BvTerm>, Box<BvTerm>),
    Slt(Box<BvTerm>, Box<BvTerm>),
    Sle(Box<BvTerm>, Box<BvTerm>),
    Sgt(Box<BvTerm>, Box<BvTerm>),
    Sge(Box<BvTerm>, Box<BvTerm>),
    Ite(Box<BvBool>, Box<BvBool>, Box<BvBool>),
}

#[derive(Clone)]
enum BvLocal {
    Bool(BvBool),
    Bv(BvTerm),
}

struct BvEnv<'a> {
    decls: &'a BTreeMap<String, Sort>,
    defs: &'a BTreeMap<String, DefineFun>,
    expanding: BTreeSet<String>,
    locals: BTreeMap<String, BvLocal>,
}

fn solve_qf_bv_with_model(
    script: &ParsedScript,
    max_decisions: usize,
    deadline: Option<Instant>,
) -> (SmtAnswer, Option<BTreeMap<String, String>>) {
    if max_decisions == 0 || deadline.is_some_and(|dl| Instant::now() >= dl) {
        return (SmtAnswer::Unknown, None);
    }
    for sort in script
        .decls
        .values()
        .chain(script.defs.values().map(|d| &d.sort))
    {
        if !matches!(sort, Sort::Bool | Sort::BitVec(_)) {
            return (SmtAnswer::Unknown, None);
        }
    }
    let mut env = BvEnv {
        decls: &script.decls,
        defs: &script.defs,
        expanding: BTreeSet::new(),
        locals: BTreeMap::new(),
    };
    let mut asserts = Vec::with_capacity(script.asserts.len());
    for a in &script.asserts {
        if deadline.is_some_and(|dl| Instant::now() >= dl) {
            return (SmtAnswer::Unknown, None);
        }
        let Some(f) = env.elab_bool(a) else {
            return (SmtAnswer::Unknown, None);
        };
        asserts.push(f);
    }
    let raw_formula = BvBool::And(asserts);
    let folded_formula = fold_bv_bool(&raw_formula);
    if max_decisions >= 2 {
        if let Some(fast_unsat) = try_fast_qf_bv_unsat(&folded_formula, max_decisions, deadline) {
            if fast_unsat {
                return (SmtAnswer::Unsat, None);
            }
        }
    }
    blast_solve_bv_with_model(
        &folded_formula,
        &raw_formula,
        script,
        max_decisions,
        deadline,
    )
}

/// Sound over-approximating `QF_BV` fast-path for `UNSAT`:
/// 1. Propagates top-level Boolean unit assignments (`reach_bN`, `not(u_call)`, etc.)
///    to a fixpoint and simplifies the formula.
/// 2. Substitutes top-level unit `(= var1 var2)` / `(= var const)` equalities so
///    guard terms and goal terms (`lhs`/`rhs`) align structurally for carry-bit CSE.
/// 3. Abstracts expensive wide (`> 16`-bit) non-linear `bvmul`/`bvudiv`/`bvurem`/
///    `bvsdiv`/`bvsrem`/`bvsmod` subterms (where both operands are non-constant) into
///    congruence-shared uninterpreted variables.
/// 4. Stage 1a: Attempts a sound `QF_BV -> QF_LIA` linear arithmetic abstraction
///    (first on the grounded-conjunct slice excluding ungrounded symbolic guards such
///    as `loop_back_*`/`prev_reach_*`, then on the full abstracted formula) via
///    Octagon + Dual Simplex CDCL(T). Proves multi-term 64-bit modular sums like
///    `(a + (r - t)) + t <= MAX` in `< 1 ms`.
/// 5. Stage 1b: Falls back to bounded bit-blasting on the abstracted `QF_BV` formula.
///
/// Soundness: every model of `formula` satisfies all abstractions and supersets of
/// every conjunct slice, so `UNSAT` in any stage mathematically implies `formula == UNSAT`.
/// If all fast stages return `SAT` or `UNKNOWN`, callers fall back to exact bit-blasting.
fn try_fast_qf_bv_unsat(
    folded_formula: &BvBool,
    max_decisions: usize,
    deadline: Option<Instant>,
) -> Option<bool> {
    let propagated = match propagate_top_level_bool_units(folded_formula) {
        BoolUnitProp::Unsat => return Some(true),
        BoolUnitProp::Simplified(f) => f,
    };
    if propagated == BvBool::False {
        return Some(true);
    }

    let mut bv_var_eq: BTreeMap<String, String> = BTreeMap::new();
    let mut bv_const_eq: BTreeMap<String, Vec<bool>> = BTreeMap::new();
    collect_top_level_bv_unit_eqs(&propagated, &mut bv_var_eq, &mut bv_const_eq);

    let has_nonlin = bv_bool_has_wide_nonlinear(&propagated);
    let has_wide_arith = bv_bool_has_wide_linear_arith(&propagated);
    let did_prop = propagated != *folded_formula;
    if !did_prop && bv_var_eq.is_empty() && bv_const_eq.is_empty() && !has_nonlin && !has_wide_arith
    {
        return None;
    }

    let mut nl_map: BTreeMap<BvTerm, String> = BTreeMap::new();
    let mut nl_next: usize = 0;
    let abstracted = fold_bv_bool(&subst_and_abstract_bv_bool(
        &propagated,
        &bv_var_eq,
        &bv_const_eq,
        &mut nl_map,
        &mut nl_next,
    ));
    if abstracted == BvBool::False {
        return Some(true);
    }

    if has_wide_arith {
        if let Some(grounded) = slice_grounded_conjuncts(&abstracted) {
            if try_fast_qf_bv_unsat_via_lia(&grounded, max_decisions.min(2_000), deadline) {
                return Some(true);
            }
        }
        if try_fast_qf_bv_unsat_via_lia(&abstracted, max_decisions.min(1_000), deadline) {
            return Some(true);
        }
    }

    if !did_prop && bv_var_eq.is_empty() && bv_const_eq.is_empty() && !has_nonlin {
        return None;
    }

    let mut blaster = SatBlaster::new();
    let lit = blast_bv_bool(&abstracted, &mut blaster, deadline)?;
    match lit {
        BlastLit::Const(false) => Some(true),
        BlastLit::Const(true) => Some(false),
        BlastLit::Lit(l) => {
            if !blaster.add_clause(vec![l]) {
                return None;
            }
            let mut rem_fuel = max_decisions.min(4_000);
            let (answer, _) = blaster.solve_model_with_budget(&mut rem_fuel, deadline);
            Some(answer == SmtAnswer::Unsat)
        }
    }
}

enum BoolUnitProp {
    Unsat,
    Simplified(BvBool),
}

fn eval_bool_under_units(form: &BvBool, units: &BTreeMap<String, bool>) -> Option<bool> {
    match form {
        BvBool::True => Some(true),
        BvBool::False => Some(false),
        BvBool::Var(name) => units.get(name).copied(),
        BvBool::Not(x) => eval_bool_under_units(x, units).map(|b| !b),
        BvBool::And(xs) => {
            let mut all_true = true;
            for x in xs {
                match eval_bool_under_units(x, units) {
                    Some(false) => return Some(false),
                    Some(true) => {}
                    None => all_true = false,
                }
            }
            if all_true {
                Some(true)
            } else {
                None
            }
        }
        BvBool::Or(xs) => {
            let mut all_false = true;
            for x in xs {
                match eval_bool_under_units(x, units) {
                    Some(true) => return Some(true),
                    Some(false) => {}
                    None => all_false = false,
                }
            }
            if all_false {
                Some(false)
            } else {
                None
            }
        }
        BvBool::Imp(a, b) => match (
            eval_bool_under_units(a, units),
            eval_bool_under_units(b, units),
        ) {
            (Some(false), _) | (_, Some(true)) => Some(true),
            (Some(true), Some(false)) => Some(false),
            _ => None,
        },
        BvBool::EqBool(a, b) => {
            let va = eval_bool_under_units(a, units)?;
            let vb = eval_bool_under_units(b, units)?;
            Some(va == vb)
        }
        BvBool::Ite(c, t, e) => match eval_bool_under_units(c, units)? {
            true => eval_bool_under_units(t, units),
            false => eval_bool_under_units(e, units),
        },
        _ => None,
    }
}

fn assign_bool_unit(units: &mut BTreeMap<String, bool>, name: &str, val: bool) -> bool {
    if let Some(&prev) = units.get(name) {
        return prev == val;
    }
    units.insert(name.to_string(), val);
    true
}

fn assert_bv_bool_polarity(
    form: &BvBool,
    want_true: bool,
    units: &mut BTreeMap<String, bool>,
) -> bool {
    match (form, want_true) {
        (BvBool::True, true) | (BvBool::False, false) => true,
        (BvBool::True, false) | (BvBool::False, true) => false,
        (BvBool::Var(name), val) => assign_bool_unit(units, name, val),
        (BvBool::Not(x), val) => assert_bv_bool_polarity(x, !val, units),
        (BvBool::And(xs), true) => xs.iter().all(|x| assert_bv_bool_polarity(x, true, units)),
        (BvBool::Or(xs), false) => xs.iter().all(|x| assert_bv_bool_polarity(x, false, units)),
        (BvBool::Or(xs), true) => {
            let mut unknown_idx = None;
            let mut unknown_count = 0usize;
            for (i, x) in xs.iter().enumerate() {
                match eval_bool_under_units(x, units) {
                    Some(true) => return true,
                    Some(false) => {}
                    None => {
                        unknown_idx = Some(i);
                        unknown_count += 1;
                    }
                }
            }
            if unknown_count == 0 {
                return false;
            }
            if unknown_count == 1 {
                if let Some(i) = unknown_idx {
                    return assert_bv_bool_polarity(&xs[i], true, units);
                }
            }
            true
        }
        (BvBool::And(xs), false) => {
            let mut unknown_idx = None;
            let mut unknown_count = 0usize;
            for (i, x) in xs.iter().enumerate() {
                match eval_bool_under_units(x, units) {
                    Some(false) => return true,
                    Some(true) => {}
                    None => {
                        unknown_idx = Some(i);
                        unknown_count += 1;
                    }
                }
            }
            if unknown_count == 0 {
                return false;
            }
            if unknown_count == 1 {
                if let Some(i) = unknown_idx {
                    return assert_bv_bool_polarity(&xs[i], false, units);
                }
            }
            true
        }
        (BvBool::Imp(a, b), true) => match (
            eval_bool_under_units(a, units),
            eval_bool_under_units(b, units),
        ) {
            (Some(true), _) => assert_bv_bool_polarity(b, true, units),
            (_, Some(false)) => assert_bv_bool_polarity(a, false, units),
            _ => true,
        },
        (BvBool::Imp(a, b), false) => {
            assert_bv_bool_polarity(a, true, units) && assert_bv_bool_polarity(b, false, units)
        }
        (BvBool::EqBool(a, b), true) => match (
            eval_bool_under_units(a, units),
            eval_bool_under_units(b, units),
        ) {
            (Some(va), _) => assert_bv_bool_polarity(b, va, units),
            (_, Some(vb)) => assert_bv_bool_polarity(a, vb, units),
            _ => true,
        },
        (BvBool::EqBool(a, b), false) => match (
            eval_bool_under_units(a, units),
            eval_bool_under_units(b, units),
        ) {
            (Some(va), _) => assert_bv_bool_polarity(b, !va, units),
            (_, Some(vb)) => assert_bv_bool_polarity(a, !vb, units),
            _ => true,
        },
        (BvBool::Ite(c, t, e), val) => match eval_bool_under_units(c, units) {
            Some(true) => assert_bv_bool_polarity(t, val, units),
            Some(false) => assert_bv_bool_polarity(e, val, units),
            None => true,
        },
        _ => true,
    }
}

fn subst_bool_units_term(term: &BvTerm, units: &BTreeMap<String, bool>) -> BvTerm {
    match term {
        BvTerm::Const { .. } | BvTerm::Var { .. } => term.clone(),
        BvTerm::Not(a) => BvTerm::Not(Box::new(subst_bool_units_term(a, units))),
        BvTerm::Neg(a) => BvTerm::Neg(Box::new(subst_bool_units_term(a, units))),
        BvTerm::And(a, b) => BvTerm::And(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Or(a, b) => BvTerm::Or(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Xor(a, b) => BvTerm::Xor(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Add(a, b) => BvTerm::Add(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Sub(a, b) => BvTerm::Sub(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Mul(a, b) => BvTerm::Mul(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::ZeroExtend { extra, arg } => BvTerm::ZeroExtend {
            extra: *extra,
            arg: Box::new(subst_bool_units_term(arg, units)),
        },
        BvTerm::SignExtend { extra, arg } => BvTerm::SignExtend {
            extra: *extra,
            arg: Box::new(subst_bool_units_term(arg, units)),
        },
        BvTerm::Extract { hi, lo, arg } => BvTerm::Extract {
            hi: *hi,
            lo: *lo,
            arg: Box::new(subst_bool_units_term(arg, units)),
        },
        BvTerm::Repeat { count, arg } => BvTerm::Repeat {
            count: *count,
            arg: Box::new(subst_bool_units_term(arg, units)),
        },
        BvTerm::RotateLeft { amount, arg } => BvTerm::RotateLeft {
            amount: *amount,
            arg: Box::new(subst_bool_units_term(arg, units)),
        },
        BvTerm::RotateRight { amount, arg } => BvTerm::RotateRight {
            amount: *amount,
            arg: Box::new(subst_bool_units_term(arg, units)),
        },
        BvTerm::Concat(a, b) => BvTerm::Concat(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Ite(c, t, e) => BvTerm::Ite(
            Box::new(subst_bool_units_bool(c, units)),
            Box::new(subst_bool_units_term(t, units)),
            Box::new(subst_bool_units_term(e, units)),
        ),
        BvTerm::Shl(a, b) => BvTerm::Shl(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Lshr(a, b) => BvTerm::Lshr(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Ashr(a, b) => BvTerm::Ashr(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Udiv(a, b) => BvTerm::Udiv(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Urem(a, b) => BvTerm::Urem(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Sdiv(a, b) => BvTerm::Sdiv(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Srem(a, b) => BvTerm::Srem(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvTerm::Smod(a, b) => BvTerm::Smod(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
    }
}

fn subst_bool_units_bool(form: &BvBool, units: &BTreeMap<String, bool>) -> BvBool {
    match form {
        BvBool::True | BvBool::False => form.clone(),
        BvBool::Var(name) => match units.get(name) {
            Some(true) => BvBool::True,
            Some(false) => BvBool::False,
            None => form.clone(),
        },
        BvBool::Not(x) => BvBool::Not(Box::new(subst_bool_units_bool(x, units))),
        BvBool::And(xs) => {
            BvBool::And(xs.iter().map(|x| subst_bool_units_bool(x, units)).collect())
        }
        BvBool::Or(xs) => BvBool::Or(xs.iter().map(|x| subst_bool_units_bool(x, units)).collect()),
        BvBool::Imp(a, b) => BvBool::Imp(
            Box::new(subst_bool_units_bool(a, units)),
            Box::new(subst_bool_units_bool(b, units)),
        ),
        BvBool::EqBool(a, b) => BvBool::EqBool(
            Box::new(subst_bool_units_bool(a, units)),
            Box::new(subst_bool_units_bool(b, units)),
        ),
        BvBool::Ite(c, t, e) => BvBool::Ite(
            Box::new(subst_bool_units_bool(c, units)),
            Box::new(subst_bool_units_bool(t, units)),
            Box::new(subst_bool_units_bool(e, units)),
        ),
        BvBool::EqBv(a, b) => BvBool::EqBv(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvBool::Ult(a, b) => BvBool::Ult(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvBool::Ule(a, b) => BvBool::Ule(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvBool::Ugt(a, b) => BvBool::Ugt(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvBool::Uge(a, b) => BvBool::Uge(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvBool::Slt(a, b) => BvBool::Slt(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvBool::Sle(a, b) => BvBool::Sle(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvBool::Sgt(a, b) => BvBool::Sgt(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
        BvBool::Sge(a, b) => BvBool::Sge(
            Box::new(subst_bool_units_term(a, units)),
            Box::new(subst_bool_units_term(b, units)),
        ),
    }
}

fn propagate_top_level_bool_units(form: &BvBool) -> BoolUnitProp {
    let mut units: BTreeMap<String, bool> = BTreeMap::new();
    for _ in 0..256 {
        let before = units.len();
        if !assert_bv_bool_polarity(form, true, &mut units) {
            return BoolUnitProp::Unsat;
        }
        if units.len() == before {
            break;
        }
    }
    if units.is_empty() {
        return BoolUnitProp::Simplified(form.clone());
    }
    let simplified = fold_bv_bool(&subst_bool_units_bool(form, &units));
    if simplified == BvBool::False {
        BoolUnitProp::Unsat
    } else {
        BoolUnitProp::Simplified(simplified)
    }
}

fn collect_bv_bool_vars_term(term: &BvTerm, out: &mut BTreeSet<String>) {
    match term {
        BvTerm::Const { .. } | BvTerm::Var { .. } => {}
        BvTerm::Not(a)
        | BvTerm::Neg(a)
        | BvTerm::ZeroExtend { arg: a, .. }
        | BvTerm::SignExtend { arg: a, .. }
        | BvTerm::Extract { arg: a, .. }
        | BvTerm::Repeat { arg: a, .. }
        | BvTerm::RotateLeft { arg: a, .. }
        | BvTerm::RotateRight { arg: a, .. } => collect_bv_bool_vars_term(a, out),
        BvTerm::And(a, b)
        | BvTerm::Or(a, b)
        | BvTerm::Xor(a, b)
        | BvTerm::Add(a, b)
        | BvTerm::Sub(a, b)
        | BvTerm::Mul(a, b)
        | BvTerm::Concat(a, b)
        | BvTerm::Shl(a, b)
        | BvTerm::Lshr(a, b)
        | BvTerm::Ashr(a, b)
        | BvTerm::Udiv(a, b)
        | BvTerm::Urem(a, b)
        | BvTerm::Sdiv(a, b)
        | BvTerm::Srem(a, b)
        | BvTerm::Smod(a, b) => {
            collect_bv_bool_vars_term(a, out);
            collect_bv_bool_vars_term(b, out);
        }
        BvTerm::Ite(c, t, e) => {
            collect_bv_bool_vars(c, out);
            collect_bv_bool_vars_term(t, out);
            collect_bv_bool_vars_term(e, out);
        }
    }
}

fn collect_bv_bool_vars(form: &BvBool, out: &mut BTreeSet<String>) {
    match form {
        BvBool::True | BvBool::False => {}
        BvBool::Var(name) => {
            out.insert(name.clone());
        }
        BvBool::Not(x) => collect_bv_bool_vars(x, out),
        BvBool::And(xs) | BvBool::Or(xs) => {
            for x in xs {
                collect_bv_bool_vars(x, out);
            }
        }
        BvBool::Imp(a, b) | BvBool::EqBool(a, b) => {
            collect_bv_bool_vars(a, out);
            collect_bv_bool_vars(b, out);
        }
        BvBool::Ite(c, t, e) => {
            collect_bv_bool_vars(c, out);
            collect_bv_bool_vars(t, out);
            collect_bv_bool_vars(e, out);
        }
        BvBool::EqBv(a, b)
        | BvBool::Ult(a, b)
        | BvBool::Ule(a, b)
        | BvBool::Ugt(a, b)
        | BvBool::Uge(a, b)
        | BvBool::Slt(a, b)
        | BvBool::Sle(a, b)
        | BvBool::Sgt(a, b)
        | BvBool::Sge(a, b) => {
            collect_bv_bool_vars_term(a, out);
            collect_bv_bool_vars_term(b, out);
        }
    }
}

/// Extracts the subset of top-level conjuncts whose `Bool` variables are all
/// grounded by top-level bit-vector predicate definitions (`(= b <bv-pred>)`),
/// discarding ungrounded symbolic control-flow guards (such as loop back-edge
/// copies) for a sound `UNSAT`-only over-approximation.
fn slice_grounded_conjuncts(form: &BvBool) -> Option<BvBool> {
    let BvBool::And(conjuncts) = form else {
        return None;
    };
    let mut grounded_bools: BTreeSet<String> = BTreeSet::new();
    for _ in 0..8 {
        let before = grounded_bools.len();
        for c in conjuncts {
            if let BvBool::EqBool(a, b) = c {
                let (var_name, def_expr) = match (a.as_ref(), b.as_ref()) {
                    (BvBool::Var(name), rhs) => (name, rhs),
                    (lhs, BvBool::Var(name)) => (name, lhs),
                    _ => continue,
                };
                let mut rhs_vars = BTreeSet::new();
                collect_bv_bool_vars(def_expr, &mut rhs_vars);
                if rhs_vars.iter().all(|v| grounded_bools.contains(v)) {
                    grounded_bools.insert(var_name.clone());
                }
            }
        }
        if grounded_bools.len() == before {
            break;
        }
    }
    let mut kept = Vec::new();
    for c in conjuncts {
        let mut vars = BTreeSet::new();
        collect_bv_bool_vars(c, &mut vars);
        if vars.iter().all(|v| grounded_bools.contains(v)) {
            kept.push(c.clone());
        }
    }
    if kept.is_empty() || kept.len() == conjuncts.len() {
        return None;
    }
    Some(BvBool::And(kept))
}

fn bv_term_has_wide_linear_arith(term: &BvTerm) -> bool {
    match term {
        BvTerm::Add(a, b) | BvTerm::Sub(a, b) => {
            a.width() > 16 || bv_term_has_wide_linear_arith(a) || bv_term_has_wide_linear_arith(b)
        }
        BvTerm::Neg(a) => a.width() > 16 || bv_term_has_wide_linear_arith(a),
        BvTerm::Const { .. } | BvTerm::Var { .. } => false,
        BvTerm::Not(a)
        | BvTerm::ZeroExtend { arg: a, .. }
        | BvTerm::SignExtend { arg: a, .. }
        | BvTerm::Extract { arg: a, .. }
        | BvTerm::Repeat { arg: a, .. }
        | BvTerm::RotateLeft { arg: a, .. }
        | BvTerm::RotateRight { arg: a, .. } => bv_term_has_wide_linear_arith(a),
        BvTerm::And(a, b)
        | BvTerm::Or(a, b)
        | BvTerm::Xor(a, b)
        | BvTerm::Mul(a, b)
        | BvTerm::Concat(a, b)
        | BvTerm::Shl(a, b)
        | BvTerm::Lshr(a, b)
        | BvTerm::Ashr(a, b)
        | BvTerm::Udiv(a, b)
        | BvTerm::Urem(a, b)
        | BvTerm::Sdiv(a, b)
        | BvTerm::Srem(a, b)
        | BvTerm::Smod(a, b) => {
            bv_term_has_wide_linear_arith(a) || bv_term_has_wide_linear_arith(b)
        }
        BvTerm::Ite(c, t, e) => {
            bv_bool_has_wide_linear_arith(c)
                || bv_term_has_wide_linear_arith(t)
                || bv_term_has_wide_linear_arith(e)
        }
    }
}

fn bv_bool_has_wide_linear_arith(form: &BvBool) -> bool {
    match form {
        BvBool::True | BvBool::False | BvBool::Var(_) => false,
        BvBool::Not(x) => bv_bool_has_wide_linear_arith(x),
        BvBool::And(xs) | BvBool::Or(xs) => xs.iter().any(bv_bool_has_wide_linear_arith),
        BvBool::Imp(a, b) | BvBool::EqBool(a, b) => {
            bv_bool_has_wide_linear_arith(a) || bv_bool_has_wide_linear_arith(b)
        }
        BvBool::Ite(c, t, e) => {
            bv_bool_has_wide_linear_arith(c)
                || bv_bool_has_wide_linear_arith(t)
                || bv_bool_has_wide_linear_arith(e)
        }
        BvBool::EqBv(a, b)
        | BvBool::Ult(a, b)
        | BvBool::Ule(a, b)
        | BvBool::Ugt(a, b)
        | BvBool::Uge(a, b)
        | BvBool::Slt(a, b)
        | BvBool::Sle(a, b)
        | BvBool::Sgt(a, b)
        | BvBool::Sge(a, b) => bv_term_has_wide_linear_arith(a) || bv_term_has_wide_linear_arith(b),
    }
}

const MAX_BV_TO_LIA_AUX: usize = 512;

struct BvToLia {
    var_widths: BTreeMap<String, u32>,
    term_memo: BTreeMap<BvTerm, Lin>,
    signed_memo: BTreeMap<BvTerm, Lin>,
    side_constraints: Vec<LiaForm>,
    aux_vars: Vec<String>,
    next_aux: usize,
}

impl BvToLia {
    fn new() -> Self {
        Self {
            var_widths: BTreeMap::new(),
            term_memo: BTreeMap::new(),
            signed_memo: BTreeMap::new(),
            side_constraints: Vec::new(),
            aux_vars: Vec::new(),
            next_aux: 0,
        }
    }

    fn alloc_aux(&mut self, width: u32, signed: bool) -> Option<Lin> {
        if width == 0 || width > 64 || self.aux_vars.len() >= MAX_BV_TO_LIA_AUX {
            return None;
        }
        let name = format!("__bvlia_{}", self.next_aux);
        self.next_aux += 1;
        self.aux_vars.push(name.clone());
        let v = Lin::var(&name);
        let (lo, hi) = if signed {
            let half = 1i128 << (width - 1);
            (-half, half - 1)
        } else {
            (0, (1i128 << width) - 1)
        };
        self.side_constraints
            .push(lia_cmp("<=", Lin::constant(lo), v.clone())?);
        self.side_constraints
            .push(lia_cmp("<=", v.clone(), Lin::constant(hi))?);
        Some(v)
    }

    fn ensure_var(&mut self, name: &str, width: u32) -> Option<Lin> {
        if width == 0 || width > 64 {
            return None;
        }
        if let Some(&prev_w) = self.var_widths.get(name) {
            if prev_w != width {
                return None;
            }
            return Some(Lin::var(name));
        }
        self.var_widths.insert(name.to_string(), width);
        let v = Lin::var(name);
        let hi = (1i128 << width) - 1;
        self.side_constraints
            .push(lia_cmp("<=", Lin::constant(0), v.clone())?);
        self.side_constraints
            .push(lia_cmp("<=", v.clone(), Lin::constant(hi))?);
        Some(v)
    }

    fn translate_term(&mut self, term: &BvTerm) -> Option<Lin> {
        let width = term.width();
        if width == 0 || width > 64 {
            return None;
        }
        if let Some(cached) = self.term_memo.get(term) {
            return Some(cached.clone());
        }
        let out = match term {
            BvTerm::Const { bits, .. } => {
                let mut v = 0i128;
                for (i, &b) in bits.iter().enumerate() {
                    if b {
                        v |= 1i128 << i;
                    }
                }
                Lin::constant(v)
            }
            BvTerm::Var { width, name } => self.ensure_var(name, *width)?,
            BvTerm::Not(a) => {
                let la = self.translate_term(a)?;
                let max_u = (1i128 << width) - 1;
                Lin::constant(max_u).checked_sub(&la)?
            }
            BvTerm::Neg(a) => {
                let la = self.translate_term(a)?;
                let aux = self.alloc_aux(width, false)?;
                let modulus = 1i128 << width;
                let is_zero = LiaForm::AtomEq(la.clone());
                let eq_zero = LiaForm::AtomEq(aux.clone());
                let wrapped = Lin::constant(modulus).checked_sub(&la)?;
                let eq_wrap = LiaForm::AtomEq(aux.checked_sub(&wrapped)?);
                self.side_constraints.push(LiaForm::Or(vec![
                    LiaForm::Not(Box::new(is_zero.clone())),
                    eq_zero,
                ]));
                self.side_constraints
                    .push(LiaForm::Or(vec![is_zero, eq_wrap]));
                aux
            }
            BvTerm::Add(a, b) => {
                let la = self.translate_term(a)?;
                let lb = self.translate_term(b)?;
                let sum = la.checked_add(&lb)?;
                let aux = self.alloc_aux(width, false)?;
                let modulus = 1i128 << width;
                let no_wrap = lia_cmp("<", sum.clone(), Lin::constant(modulus))?;
                let eq_plain = LiaForm::AtomEq(aux.checked_sub(&sum)?);
                let wrapped = sum.checked_sub(&Lin::constant(modulus))?;
                let eq_wrap = LiaForm::AtomEq(aux.checked_sub(&wrapped)?);
                self.side_constraints.push(LiaForm::Or(vec![
                    LiaForm::Not(Box::new(no_wrap.clone())),
                    eq_plain,
                ]));
                self.side_constraints
                    .push(LiaForm::Or(vec![no_wrap, eq_wrap]));
                aux
            }
            BvTerm::Sub(a, b) => {
                let la = self.translate_term(a)?;
                let lb = self.translate_term(b)?;
                let diff = la.checked_sub(&lb)?;
                let aux = self.alloc_aux(width, false)?;
                let modulus = 1i128 << width;
                let no_borrow = lia_cmp(">=", diff.clone(), Lin::constant(0))?;
                let eq_plain = LiaForm::AtomEq(aux.checked_sub(&diff)?);
                let wrapped = diff.checked_add(&Lin::constant(modulus))?;
                let eq_wrap = LiaForm::AtomEq(aux.checked_sub(&wrapped)?);
                self.side_constraints.push(LiaForm::Or(vec![
                    LiaForm::Not(Box::new(no_borrow.clone())),
                    eq_plain,
                ]));
                self.side_constraints
                    .push(LiaForm::Or(vec![no_borrow, eq_wrap]));
                aux
            }
            BvTerm::ZeroExtend { arg, .. } => self.translate_term(arg)?,
            BvTerm::SignExtend { extra, arg } => {
                let la = self.translate_term(arg)?;
                if *extra == 0 {
                    la
                } else {
                    let arg_w = arg.width();
                    let aux = self.alloc_aux(width, false)?;
                    let half = 1i128 << (arg_w - 1);
                    let delta = (1i128 << width) - (1i128 << arg_w);
                    let non_neg = lia_cmp("<", la.clone(), Lin::constant(half))?;
                    let eq_pos = LiaForm::AtomEq(aux.checked_sub(&la)?);
                    let extended = la.checked_add(&Lin::constant(delta))?;
                    let eq_neg = LiaForm::AtomEq(aux.checked_sub(&extended)?);
                    self.side_constraints.push(LiaForm::Or(vec![
                        LiaForm::Not(Box::new(non_neg.clone())),
                        eq_pos,
                    ]));
                    self.side_constraints
                        .push(LiaForm::Or(vec![non_neg, eq_neg]));
                    aux
                }
            }
            BvTerm::Ite(c, t, e) => {
                let lc = self.translate_bool(c)?;
                let lt = self.translate_term(t)?;
                let le = self.translate_term(e)?;
                if lt == le {
                    lt
                } else {
                    let aux = self.alloc_aux(width, false)?;
                    let eq_t = LiaForm::AtomEq(aux.checked_sub(&lt)?);
                    let eq_e = LiaForm::AtomEq(aux.checked_sub(&le)?);
                    self.side_constraints
                        .push(LiaForm::Or(vec![LiaForm::Not(Box::new(lc.clone())), eq_t]));
                    self.side_constraints.push(LiaForm::Or(vec![lc, eq_e]));
                    aux
                }
            }
            // Sound over-approximation for bitwise / non-linear / slice ops:
            // congruence-shared fresh bounded integer in `[0, 2^width - 1]`.
            _ => self.alloc_aux(width, false)?,
        };
        self.term_memo.insert(term.clone(), out.clone());
        Some(out)
    }

    fn translate_signed(&mut self, term: &BvTerm) -> Option<Lin> {
        let width = term.width();
        if width == 0 || width > 64 {
            return None;
        }
        if let Some(cached) = self.signed_memo.get(term) {
            return Some(cached.clone());
        }
        let u = self.translate_term(term)?;
        let half = 1i128 << (width - 1);
        let modulus = 1i128 << width;
        let out = if u.is_constant() && u.constant.is_integer() {
            let c = u.constant.n;
            Lin::constant(if c >= half { c - modulus } else { c })
        } else {
            let aux = self.alloc_aux(width, true)?;
            let non_neg = lia_cmp("<", u.clone(), Lin::constant(half))?;
            let eq_pos = LiaForm::AtomEq(aux.checked_sub(&u)?);
            let shifted = u.checked_sub(&Lin::constant(modulus))?;
            let eq_neg = LiaForm::AtomEq(aux.checked_sub(&shifted)?);
            self.side_constraints.push(LiaForm::Or(vec![
                LiaForm::Not(Box::new(non_neg.clone())),
                eq_pos,
            ]));
            self.side_constraints
                .push(LiaForm::Or(vec![non_neg, eq_neg]));
            aux
        };
        self.signed_memo.insert(term.clone(), out.clone());
        Some(out)
    }

    fn try_translate_uadd_carry(&mut self, a: &BvTerm, b: &BvTerm) -> Option<Option<LiaForm>> {
        let (x, y) = match a {
            BvTerm::Add(p, q) if p.as_ref() == b || q.as_ref() == b => (p.as_ref(), q.as_ref()),
            _ => return None,
        };
        let w = x.width();
        if w == 0 || w > 64 {
            return Some(None);
        }
        let res = (|| {
            let lx = self.translate_term(x)?;
            let ly = self.translate_term(y)?;
            let sum = lx.checked_add(&ly)?;
            lia_cmp(">=", sum, Lin::constant(1i128 << w))
        })();
        Some(res)
    }

    fn translate_bool(&mut self, form: &BvBool) -> Option<LiaForm> {
        match form {
            BvBool::True => Some(LiaForm::True),
            BvBool::False => Some(LiaForm::False),
            BvBool::Var(name) => Some(LiaForm::BoolVar(name.clone())),
            BvBool::Not(x) => Some(LiaForm::Not(Box::new(self.translate_bool(x)?))),
            BvBool::And(xs) => {
                let mut out = Vec::with_capacity(xs.len());
                for x in xs {
                    out.push(self.translate_bool(x)?);
                }
                Some(LiaForm::And(out))
            }
            BvBool::Or(xs) => {
                let mut out = Vec::with_capacity(xs.len());
                for x in xs {
                    out.push(self.translate_bool(x)?);
                }
                Some(LiaForm::Or(out))
            }
            BvBool::Imp(a, b) => Some(LiaForm::Or(vec![
                LiaForm::Not(Box::new(self.translate_bool(a)?)),
                self.translate_bool(b)?,
            ])),
            BvBool::EqBool(a, b) => {
                let fa = self.translate_bool(a)?;
                let fb = self.translate_bool(b)?;
                Some(LiaForm::Or(vec![
                    LiaForm::And(vec![fa.clone(), fb.clone()]),
                    LiaForm::And(vec![LiaForm::Not(Box::new(fa)), LiaForm::Not(Box::new(fb))]),
                ]))
            }
            BvBool::Ite(c, t, e) => {
                let fc = self.translate_bool(c)?;
                let ft = self.translate_bool(t)?;
                let fe = self.translate_bool(e)?;
                Some(LiaForm::Or(vec![
                    LiaForm::And(vec![fc.clone(), ft]),
                    LiaForm::And(vec![LiaForm::Not(Box::new(fc)), fe]),
                ]))
            }
            BvBool::EqBv(a, b) => {
                let la = self.translate_term(a)?;
                let lb = self.translate_term(b)?;
                Some(LiaForm::AtomEq(la.checked_sub(&lb)?))
            }
            BvBool::Ult(a, b) => {
                if let Some(carry) = self.try_translate_uadd_carry(a, b) {
                    return carry;
                }
                let la = self.translate_term(a)?;
                let lb = self.translate_term(b)?;
                lia_cmp("<", la, lb)
            }
            BvBool::Ule(a, b) => {
                if let Some(carry) = self.try_translate_uadd_carry(b, a) {
                    return Some(LiaForm::Not(Box::new(carry?)));
                }
                let la = self.translate_term(a)?;
                let lb = self.translate_term(b)?;
                lia_cmp("<=", la, lb)
            }
            BvBool::Ugt(a, b) => {
                if let Some(carry) = self.try_translate_uadd_carry(b, a) {
                    return carry;
                }
                let la = self.translate_term(a)?;
                let lb = self.translate_term(b)?;
                lia_cmp(">", la, lb)
            }
            BvBool::Uge(a, b) => {
                if let Some(carry) = self.try_translate_uadd_carry(a, b) {
                    return Some(LiaForm::Not(Box::new(carry?)));
                }
                let la = self.translate_term(a)?;
                let lb = self.translate_term(b)?;
                lia_cmp(">=", la, lb)
            }
            BvBool::Slt(a, b) => {
                let la = self.translate_signed(a)?;
                let lb = self.translate_signed(b)?;
                lia_cmp("<", la, lb)
            }
            BvBool::Sle(a, b) => {
                let la = self.translate_signed(a)?;
                let lb = self.translate_signed(b)?;
                lia_cmp("<=", la, lb)
            }
            BvBool::Sgt(a, b) => {
                let la = self.translate_signed(a)?;
                let lb = self.translate_signed(b)?;
                lia_cmp(">", la, lb)
            }
            BvBool::Sge(a, b) => {
                let la = self.translate_signed(a)?;
                let lb = self.translate_signed(b)?;
                lia_cmp(">=", la, lb)
            }
        }
    }
}

fn try_fast_qf_bv_unsat_via_lia(
    formula: &BvBool,
    max_decisions: usize,
    deadline: Option<Instant>,
) -> bool {
    if max_decisions == 0 || deadline.is_some_and(|dl| Instant::now() >= dl) {
        return false;
    }
    let mut conv = BvToLia::new();
    let Some(main) = conv.translate_bool(formula) else {
        return false;
    };
    let mut parts = Vec::with_capacity(conv.side_constraints.len() + 1);
    parts.push(main);
    parts.extend(conv.side_constraints);
    let raw_formula = LiaForm::And(parts);
    let mut vars: Vec<String> = conv.var_widths.into_keys().collect();
    vars.extend(conv.aux_vars);
    vars.sort();
    vars.dedup();
    matches!(
        solve_lia_formula_cdclt(&raw_formula, &vars, max_decisions, deadline).0,
        SmtAnswer::Unsat
    )
}

fn find_bv_alias_root(name: &str, parents: &BTreeMap<String, String>) -> String {
    let mut cur = name.to_string();
    let mut steps = 0usize;
    while let Some(next) = parents.get(&cur) {
        if next == &cur || steps > 64 {
            break;
        }
        cur = next.clone();
        steps += 1;
    }
    cur
}

fn collect_top_level_bv_unit_eqs(
    form: &BvBool,
    bv_var_eq: &mut BTreeMap<String, String>,
    bv_const_eq: &mut BTreeMap<String, Vec<bool>>,
) {
    match form {
        BvBool::And(xs) => {
            for x in xs {
                collect_top_level_bv_unit_eqs(x, bv_var_eq, bv_const_eq);
            }
        }
        BvBool::EqBv(a, b) => match (a.as_ref(), b.as_ref()) {
            (BvTerm::Var { name: n1, .. }, BvTerm::Var { name: n2, .. }) => {
                let r1 = find_bv_alias_root(n1, bv_var_eq);
                let r2 = find_bv_alias_root(n2, bv_var_eq);
                if r1 != r2 {
                    // Prefer mapping short goal aliases (`lhs`/`rhs`) to SSA vars or
                    // lexicographically larger names deterministically.
                    let (src, dst) = if r1 < r2 { (r1, r2) } else { (r2, r1) };
                    if let Some(bits) = bv_const_eq.remove(&src) {
                        bv_const_eq.entry(dst.clone()).or_insert(bits);
                    }
                    bv_var_eq.insert(src, dst);
                }
            }
            (BvTerm::Var { name, .. }, BvTerm::Const { bits, .. })
            | (BvTerm::Const { bits, .. }, BvTerm::Var { name, .. }) => {
                let root = find_bv_alias_root(name, bv_var_eq);
                bv_const_eq.entry(root).or_insert_with(|| bits.clone());
            }
            _ => {}
        },
        _ => {}
    }
}

fn is_wide_nonlinear_op(term: &BvTerm) -> bool {
    match term {
        BvTerm::Mul(a, b)
        | BvTerm::Udiv(a, b)
        | BvTerm::Urem(a, b)
        | BvTerm::Sdiv(a, b)
        | BvTerm::Srem(a, b)
        | BvTerm::Smod(a, b) => a.width() > 16 && !a.is_const() && !b.is_const(),
        _ => false,
    }
}

fn bv_term_has_wide_nonlinear(term: &BvTerm) -> bool {
    if is_wide_nonlinear_op(term) {
        return true;
    }
    match term {
        BvTerm::Const { .. } | BvTerm::Var { .. } => false,
        BvTerm::Not(a)
        | BvTerm::Neg(a)
        | BvTerm::ZeroExtend { arg: a, .. }
        | BvTerm::SignExtend { arg: a, .. }
        | BvTerm::Extract { arg: a, .. }
        | BvTerm::Repeat { arg: a, .. }
        | BvTerm::RotateLeft { arg: a, .. }
        | BvTerm::RotateRight { arg: a, .. } => bv_term_has_wide_nonlinear(a),
        BvTerm::And(a, b)
        | BvTerm::Or(a, b)
        | BvTerm::Xor(a, b)
        | BvTerm::Add(a, b)
        | BvTerm::Sub(a, b)
        | BvTerm::Mul(a, b)
        | BvTerm::Concat(a, b)
        | BvTerm::Shl(a, b)
        | BvTerm::Lshr(a, b)
        | BvTerm::Ashr(a, b)
        | BvTerm::Udiv(a, b)
        | BvTerm::Urem(a, b)
        | BvTerm::Sdiv(a, b)
        | BvTerm::Srem(a, b)
        | BvTerm::Smod(a, b) => bv_term_has_wide_nonlinear(a) || bv_term_has_wide_nonlinear(b),
        BvTerm::Ite(c, t, e) => {
            bv_bool_has_wide_nonlinear(c)
                || bv_term_has_wide_nonlinear(t)
                || bv_term_has_wide_nonlinear(e)
        }
    }
}

fn bv_bool_has_wide_nonlinear(form: &BvBool) -> bool {
    match form {
        BvBool::True | BvBool::False | BvBool::Var(_) => false,
        BvBool::Not(x) => bv_bool_has_wide_nonlinear(x),
        BvBool::And(xs) | BvBool::Or(xs) => xs.iter().any(bv_bool_has_wide_nonlinear),
        BvBool::Imp(a, b) | BvBool::EqBool(a, b) => {
            bv_bool_has_wide_nonlinear(a) || bv_bool_has_wide_nonlinear(b)
        }
        BvBool::Ite(c, t, e) => {
            bv_bool_has_wide_nonlinear(c)
                || bv_bool_has_wide_nonlinear(t)
                || bv_bool_has_wide_nonlinear(e)
        }
        BvBool::EqBv(a, b)
        | BvBool::Ult(a, b)
        | BvBool::Ule(a, b)
        | BvBool::Ugt(a, b)
        | BvBool::Uge(a, b)
        | BvBool::Slt(a, b)
        | BvBool::Sle(a, b)
        | BvBool::Sgt(a, b)
        | BvBool::Sge(a, b) => bv_term_has_wide_nonlinear(a) || bv_term_has_wide_nonlinear(b),
    }
}

fn subst_and_abstract_bv_term(
    term: &BvTerm,
    bv_var_eq: &BTreeMap<String, String>,
    bv_const_eq: &BTreeMap<String, Vec<bool>>,
    nl_map: &mut BTreeMap<BvTerm, String>,
    nl_next: &mut usize,
) -> BvTerm {
    let rebuilt = match term {
        BvTerm::Const { .. } => return term.clone(),
        BvTerm::Var { width, name } => {
            let root = find_bv_alias_root(name, bv_var_eq);
            if let Some(bits) = bv_const_eq.get(&root) {
                if bits.len() == *width as usize {
                    return BvTerm::Const {
                        width: *width,
                        bits: bits.clone(),
                    };
                }
            }
            return BvTerm::Var {
                width: *width,
                name: root,
            };
        }
        BvTerm::Not(a) => BvTerm::Not(Box::new(subst_and_abstract_bv_term(
            a,
            bv_var_eq,
            bv_const_eq,
            nl_map,
            nl_next,
        ))),
        BvTerm::Neg(a) => BvTerm::Neg(Box::new(subst_and_abstract_bv_term(
            a,
            bv_var_eq,
            bv_const_eq,
            nl_map,
            nl_next,
        ))),
        BvTerm::And(a, b) => BvTerm::And(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Or(a, b) => BvTerm::Or(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Xor(a, b) => BvTerm::Xor(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Add(a, b) => BvTerm::Add(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Sub(a, b) => BvTerm::Sub(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Mul(a, b) => BvTerm::Mul(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::ZeroExtend { extra, arg } => BvTerm::ZeroExtend {
            extra: *extra,
            arg: Box::new(subst_and_abstract_bv_term(
                arg,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        },
        BvTerm::SignExtend { extra, arg } => BvTerm::SignExtend {
            extra: *extra,
            arg: Box::new(subst_and_abstract_bv_term(
                arg,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        },
        BvTerm::Extract { hi, lo, arg } => BvTerm::Extract {
            hi: *hi,
            lo: *lo,
            arg: Box::new(subst_and_abstract_bv_term(
                arg,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        },
        BvTerm::Repeat { count, arg } => BvTerm::Repeat {
            count: *count,
            arg: Box::new(subst_and_abstract_bv_term(
                arg,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        },
        BvTerm::RotateLeft { amount, arg } => BvTerm::RotateLeft {
            amount: *amount,
            arg: Box::new(subst_and_abstract_bv_term(
                arg,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        },
        BvTerm::RotateRight { amount, arg } => BvTerm::RotateRight {
            amount: *amount,
            arg: Box::new(subst_and_abstract_bv_term(
                arg,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        },
        BvTerm::Concat(a, b) => BvTerm::Concat(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Ite(c, t, e) => BvTerm::Ite(
            Box::new(subst_and_abstract_bv_bool(
                c,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                t,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                e,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Shl(a, b) => BvTerm::Shl(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Lshr(a, b) => BvTerm::Lshr(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Ashr(a, b) => BvTerm::Ashr(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Udiv(a, b) => BvTerm::Udiv(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Urem(a, b) => BvTerm::Urem(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Sdiv(a, b) => BvTerm::Sdiv(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Srem(a, b) => BvTerm::Srem(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvTerm::Smod(a, b) => BvTerm::Smod(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
    };
    if is_wide_nonlinear_op(&rebuilt) {
        let width = rebuilt.width();
        let name = nl_map
            .entry(rebuilt)
            .or_insert_with(|| {
                let id = *nl_next;
                *nl_next += 1;
                format!("__nl_abs_{id}")
            })
            .clone();
        BvTerm::Var { width, name }
    } else {
        rebuilt
    }
}

fn subst_and_abstract_bv_bool(
    form: &BvBool,
    bv_var_eq: &BTreeMap<String, String>,
    bv_const_eq: &BTreeMap<String, Vec<bool>>,
    nl_map: &mut BTreeMap<BvTerm, String>,
    nl_next: &mut usize,
) -> BvBool {
    match form {
        BvBool::True | BvBool::False | BvBool::Var(_) => form.clone(),
        BvBool::Not(x) => BvBool::Not(Box::new(subst_and_abstract_bv_bool(
            x,
            bv_var_eq,
            bv_const_eq,
            nl_map,
            nl_next,
        ))),
        BvBool::And(xs) => BvBool::And(
            xs.iter()
                .map(|x| subst_and_abstract_bv_bool(x, bv_var_eq, bv_const_eq, nl_map, nl_next))
                .collect(),
        ),
        BvBool::Or(xs) => BvBool::Or(
            xs.iter()
                .map(|x| subst_and_abstract_bv_bool(x, bv_var_eq, bv_const_eq, nl_map, nl_next))
                .collect(),
        ),
        BvBool::Imp(a, b) => BvBool::Imp(
            Box::new(subst_and_abstract_bv_bool(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_bool(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::EqBool(a, b) => BvBool::EqBool(
            Box::new(subst_and_abstract_bv_bool(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_bool(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::Ite(c, t, e) => BvBool::Ite(
            Box::new(subst_and_abstract_bv_bool(
                c,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_bool(
                t,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_bool(
                e,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::EqBv(a, b) => BvBool::EqBv(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::Ult(a, b) => BvBool::Ult(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::Ule(a, b) => BvBool::Ule(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::Ugt(a, b) => BvBool::Ugt(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::Uge(a, b) => BvBool::Uge(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::Slt(a, b) => BvBool::Slt(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::Sle(a, b) => BvBool::Sle(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::Sgt(a, b) => BvBool::Sgt(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
        BvBool::Sge(a, b) => BvBool::Sge(
            Box::new(subst_and_abstract_bv_term(
                a,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
            Box::new(subst_and_abstract_bv_term(
                b,
                bv_var_eq,
                bv_const_eq,
                nl_map,
                nl_next,
            )),
        ),
    }
}

impl BvEnv<'_> {
    fn elab_let_bindings(&mut self, binds_sexp: &Sexp) -> Option<BTreeMap<String, BvLocal>> {
        let binds = binds_sexp.list()?;
        if binds.is_empty() {
            return None;
        }
        // Parallel SMT-LIB2 `let`: evaluate all bindings in the outer scope first.
        let mut evaluated = Vec::with_capacity(binds.len());
        let mut seen = BTreeSet::new();
        for b in binds {
            let pair = b.list()?;
            if pair.len() != 2 {
                return None;
            }
            let name = pair[0].atom()?.to_string();
            if !seen.insert(name.clone()) {
                return None;
            }
            let val = if let Some(bv) = self.elab_bv(&pair[1]) {
                BvLocal::Bv(bv)
            } else {
                BvLocal::Bool(self.elab_bool(&pair[1])?)
            };
            evaluated.push((name, val));
        }
        let mut next = self.locals.clone();
        for (name, val) in evaluated {
            next.insert(name, val);
        }
        Some(next)
    }

    fn prepare_call_locals(
        &mut self,
        params: &[(String, Sort)],
        args: &[Sexp],
    ) -> Option<BTreeMap<String, BvLocal>> {
        if params.len() != args.len() {
            return None;
        }
        let mut call_locals = BTreeMap::new();
        for ((pname, psort), arg) in params.iter().zip(args) {
            match psort {
                Sort::Bool => {
                    call_locals.insert(pname.clone(), BvLocal::Bool(self.elab_bool(arg)?));
                }
                Sort::BitVec(w) => {
                    let term = self.elab_bv(arg)?;
                    if term.width() != *w {
                        return None;
                    }
                    call_locals.insert(pname.clone(), BvLocal::Bv(term));
                }
                Sort::Int => return None,
            }
        }
        Some(call_locals)
    }

    fn elab_bool(&mut self, sexp: &Sexp) -> Option<BvBool> {
        if let Some(a) = sexp.atom() {
            return match a {
                "true" => Some(BvBool::True),
                "false" => Some(BvBool::False),
                name => {
                    if let Some(local) = self.locals.get(name) {
                        return match local {
                            BvLocal::Bool(b) => Some(b.clone()),
                            BvLocal::Bv(_) => None,
                        };
                    }
                    if let Some(def) = self.defs.get(name) {
                        if def.sort != Sort::Bool || !def.params.is_empty() {
                            return None;
                        }
                        if !self.expanding.insert(name.to_string()) {
                            return None;
                        }
                        let body = def.body.clone();
                        let saved = std::mem::take(&mut self.locals);
                        let out = self.elab_bool(&body);
                        self.locals = saved;
                        self.expanding.remove(name);
                        return out;
                    }
                    match self.decls.get(name) {
                        Some(Sort::Bool) => Some(BvBool::Var(name.to_string())),
                        _ => None,
                    }
                }
            };
        }
        let list = sexp.list()?;
        if list.is_empty() {
            return None;
        }
        if list[0].atom() == Some("let") {
            if list.len() != 3 {
                return None;
            }
            let next = self.elab_let_bindings(&list[1])?;
            let saved = std::mem::replace(&mut self.locals, next);
            let out = self.elab_bool(&list[2]);
            self.locals = saved;
            return out;
        }
        if indexed_op(list).is_some() {
            return None;
        }
        let op = list[0].atom()?;
        if let Some(def) = self.defs.get(op) {
            if !def.params.is_empty() {
                if def.sort != Sort::Bool {
                    return None;
                }
                let params = def.params.clone();
                let body = def.body.clone();
                let call_locals = self.prepare_call_locals(&params, &list[1..])?;
                if !self.expanding.insert(op.to_string()) {
                    return None;
                }
                let saved = std::mem::replace(&mut self.locals, call_locals);
                let out = self.elab_bool(&body);
                self.locals = saved;
                self.expanding.remove(op);
                return out;
            }
        }
        match op {
            "not" if list.len() == 2 => Some(BvBool::Not(Box::new(self.elab_bool(&list[1])?))),
            "and" => {
                let mut xs = Vec::new();
                for x in &list[1..] {
                    xs.push(self.elab_bool(x)?);
                }
                Some(BvBool::And(xs))
            }
            "or" => {
                let mut xs = Vec::new();
                for x in &list[1..] {
                    xs.push(self.elab_bool(x)?);
                }
                Some(BvBool::Or(xs))
            }
            "=>" if list.len() >= 3 => {
                let mut acc = self.elab_bool(list.last()?)?;
                for x in list[1..list.len() - 1].iter().rev() {
                    acc = BvBool::Imp(Box::new(self.elab_bool(x)?), Box::new(acc));
                }
                Some(acc)
            }
            "xor" if list.len() >= 3 => {
                let mut acc = self.elab_bool(&list[1])?;
                for x in &list[2..] {
                    let rhs = self.elab_bool(x)?;
                    acc = BvBool::And(vec![
                        BvBool::Or(vec![acc.clone(), rhs.clone()]),
                        BvBool::Not(Box::new(BvBool::And(vec![acc, rhs]))),
                    ]);
                }
                Some(acc)
            }
            "=" if list.len() >= 3 => self.elab_eq(list),
            "distinct" if list.len() >= 3 => {
                let mut parts = Vec::new();
                for i in 1..list.len() {
                    for j in (i + 1)..list.len() {
                        parts.push(BvBool::Not(Box::new(
                            self.elab_eq_pair(&list[i], &list[j])?,
                        )));
                    }
                }
                Some(BvBool::And(parts))
            }
            "ite" if list.len() == 4 => Some(BvBool::Ite(
                Box::new(self.elab_bool(&list[1])?),
                Box::new(self.elab_bool(&list[2])?),
                Box::new(self.elab_bool(&list[3])?),
            )),
            "bvult" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvBool::Ult(Box::new(a), Box::new(b)))
            }
            "bvule" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvBool::Ule(Box::new(a), Box::new(b)))
            }
            "bvugt" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvBool::Ugt(Box::new(a), Box::new(b)))
            }
            "bvuge" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvBool::Uge(Box::new(a), Box::new(b)))
            }
            "bvslt" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvBool::Slt(Box::new(a), Box::new(b)))
            }
            "bvsle" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvBool::Sle(Box::new(a), Box::new(b)))
            }
            "bvsgt" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvBool::Sgt(Box::new(a), Box::new(b)))
            }
            "bvsge" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvBool::Sge(Box::new(a), Box::new(b)))
            }
            _ => None,
        }
    }

    fn elab_eq(&mut self, list: &[Sexp]) -> Option<BvBool> {
        let mut parts = Vec::new();
        for x in &list[2..] {
            parts.push(self.elab_eq_pair(&list[1], x)?);
        }
        Some(BvBool::And(parts))
    }

    fn elab_eq_pair(&mut self, a: &Sexp, b: &Sexp) -> Option<BvBool> {
        if let (Some(ta), Some(tb)) = (self.elab_bv(a), self.elab_bv(b)) {
            if ta.width() != tb.width() {
                return None;
            }
            return Some(BvBool::EqBv(Box::new(ta), Box::new(tb)));
        }
        Some(BvBool::EqBool(
            Box::new(self.elab_bool(a)?),
            Box::new(self.elab_bool(b)?),
        ))
    }

    fn elab_bv_pair(&mut self, a: &Sexp, b: &Sexp) -> Option<(BvTerm, BvTerm)> {
        let ta = self.elab_bv(a)?;
        let tb = self.elab_bv(b)?;
        if ta.width() != tb.width() {
            return None;
        }
        Some((ta, tb))
    }

    fn elab_bv(&mut self, sexp: &Sexp) -> Option<BvTerm> {
        if let Some(a) = sexp.atom() {
            if let Some(c) = parse_bv_literal(a, None) {
                return Some(c);
            }
            if let Some(local) = self.locals.get(a) {
                return match local {
                    BvLocal::Bv(t) => Some(t.clone()),
                    BvLocal::Bool(_) => None,
                };
            }
            if let Some(def) = self.defs.get(a) {
                if !matches!(def.sort, Sort::BitVec(_)) || !def.params.is_empty() {
                    return None;
                }
                if !self.expanding.insert(a.to_string()) {
                    return None;
                }
                let body = def.body.clone();
                let saved = std::mem::take(&mut self.locals);
                let out = self.elab_bv(&body);
                self.locals = saved;
                self.expanding.remove(a);
                return out;
            }
            return match self.decls.get(a) {
                Some(Sort::BitVec(w)) => Some(BvTerm::Var {
                    width: *w,
                    name: a.to_string(),
                }),
                _ => None,
            };
        }
        let list = sexp.list()?;
        if list.is_empty() {
            return None;
        }
        if list[0].atom() == Some("let") {
            if list.len() != 3 {
                return None;
            }
            let next = self.elab_let_bindings(&list[1])?;
            let saved = std::mem::replace(&mut self.locals, next);
            let out = self.elab_bv(&list[2]);
            self.locals = saved;
            return out;
        }
        if list[0].atom() == Some("_") {
            return parse_bv_indexed_const(list);
        }
        if let Some((op, indices, arg_start)) = indexed_op(list) {
            return self.elab_bv_indexed(op, &indices, &list[arg_start..]);
        }
        let op = list[0].atom()?;
        if let Some(def) = self.defs.get(op) {
            if !def.params.is_empty() {
                let Sort::BitVec(ret_w) = def.sort else {
                    return None;
                };
                let params = def.params.clone();
                let body = def.body.clone();
                let call_locals = self.prepare_call_locals(&params, &list[1..])?;
                if !self.expanding.insert(op.to_string()) {
                    return None;
                }
                let saved = std::mem::replace(&mut self.locals, call_locals);
                let out = self.elab_bv(&body);
                self.locals = saved;
                self.expanding.remove(op);
                return out.filter(|t| t.width() == ret_w);
            }
        }
        match op {
            "bvnot" if list.len() == 2 => Some(BvTerm::Not(Box::new(self.elab_bv(&list[1])?))),
            "bvneg" if list.len() == 2 => Some(BvTerm::Neg(Box::new(self.elab_bv(&list[1])?))),
            "bvand" => self.elab_bv_nary(list, |a, b| BvTerm::And(Box::new(a), Box::new(b))),
            "bvor" => self.elab_bv_nary(list, |a, b| BvTerm::Or(Box::new(a), Box::new(b))),
            "bvxor" => self.elab_bv_nary(list, |a, b| BvTerm::Xor(Box::new(a), Box::new(b))),
            "bvnand" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Not(Box::new(BvTerm::And(Box::new(a), Box::new(b)))))
            }
            "bvnor" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Not(Box::new(BvTerm::Or(Box::new(a), Box::new(b)))))
            }
            "bvxnor" => self.elab_bv_nary(list, |a, b| {
                BvTerm::Not(Box::new(BvTerm::Xor(Box::new(a), Box::new(b))))
            }),
            "bvcomp" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Ite(
                    Box::new(BvBool::EqBv(Box::new(a), Box::new(b))),
                    Box::new(BvTerm::Const {
                        width: 1,
                        bits: vec![true],
                    }),
                    Box::new(BvTerm::Const {
                        width: 1,
                        bits: vec![false],
                    }),
                ))
            }
            "bvadd" => self.elab_bv_nary(list, |a, b| BvTerm::Add(Box::new(a), Box::new(b))),
            "bvsub" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Sub(Box::new(a), Box::new(b)))
            }
            "bvmul" => self.elab_bv_nary(list, |a, b| BvTerm::Mul(Box::new(a), Box::new(b))),
            "bvshl" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Shl(Box::new(a), Box::new(b)))
            }
            "bvlshr" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Lshr(Box::new(a), Box::new(b)))
            }
            "bvashr" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Ashr(Box::new(a), Box::new(b)))
            }
            "bvudiv" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Udiv(Box::new(a), Box::new(b)))
            }
            "bvurem" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Urem(Box::new(a), Box::new(b)))
            }
            "bvsdiv" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Sdiv(Box::new(a), Box::new(b)))
            }
            "bvsrem" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Srem(Box::new(a), Box::new(b)))
            }
            "bvsmod" if list.len() == 3 => {
                let (a, b) = self.elab_bv_pair(&list[1], &list[2])?;
                Some(BvTerm::Smod(Box::new(a), Box::new(b)))
            }
            "concat" if list.len() >= 3 => {
                let mut acc = self.elab_bv(&list[1])?;
                for x in &list[2..] {
                    let rhs = self.elab_bv(x)?;
                    let w = acc.width().checked_add(rhs.width())?;
                    if w > MAX_BV_WIDTH {
                        return None;
                    }
                    acc = BvTerm::Concat(Box::new(acc), Box::new(rhs));
                }
                Some(acc)
            }
            "ite" if list.len() == 4 => {
                let c = self.elab_bool(&list[1])?;
                let (t, e) = self.elab_bv_pair(&list[2], &list[3])?;
                Some(BvTerm::Ite(Box::new(c), Box::new(t), Box::new(e)))
            }
            _ => None,
        }
    }

    fn elab_bv_nary<F>(&mut self, list: &[Sexp], mut cons: F) -> Option<BvTerm>
    where
        F: FnMut(BvTerm, BvTerm) -> BvTerm,
    {
        if list.len() < 3 {
            return None;
        }
        let mut acc = self.elab_bv(&list[1])?;
        for x in &list[2..] {
            let rhs = self.elab_bv(x)?;
            if acc.width() != rhs.width() {
                return None;
            }
            acc = cons(acc, rhs);
        }
        Some(acc)
    }

    fn elab_bv_indexed(&mut self, op: &str, indices: &[u32], args: &[Sexp]) -> Option<BvTerm> {
        match op {
            "zero_extend" if indices.len() == 1 && args.len() == 1 => {
                let arg = self.elab_bv(&args[0])?;
                let extra = indices[0];
                if arg.width().checked_add(extra)? > MAX_BV_WIDTH {
                    return None;
                }
                Some(BvTerm::ZeroExtend {
                    extra,
                    arg: Box::new(arg),
                })
            }
            "sign_extend" if indices.len() == 1 && args.len() == 1 => {
                let arg = self.elab_bv(&args[0])?;
                let extra = indices[0];
                if arg.width().checked_add(extra)? > MAX_BV_WIDTH {
                    return None;
                }
                Some(BvTerm::SignExtend {
                    extra,
                    arg: Box::new(arg),
                })
            }
            "extract" if indices.len() == 2 && args.len() == 1 => {
                let arg = self.elab_bv(&args[0])?;
                let hi = indices[0];
                let lo = indices[1];
                if hi < lo || hi >= arg.width() {
                    return None;
                }
                Some(BvTerm::Extract {
                    hi,
                    lo,
                    arg: Box::new(arg),
                })
            }
            "repeat" if indices.len() == 1 && args.len() == 1 => {
                let count = indices[0];
                if count == 0 {
                    return None;
                }
                let arg = self.elab_bv(&args[0])?;
                let total = arg.width().checked_mul(count)?;
                if total == 0 || total > MAX_BV_WIDTH {
                    return None;
                }
                Some(BvTerm::Repeat {
                    count,
                    arg: Box::new(arg),
                })
            }
            "rotate_left" if indices.len() == 1 && args.len() == 1 => {
                let arg = self.elab_bv(&args[0])?;
                Some(BvTerm::RotateLeft {
                    amount: indices[0],
                    arg: Box::new(arg),
                })
            }
            "rotate_right" if indices.len() == 1 && args.len() == 1 => {
                let arg = self.elab_bv(&args[0])?;
                Some(BvTerm::RotateRight {
                    amount: indices[0],
                    arg: Box::new(arg),
                })
            }
            _ => None,
        }
    }
}

fn indexed_op(list: &[Sexp]) -> Option<(&str, Vec<u32>, usize)> {
    let head = list.first()?.list()?;
    if head.len() < 3 || head[0].atom() != Some("_") {
        return None;
    }
    let op = head[1].atom()?;
    let mut indices = Vec::new();
    for ix in &head[2..] {
        indices.push(ix.atom()?.parse().ok()?);
    }
    Some((op, indices, 1))
}

fn parse_bv_indexed_const(list: &[Sexp]) -> Option<BvTerm> {
    if list.len() != 3 || list[0].atom() != Some("_") {
        return None;
    }
    let name = list[1].atom()?;
    let width: u32 = list[2].atom()?.parse().ok()?;
    if width == 0 || width > MAX_BV_WIDTH {
        return None;
    }
    let digits = name.strip_prefix("bv")?;
    parse_bv_literal(digits, Some(width))
}

fn parse_bv_literal(atom: &str, width: Option<u32>) -> Option<BvTerm> {
    if let Some(hex) = atom.strip_prefix("#x").or_else(|| atom.strip_prefix("#X")) {
        if hex.is_empty() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let w = (hex.len() as u32).checked_mul(4)?;
        if w == 0 || w > MAX_BV_WIDTH {
            return None;
        }
        if let Some(expect) = width {
            if expect != w {
                return None;
            }
        }
        let mut bits = vec![false; w as usize];
        for (i, ch) in hex.chars().rev().enumerate() {
            let v = ch.to_digit(16)?;
            for b in 0..4 {
                bits[i * 4 + b] = ((v >> b) & 1) == 1;
            }
        }
        return Some(BvTerm::Const { width: w, bits });
    }
    if let Some(bin) = atom.strip_prefix("#b").or_else(|| atom.strip_prefix("#B")) {
        if bin.is_empty() || !bin.chars().all(|c| c == '0' || c == '1') {
            return None;
        }
        let w = bin.len() as u32;
        if w == 0 || w > MAX_BV_WIDTH {
            return None;
        }
        if let Some(expect) = width {
            if expect != w {
                return None;
            }
        }
        let bits = bin.chars().rev().map(|c| c == '1').collect();
        return Some(BvTerm::Const { width: w, bits });
    }
    if let Some(w) = width {
        if atom.is_empty() || !atom.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let mut bits = vec![false; w as usize];
        // Parse arbitrary-width decimal into LSB-first bits by repeated division, failing on overflow.
        let mut digits: Vec<u8> = atom.bytes().map(|b| b - b'0').collect();
        for bit in bits.iter_mut() {
            let mut carry = 0u8;
            for d in digits.iter_mut() {
                let cur = carry * 10 + *d;
                *d = cur / 2;
                carry = cur % 2;
            }
            *bit = carry == 1;
            while digits.len() > 1 && digits[0] == 0 {
                digits.remove(0);
            }
        }
        if digits.iter().any(|d| *d != 0) {
            return None;
        }
        return Some(BvTerm::Const { width: w, bits });
    }
    None
}

// ----- Arbitrary-width constant folding (shares exact bit-slice semantics) -----

fn fold_bv_term(term: &BvTerm) -> BvTerm {
    let empty_bv = BTreeMap::new();
    let empty_bool = BTreeMap::new();
    let rebuilt = match term {
        BvTerm::Const { .. } | BvTerm::Var { .. } => return term.clone(),
        BvTerm::Not(a) => {
            let fa = fold_bv_term(a);
            match fa {
                BvTerm::Not(inner) => return *inner,
                other => BvTerm::Not(Box::new(other)),
            }
        }
        BvTerm::Neg(a) => BvTerm::Neg(Box::new(fold_bv_term(a))),
        BvTerm::And(a, b) => BvTerm::And(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Or(a, b) => BvTerm::Or(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Xor(a, b) => BvTerm::Xor(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Add(a, b) => BvTerm::Add(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Sub(a, b) => {
            let fa = fold_bv_term(a);
            let fb = fold_bv_term(b);
            if matches!(&fa, BvTerm::Const { bits, .. } if !bits.is_empty() && bits.iter().all(|&bit| bit))
            {
                match fb {
                    BvTerm::Not(inner) => return *inner,
                    other => return fold_bv_term(&BvTerm::Not(Box::new(other))),
                }
            }
            BvTerm::Sub(Box::new(fa), Box::new(fb))
        }
        BvTerm::Mul(a, b) => BvTerm::Mul(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::ZeroExtend { extra, arg } => BvTerm::ZeroExtend {
            extra: *extra,
            arg: Box::new(fold_bv_term(arg)),
        },
        BvTerm::SignExtend { extra, arg } => BvTerm::SignExtend {
            extra: *extra,
            arg: Box::new(fold_bv_term(arg)),
        },
        BvTerm::Extract { hi, lo, arg } => BvTerm::Extract {
            hi: *hi,
            lo: *lo,
            arg: Box::new(fold_bv_term(arg)),
        },
        BvTerm::Repeat { count, arg } => BvTerm::Repeat {
            count: *count,
            arg: Box::new(fold_bv_term(arg)),
        },
        BvTerm::RotateLeft { amount, arg } => BvTerm::RotateLeft {
            amount: *amount,
            arg: Box::new(fold_bv_term(arg)),
        },
        BvTerm::RotateRight { amount, arg } => BvTerm::RotateRight {
            amount: *amount,
            arg: Box::new(fold_bv_term(arg)),
        },
        BvTerm::Concat(a, b) => {
            BvTerm::Concat(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b)))
        }
        BvTerm::Ite(c, t, e) => {
            let fc = fold_bv_bool(c);
            let ft = fold_bv_term(t);
            let fe = fold_bv_term(e);
            match fc {
                BvBool::True => return ft,
                BvBool::False => return fe,
                _ if ft == fe => return ft,
                _ => BvTerm::Ite(Box::new(fc), Box::new(ft), Box::new(fe)),
            }
        }
        BvTerm::Shl(a, b) => BvTerm::Shl(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Lshr(a, b) => BvTerm::Lshr(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Ashr(a, b) => BvTerm::Ashr(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Udiv(a, b) => BvTerm::Udiv(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Urem(a, b) => BvTerm::Urem(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Sdiv(a, b) => BvTerm::Sdiv(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Srem(a, b) => BvTerm::Srem(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
        BvTerm::Smod(a, b) => BvTerm::Smod(Box::new(fold_bv_term(a)), Box::new(fold_bv_term(b))),
    };
    let all_const = match &rebuilt {
        BvTerm::Not(a)
        | BvTerm::Neg(a)
        | BvTerm::ZeroExtend { arg: a, .. }
        | BvTerm::SignExtend { arg: a, .. }
        | BvTerm::Extract { arg: a, .. }
        | BvTerm::Repeat { arg: a, .. }
        | BvTerm::RotateLeft { arg: a, .. }
        | BvTerm::RotateRight { arg: a, .. } => a.is_const(),
        BvTerm::And(a, b)
        | BvTerm::Or(a, b)
        | BvTerm::Xor(a, b)
        | BvTerm::Add(a, b)
        | BvTerm::Sub(a, b)
        | BvTerm::Mul(a, b)
        | BvTerm::Concat(a, b)
        | BvTerm::Shl(a, b)
        | BvTerm::Lshr(a, b)
        | BvTerm::Ashr(a, b)
        | BvTerm::Udiv(a, b)
        | BvTerm::Urem(a, b)
        | BvTerm::Sdiv(a, b)
        | BvTerm::Srem(a, b)
        | BvTerm::Smod(a, b) => a.is_const() && b.is_const(),
        _ => false,
    };
    if all_const {
        if let Some(bits) = eval_bv_term(&rebuilt, &empty_bv, &empty_bool) {
            return BvTerm::Const {
                width: bits.len() as u32,
                bits,
            };
        }
    }
    rebuilt
}

fn fold_bv_bool(form: &BvBool) -> BvBool {
    let empty_bv = BTreeMap::new();
    let empty_bool = BTreeMap::new();
    match form {
        BvBool::True | BvBool::False | BvBool::Var(_) => form.clone(),
        BvBool::Not(x) => match fold_bv_bool(x) {
            BvBool::True => BvBool::False,
            BvBool::False => BvBool::True,
            BvBool::Not(inner) => *inner,
            other => BvBool::Not(Box::new(other)),
        },
        BvBool::And(xs) => {
            let mut out = Vec::new();
            for x in xs {
                match fold_bv_bool(x) {
                    BvBool::True => {}
                    BvBool::False => return BvBool::False,
                    BvBool::And(ys) => out.extend(ys),
                    other => out.push(other),
                }
            }
            if out.is_empty() {
                BvBool::True
            } else if out.len() == 1 {
                out.pop().unwrap()
            } else {
                BvBool::And(out)
            }
        }
        BvBool::Or(xs) => {
            let mut out = Vec::new();
            for x in xs {
                match fold_bv_bool(x) {
                    BvBool::False => {}
                    BvBool::True => return BvBool::True,
                    BvBool::Or(ys) => out.extend(ys),
                    other => out.push(other),
                }
            }
            if out.is_empty() {
                BvBool::False
            } else if out.len() == 1 {
                out.pop().unwrap()
            } else {
                BvBool::Or(out)
            }
        }
        BvBool::Imp(a, b) => {
            let fa = fold_bv_bool(a);
            let fb = fold_bv_bool(b);
            match (&fa, &fb) {
                (BvBool::False, _) | (_, BvBool::True) => BvBool::True,
                (BvBool::True, _) => fb,
                (_, BvBool::False) => fold_bv_bool(&BvBool::Not(Box::new(fa))),
                _ => BvBool::Imp(Box::new(fa), Box::new(fb)),
            }
        }
        BvBool::EqBool(a, b) => {
            let fa = fold_bv_bool(a);
            let fb = fold_bv_bool(b);
            match (&fa, &fb) {
                (BvBool::True, BvBool::True) | (BvBool::False, BvBool::False) => BvBool::True,
                (BvBool::True, BvBool::False) | (BvBool::False, BvBool::True) => BvBool::False,
                (BvBool::True, _) => fb,
                (_, BvBool::True) => fa,
                (BvBool::False, _) => fold_bv_bool(&BvBool::Not(Box::new(fb))),
                (_, BvBool::False) => fold_bv_bool(&BvBool::Not(Box::new(fa))),
                _ if fa == fb => BvBool::True,
                _ => BvBool::EqBool(Box::new(fa), Box::new(fb)),
            }
        }
        BvBool::Ite(c, t, e) => {
            let fc = fold_bv_bool(c);
            let ft = fold_bv_bool(t);
            let fe = fold_bv_bool(e);
            match fc {
                BvBool::True => ft,
                BvBool::False => fe,
                _ if ft == fe => ft,
                _ => BvBool::Ite(Box::new(fc), Box::new(ft), Box::new(fe)),
            }
        }
        BvBool::EqBv(a, b) => fold_bv_pred(a, b, BvBool::EqBv, Some(true), &empty_bv, &empty_bool),
        BvBool::Ult(a, b) => fold_bv_pred(a, b, BvBool::Ult, Some(false), &empty_bv, &empty_bool),
        BvBool::Ule(a, b) => fold_bv_pred(a, b, BvBool::Ule, Some(true), &empty_bv, &empty_bool),
        BvBool::Ugt(a, b) => fold_bv_pred(a, b, BvBool::Ugt, Some(false), &empty_bv, &empty_bool),
        BvBool::Uge(a, b) => fold_bv_pred(a, b, BvBool::Uge, Some(true), &empty_bv, &empty_bool),
        BvBool::Slt(a, b) => fold_bv_pred(a, b, BvBool::Slt, Some(false), &empty_bv, &empty_bool),
        BvBool::Sle(a, b) => fold_bv_pred(a, b, BvBool::Sle, Some(true), &empty_bv, &empty_bool),
        BvBool::Sgt(a, b) => fold_bv_pred(a, b, BvBool::Sgt, Some(false), &empty_bv, &empty_bool),
        BvBool::Sge(a, b) => fold_bv_pred(a, b, BvBool::Sge, Some(true), &empty_bv, &empty_bool),
    }
}

fn fold_bv_pred(
    a: &BvTerm,
    b: &BvTerm,
    cons: fn(Box<BvTerm>, Box<BvTerm>) -> BvBool,
    reflexive_val: Option<bool>,
    empty_bv: &BTreeMap<String, Vec<bool>>,
    empty_bool: &BTreeMap<String, bool>,
) -> BvBool {
    let fa = fold_bv_term(a);
    let fb = fold_bv_term(b);
    if fa == fb {
        if let Some(val) = reflexive_val {
            return if val { BvBool::True } else { BvBool::False };
        }
    }
    let rebuilt = cons(Box::new(fa.clone()), Box::new(fb.clone()));
    if fa.is_const() && fb.is_const() {
        if let Some(val) = eval_bv_bool(&rebuilt, empty_bv, empty_bool) {
            return if val { BvBool::True } else { BvBool::False };
        }
    }
    rebuilt
}

fn verify_and_format_bv_model(
    formula: &BvBool,
    script: &ParsedScript,
    mut bv: BTreeMap<String, Vec<bool>>,
    mut boolean: BTreeMap<String, bool>,
) -> Option<BTreeMap<String, String>> {
    for (name, sort) in &script.decls {
        match sort {
            Sort::Bool => {
                boolean.entry(name.clone()).or_insert(false);
            }
            Sort::BitVec(width) => {
                bv.entry(name.clone())
                    .or_insert_with(|| vec![false; *width as usize]);
            }
            Sort::Int => return None,
        }
    }
    if eval_bv_bool(formula, &bv, &boolean) != Some(true) {
        return None;
    }

    let mut values = BTreeMap::new();
    for (name, sort) in &script.decls {
        let value = match sort {
            Sort::Bool => {
                if *boolean.get(name)? {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            }
            Sort::BitVec(_) => {
                let bits = bv.get(name)?;
                let mut value = String::from("#b");
                value.extend(bits.iter().rev().map(|bit| if *bit { '1' } else { '0' }));
                value
            }
            Sort::Int => return None,
        };
        values.insert(name.clone(), value);
    }
    Some(values)
}

fn blast_solve_bv_with_model(
    folded_formula: &BvBool,
    raw_formula: &BvBool,
    script: &ParsedScript,
    max_decisions: usize,
    deadline: Option<Instant>,
) -> (SmtAnswer, Option<BTreeMap<String, String>>) {
    if max_decisions == 0 || deadline.is_some_and(|dl| Instant::now() >= dl) {
        return (SmtAnswer::Unknown, None);
    }
    let mut blaster = SatBlaster::new();
    let Some(lit) = blast_bv_bool(folded_formula, &mut blaster, deadline) else {
        return (SmtAnswer::Unknown, None);
    };
    match lit {
        BlastLit::Const(false) => (SmtAnswer::Unsat, None),
        BlastLit::Const(true) => {
            if !script.decls.is_empty() && max_decisions < 2 {
                return (SmtAnswer::Sat, None);
            }
            let model =
                verify_and_format_bv_model(raw_formula, script, BTreeMap::new(), BTreeMap::new());
            (SmtAnswer::Sat, model)
        }
        BlastLit::Lit(l) => {
            if !blaster.add_clause(vec![l]) {
                return (SmtAnswer::Unknown, None);
            }
            let mut rem_fuel = max_decisions;
            let (answer, assignment) = blaster.solve_model_with_budget(&mut rem_fuel, deadline);
            if answer != SmtAnswer::Sat {
                return (answer, None);
            }
            if !script.decls.is_empty() && rem_fuel == 0 {
                return (SmtAnswer::Sat, None);
            }
            let model = assignment.and_then(|assignment| {
                let mut bv = BTreeMap::new();
                for (name, bits) in &blaster.bv_vars {
                    bv.insert(
                        name.clone(),
                        bits.iter()
                            .map(|variable| assignment.get(*variable as usize).copied())
                            .collect::<Option<_>>()?,
                    );
                }
                let mut boolean = BTreeMap::new();
                for (name, &variable) in &blaster.bool_vars {
                    boolean.insert(name.clone(), *assignment.get(variable as usize)?);
                }
                verify_and_format_bv_model(raw_formula, script, bv, boolean)
            });
            (SmtAnswer::Sat, model)
        }
    }
}

fn eval_bv_bool(
    form: &BvBool,
    bv: &BTreeMap<String, Vec<bool>>,
    boolean: &BTreeMap<String, bool>,
) -> Option<bool> {
    match form {
        BvBool::True => Some(true),
        BvBool::False => Some(false),
        BvBool::Var(v) => boolean.get(v).copied(),
        BvBool::Not(x) => Some(!eval_bv_bool(x, bv, boolean)?),
        BvBool::And(xs) => {
            for x in xs {
                if !eval_bv_bool(x, bv, boolean)? {
                    return Some(false);
                }
            }
            Some(true)
        }
        BvBool::Or(xs) => {
            for x in xs {
                if eval_bv_bool(x, bv, boolean)? {
                    return Some(true);
                }
            }
            Some(false)
        }
        BvBool::Imp(a, b) => Some(!eval_bv_bool(a, bv, boolean)? || eval_bv_bool(b, bv, boolean)?),
        BvBool::EqBool(a, b) => {
            Some(eval_bv_bool(a, bv, boolean)? == eval_bv_bool(b, bv, boolean)?)
        }
        BvBool::EqBv(a, b) => Some(eval_bv_term(a, bv, boolean)? == eval_bv_term(b, bv, boolean)?),
        BvBool::Ult(a, b) => Some(bv_bits_ult(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
        )),
        BvBool::Ule(a, b) => Some(!bv_bits_ult(
            &eval_bv_term(b, bv, boolean)?,
            &eval_bv_term(a, bv, boolean)?,
        )),
        BvBool::Ugt(a, b) => Some(bv_bits_ult(
            &eval_bv_term(b, bv, boolean)?,
            &eval_bv_term(a, bv, boolean)?,
        )),
        BvBool::Uge(a, b) => Some(!bv_bits_ult(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
        )),
        BvBool::Slt(a, b) => Some(bv_bits_slt(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
        )),
        BvBool::Sle(a, b) => Some(!bv_bits_slt(
            &eval_bv_term(b, bv, boolean)?,
            &eval_bv_term(a, bv, boolean)?,
        )),
        BvBool::Sgt(a, b) => Some(bv_bits_slt(
            &eval_bv_term(b, bv, boolean)?,
            &eval_bv_term(a, bv, boolean)?,
        )),
        BvBool::Sge(a, b) => Some(!bv_bits_slt(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
        )),
        BvBool::Ite(c, t, e) => {
            if eval_bv_bool(c, bv, boolean)? {
                eval_bv_bool(t, bv, boolean)
            } else {
                eval_bv_bool(e, bv, boolean)
            }
        }
    }
}

fn bv_bits_slt(a: &[bool], b: &[bool]) -> bool {
    let mut aa = a.to_vec();
    let mut bb = b.to_vec();
    if let Some(msb) = aa.last_mut() {
        *msb = !*msb;
    }
    if let Some(msb) = bb.last_mut() {
        *msb = !*msb;
    }
    bv_bits_ult(&aa, &bb)
}

fn bv_bits_ult(a: &[bool], b: &[bool]) -> bool {
    let n = a.len().max(b.len());
    for i in (0..n).rev() {
        let ai = *a.get(i).unwrap_or(&false);
        let bi = *b.get(i).unwrap_or(&false);
        if ai != bi {
            return !ai && bi;
        }
    }
    false
}

fn eval_bv_term(
    term: &BvTerm,
    bv: &BTreeMap<String, Vec<bool>>,
    boolean: &BTreeMap<String, bool>,
) -> Option<Vec<bool>> {
    match term {
        BvTerm::Const { bits, .. } => Some(bits.clone()),
        BvTerm::Var { name, .. } => bv.get(name).cloned(),
        BvTerm::Not(a) => Some(
            eval_bv_term(a, bv, boolean)?
                .into_iter()
                .map(|b| !b)
                .collect(),
        ),
        BvTerm::And(a, b) => bv_zip(
            eval_bv_term(a, bv, boolean)?,
            eval_bv_term(b, bv, boolean)?,
            |x, y| x & y,
        ),
        BvTerm::Or(a, b) => bv_zip(
            eval_bv_term(a, bv, boolean)?,
            eval_bv_term(b, bv, boolean)?,
            |x, y| x | y,
        ),
        BvTerm::Xor(a, b) => bv_zip(
            eval_bv_term(a, bv, boolean)?,
            eval_bv_term(b, bv, boolean)?,
            |x, y| x ^ y,
        ),
        BvTerm::Neg(a) => Some(bv_neg_bits(&eval_bv_term(a, bv, boolean)?)),
        BvTerm::Add(a, b) => Some(bv_add_bits(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
        )),
        BvTerm::Sub(a, b) => Some(bv_sub_bits(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
        )),
        BvTerm::Mul(a, b) => Some(bv_mul_bits(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
        )),
        BvTerm::ZeroExtend { extra, arg } => {
            let mut bits = eval_bv_term(arg, bv, boolean)?;
            bits.resize(bits.len() + *extra as usize, false);
            Some(bits)
        }
        BvTerm::SignExtend { extra, arg } => {
            let mut bits = eval_bv_term(arg, bv, boolean)?;
            let sign = *bits.last().unwrap_or(&false);
            bits.resize(bits.len() + *extra as usize, sign);
            Some(bits)
        }
        BvTerm::Extract { hi, lo, arg } => {
            let bits = eval_bv_term(arg, bv, boolean)?;
            Some(bits[*lo as usize..=*hi as usize].to_vec())
        }
        BvTerm::Repeat { count, arg } => {
            let bits = eval_bv_term(arg, bv, boolean)?;
            let mut out = Vec::with_capacity(bits.len() * (*count as usize));
            for _ in 0..*count {
                out.extend_from_slice(&bits);
            }
            Some(out)
        }
        BvTerm::RotateLeft { amount, arg } => {
            let mut bits = eval_bv_term(arg, bv, boolean)?;
            if !bits.is_empty() {
                let k = (*amount as usize) % bits.len();
                // LSB-first vector: rotating bit positions left by k moves old MSB to index 0.
                bits.rotate_right(k);
            }
            Some(bits)
        }
        BvTerm::RotateRight { amount, arg } => {
            let mut bits = eval_bv_term(arg, bv, boolean)?;
            if !bits.is_empty() {
                let k = (*amount as usize) % bits.len();
                bits.rotate_left(k);
            }
            Some(bits)
        }
        BvTerm::Concat(a, b) => {
            // SMT concat: first arg is high bits.
            let hi = eval_bv_term(a, bv, boolean)?;
            let mut lo = eval_bv_term(b, bv, boolean)?;
            lo.extend(hi);
            Some(lo)
        }
        BvTerm::Ite(c, t, e) => {
            if eval_bv_bool(c, bv, boolean)? {
                eval_bv_term(t, bv, boolean)
            } else {
                eval_bv_term(e, bv, boolean)
            }
        }
        BvTerm::Shl(a, s) => Some(bv_shl_bits(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(s, bv, boolean)?,
        )),
        BvTerm::Lshr(a, s) => Some(bv_lshr_bits(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(s, bv, boolean)?,
            false,
        )),
        BvTerm::Ashr(a, s) => Some(bv_lshr_bits(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(s, bv, boolean)?,
            true,
        )),
        BvTerm::Udiv(a, b) => Some(
            bv_udiv_rem_bits(
                &eval_bv_term(a, bv, boolean)?,
                &eval_bv_term(b, bv, boolean)?,
            )
            .0,
        ),
        BvTerm::Urem(a, b) => Some(
            bv_udiv_rem_bits(
                &eval_bv_term(a, bv, boolean)?,
                &eval_bv_term(b, bv, boolean)?,
            )
            .1,
        ),
        BvTerm::Sdiv(a, b) => Some(bv_sdiv_bits(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
            false,
        )),
        BvTerm::Srem(a, b) => Some(bv_sdiv_bits(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
            true,
        )),
        BvTerm::Smod(a, b) => Some(bv_smod_bits(
            &eval_bv_term(a, bv, boolean)?,
            &eval_bv_term(b, bv, boolean)?,
        )),
    }
}

fn shift_amount(shift: &[bool], width: usize) -> usize {
    let mut amt = 0usize;
    for (i, &bit) in shift.iter().enumerate() {
        if !bit {
            continue;
        }
        if i >= usize::BITS as usize {
            return width;
        }
        let step = 1usize << i;
        if step >= width {
            return width;
        }
        amt = amt.saturating_add(step);
        if amt >= width {
            return width;
        }
    }
    amt
}

fn bv_shl_bits(a: &[bool], s: &[bool]) -> Vec<bool> {
    let width = a.len();
    let amt = shift_amount(s, width);
    if amt >= width {
        return vec![false; width];
    }
    let mut out = vec![false; width];
    out[amt..width].copy_from_slice(&a[..(width - amt)]);
    out
}

fn bv_lshr_bits(a: &[bool], s: &[bool], arithmetic: bool) -> Vec<bool> {
    let width = a.len();
    let fill = arithmetic && *a.last().unwrap_or(&false);
    let amt = shift_amount(s, width);
    if amt >= width {
        return vec![fill; width];
    }
    let mut out = vec![fill; width];
    out[..(width - amt)].copy_from_slice(&a[amt..width]);
    out
}

fn bv_neg_bits(a: &[bool]) -> Vec<bool> {
    let not: Vec<bool> = a.iter().map(|b| !*b).collect();
    bv_add_bits(&not, &one_bit(a.len()))
}

fn bv_sub_bits(a: &[bool], b: &[bool]) -> Vec<bool> {
    let not: Vec<bool> = b.iter().map(|x| !*x).collect();
    bv_add_bits(&bv_add_bits(a, &not), &one_bit(a.len()))
}

fn bv_udiv_rem_bits(a: &[bool], b: &[bool]) -> (Vec<bool>, Vec<bool>) {
    let width = a.len();
    if b.iter().all(|&bit| !bit) {
        return (vec![true; width], a.to_vec());
    }
    let mut rem_bits = vec![false; width];
    let mut quot = vec![false; width];
    for i in (0..width).rev() {
        rem_bits.rotate_right(1);
        rem_bits[0] = a[i];
        if !bv_bits_ult(&rem_bits, b) {
            quot[i] = true;
            rem_bits = bv_sub_bits(&rem_bits, b);
        }
    }
    (quot, rem_bits)
}

fn bv_sdiv_bits(a: &[bool], b: &[bool], rem: bool) -> Vec<bool> {
    let sa = *a.last().unwrap_or(&false);
    let sb = *b.last().unwrap_or(&false);
    let abs_a = if sa { bv_neg_bits(a) } else { a.to_vec() };
    let abs_b = if sb { bv_neg_bits(b) } else { b.to_vec() };
    let (q, r) = bv_udiv_rem_bits(&abs_a, &abs_b);
    if rem {
        if sa {
            bv_neg_bits(&r)
        } else {
            r
        }
    } else if sa ^ sb {
        bv_neg_bits(&q)
    } else {
        q
    }
}

fn bv_smod_bits(a: &[bool], b: &[bool]) -> Vec<bool> {
    let sa = *a.last().unwrap_or(&false);
    let sb = *b.last().unwrap_or(&false);
    let abs_a = if sa { bv_neg_bits(a) } else { a.to_vec() };
    let abs_b = if sb { bv_neg_bits(b) } else { b.to_vec() };
    let (_, u) = bv_udiv_rem_bits(&abs_a, &abs_b);
    if u.iter().all(|&bit| !bit) {
        return u;
    }
    match (sa, sb) {
        (false, false) => u,
        (true, false) => bv_add_bits(&bv_neg_bits(&u), b),
        (false, true) => bv_add_bits(&u, b),
        (true, true) => bv_neg_bits(&u),
    }
}

fn bv_zip(a: Vec<bool>, b: Vec<bool>, f: impl Fn(bool, bool) -> bool) -> Option<Vec<bool>> {
    if a.len() != b.len() {
        return None;
    }
    Some(a.into_iter().zip(b).map(|(x, y)| f(x, y)).collect())
}

fn one_bit(width: usize) -> Vec<bool> {
    let mut v = vec![false; width];
    if width > 0 {
        v[0] = true;
    }
    v
}

fn bv_add_bits(a: &[bool], b: &[bool]) -> Vec<bool> {
    let n = a.len();
    let mut out = vec![false; n];
    let mut carry = false;
    for i in 0..n {
        let ai = a[i];
        let bi = *b.get(i).unwrap_or(&false);
        out[i] = ai ^ bi ^ carry;
        carry = (ai && bi) || (ai && carry) || (bi && carry);
    }
    out
}

fn bv_mul_bits(a: &[bool], b: &[bool]) -> Vec<bool> {
    let n = a.len();
    let mut acc = vec![false; n];
    for i in 0..n {
        if b[i] {
            let mut row = vec![false; n];
            row[i..n].copy_from_slice(&a[..(n - i)]);
            acc = bv_add_bits(&acc, &row);
        }
    }
    acc
}

/// Recognizes unsigned addition overflow comparisons `a < b`:
/// - `(x + y) < x` or `(x + y) < y`  ===  `carry_out(x, y)`
/// - `(~y) < x` (i.e. `(2^w - 1 - y) < x`, equivalently `x + y >= 2^w`)  ===  `carry_out(x, y)`
///
/// Because `SatBlaster::blast_xor` and `blast_and` are commutative, both forms emit the
/// exact same carry-out CNF literal, eliminating 64-bit ripple-carry SAT blowup.
fn try_blast_uadd_overflow_ult(
    a: &BvTerm,
    b: &BvTerm,
    sat: &mut SatBlaster,
    deadline: Option<Instant>,
) -> Option<Option<BlastLit>> {
    let pair = match a {
        BvTerm::Add(x, y) if x.as_ref() == b || y.as_ref() == b => Some((x.as_ref(), y.as_ref())),
        BvTerm::Not(y) => Some((b, y.as_ref())),
        _ => None,
    }?;
    let (p, q) = pair;
    let res = (|| {
        let pp = blast_bv_term(p, sat, deadline)?;
        let qq = blast_bv_term(q, sat, deadline)?;
        sat.blast_add_with_carry(&pp, &qq).map(|(_, carry)| carry)
    })();
    Some(res)
}

fn blast_bv_bool(
    form: &BvBool,
    sat: &mut SatBlaster,
    deadline: Option<Instant>,
) -> Option<BlastLit> {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return None;
    }
    if let Some(&cached) = sat.bool_memo.get(form) {
        return Some(cached);
    }
    let out = match form {
        BvBool::True => BlastLit::Const(true),
        BvBool::False => BlastLit::Const(false),
        BvBool::Var(v) => BlastLit::Lit(sat.bool_var(v)?),
        BvBool::Not(x) => blast_bv_bool(x, sat, deadline)?.negate(),
        BvBool::And(xs) => {
            let mut acc = BlastLit::Const(true);
            for x in xs {
                let rhs = blast_bv_bool(x, sat, deadline)?;
                acc = sat.blast_and(acc, rhs)?;
            }
            acc
        }
        BvBool::Or(xs) => {
            let mut acc = BlastLit::Const(false);
            for x in xs {
                let rhs = blast_bv_bool(x, sat, deadline)?;
                acc = sat.blast_or(acc, rhs)?;
            }
            acc
        }
        BvBool::Imp(a, b) => {
            let na = blast_bv_bool(a, sat, deadline)?.negate();
            let rhs = blast_bv_bool(b, sat, deadline)?;
            sat.blast_or(na, rhs)?
        }
        BvBool::EqBool(a, b) => {
            let la = blast_bv_bool(a, sat, deadline)?;
            let lb = blast_bv_bool(b, sat, deadline)?;
            sat.blast_eq_lit(la, lb)?
        }
        BvBool::EqBv(a, b) => {
            let aa = blast_bv_term(a, sat, deadline)?;
            let bb = blast_bv_term(b, sat, deadline)?;
            sat.blast_eq_bv(&aa, &bb)?
        }
        BvBool::Ult(a, b) => {
            if let Some(carry) = try_blast_uadd_overflow_ult(a, b, sat, deadline) {
                carry?
            } else {
                let aa = blast_bv_term(a, sat, deadline)?;
                let bb = blast_bv_term(b, sat, deadline)?;
                sat.blast_ult(&aa, &bb)?
            }
        }
        BvBool::Ule(a, b) => {
            if let Some(carry) = try_blast_uadd_overflow_ult(b, a, sat, deadline) {
                carry?.negate()
            } else {
                let aa = blast_bv_term(a, sat, deadline)?;
                let bb = blast_bv_term(b, sat, deadline)?;
                sat.blast_ult(&bb, &aa)?.negate()
            }
        }
        BvBool::Ugt(a, b) => {
            if let Some(carry) = try_blast_uadd_overflow_ult(b, a, sat, deadline) {
                carry?
            } else {
                let aa = blast_bv_term(a, sat, deadline)?;
                let bb = blast_bv_term(b, sat, deadline)?;
                sat.blast_ult(&bb, &aa)?
            }
        }
        BvBool::Uge(a, b) => {
            if let Some(carry) = try_blast_uadd_overflow_ult(a, b, sat, deadline) {
                carry?.negate()
            } else {
                let aa = blast_bv_term(a, sat, deadline)?;
                let bb = blast_bv_term(b, sat, deadline)?;
                sat.blast_ult(&aa, &bb)?.negate()
            }
        }
        BvBool::Slt(a, b) => {
            let aa = blast_flip_msb(blast_bv_term(a, sat, deadline)?);
            let bb = blast_flip_msb(blast_bv_term(b, sat, deadline)?);
            sat.blast_ult(&aa, &bb)?
        }
        BvBool::Sle(a, b) => {
            let aa = blast_flip_msb(blast_bv_term(a, sat, deadline)?);
            let bb = blast_flip_msb(blast_bv_term(b, sat, deadline)?);
            sat.blast_ult(&bb, &aa)?.negate()
        }
        BvBool::Sgt(a, b) => {
            let aa = blast_flip_msb(blast_bv_term(a, sat, deadline)?);
            let bb = blast_flip_msb(blast_bv_term(b, sat, deadline)?);
            sat.blast_ult(&bb, &aa)?
        }
        BvBool::Sge(a, b) => {
            let aa = blast_flip_msb(blast_bv_term(a, sat, deadline)?);
            let bb = blast_flip_msb(blast_bv_term(b, sat, deadline)?);
            sat.blast_ult(&aa, &bb)?.negate()
        }
        BvBool::Ite(c, t, e) => {
            let lc = blast_bv_bool(c, sat, deadline)?;
            let lt = blast_bv_bool(t, sat, deadline)?;
            let le = blast_bv_bool(e, sat, deadline)?;
            sat.blast_ite(lc, lt, le)?
        }
    };
    sat.bool_memo.insert(form.clone(), out);
    Some(out)
}

fn blast_bv_term(
    term: &BvTerm,
    sat: &mut SatBlaster,
    deadline: Option<Instant>,
) -> Option<Vec<BlastLit>> {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return None;
    }
    if let Some(cached) = sat.bv_memo.get(term) {
        return Some(cached.clone());
    }
    let out = match term {
        BvTerm::Const { bits, .. } => bits.iter().map(|b| BlastLit::Const(*b)).collect(),
        BvTerm::Var { width, name } => sat.bv_var(name, *width)?,
        BvTerm::Not(a) => blast_bv_term(a, sat, deadline)?
            .into_iter()
            .map(BlastLit::negate)
            .collect(),
        BvTerm::And(a, b) => {
            let aa = blast_bv_term(a, sat, deadline)?;
            let bb = blast_bv_term(b, sat, deadline)?;
            sat.blast_bv_zip(&aa, &bb, SatBlaster::blast_and)?
        }
        BvTerm::Or(a, b) => {
            let aa = blast_bv_term(a, sat, deadline)?;
            let bb = blast_bv_term(b, sat, deadline)?;
            sat.blast_bv_zip(&aa, &bb, SatBlaster::blast_or)?
        }
        BvTerm::Xor(a, b) => {
            let aa = blast_bv_term(a, sat, deadline)?;
            let bb = blast_bv_term(b, sat, deadline)?;
            sat.blast_bv_zip(&aa, &bb, SatBlaster::blast_xor)?
        }
        BvTerm::Neg(a) => {
            let bits = blast_bv_term(a, sat, deadline)?;
            blast_neg_bits(sat, &bits)?
        }
        BvTerm::Add(a, b) => {
            let aa = blast_bv_term(a, sat, deadline)?;
            let bb = blast_bv_term(b, sat, deadline)?;
            sat.blast_add(&aa, &bb)?
        }
        BvTerm::Sub(a, b) => {
            let aa = blast_bv_term(a, sat, deadline)?;
            let bb = blast_bv_term(b, sat, deadline)?;
            blast_sub_bits(sat, &aa, &bb)?
        }
        BvTerm::Mul(a, b) => {
            let aa = blast_bv_term(a, sat, deadline)?;
            let bb = blast_bv_term(b, sat, deadline)?;
            sat.blast_mul(&aa, &bb, deadline)?
        }
        BvTerm::ZeroExtend { extra, arg } => {
            let mut bits = blast_bv_term(arg, sat, deadline)?;
            bits.resize(bits.len() + *extra as usize, BlastLit::Const(false));
            bits
        }
        BvTerm::SignExtend { extra, arg } => {
            let mut bits = blast_bv_term(arg, sat, deadline)?;
            let sign = *bits.last().unwrap_or(&BlastLit::Const(false));
            bits.resize(bits.len() + *extra as usize, sign);
            bits
        }
        BvTerm::Extract { hi, lo, arg } => {
            let bits = blast_bv_term(arg, sat, deadline)?;
            bits[*lo as usize..=*hi as usize].to_vec()
        }
        BvTerm::Repeat { count, arg } => {
            let bits = blast_bv_term(arg, sat, deadline)?;
            let mut out = Vec::with_capacity(bits.len() * (*count as usize));
            for _ in 0..*count {
                out.extend_from_slice(&bits);
            }
            out
        }
        BvTerm::RotateLeft { amount, arg } => {
            let mut bits = blast_bv_term(arg, sat, deadline)?;
            if !bits.is_empty() {
                let k = (*amount as usize) % bits.len();
                bits.rotate_right(k);
            }
            bits
        }
        BvTerm::RotateRight { amount, arg } => {
            let mut bits = blast_bv_term(arg, sat, deadline)?;
            if !bits.is_empty() {
                let k = (*amount as usize) % bits.len();
                bits.rotate_left(k);
            }
            bits
        }
        BvTerm::Concat(a, b) => {
            let hi = blast_bv_term(a, sat, deadline)?;
            let mut lo = blast_bv_term(b, sat, deadline)?;
            lo.extend(hi);
            lo
        }
        BvTerm::Ite(c, t, e) => {
            let lc = blast_bv_bool(c, sat, deadline)?;
            let tt = blast_bv_term(t, sat, deadline)?;
            let ee = blast_bv_term(e, sat, deadline)?;
            if tt.len() != ee.len() {
                return None;
            }
            let mut out = Vec::with_capacity(tt.len());
            for i in 0..tt.len() {
                out.push(sat.blast_ite(lc, tt[i], ee[i])?);
            }
            out
        }
        BvTerm::Shl(a, s) => blast_shift(sat, a, s, ShiftKind::Shl, deadline)?,
        BvTerm::Lshr(a, s) => blast_shift(sat, a, s, ShiftKind::Lshr, deadline)?,
        BvTerm::Ashr(a, s) => blast_shift(sat, a, s, ShiftKind::Ashr, deadline)?,
        BvTerm::Udiv(a, b) => blast_udiv(sat, a, b, false, deadline)?,
        BvTerm::Urem(a, b) => blast_udiv(sat, a, b, true, deadline)?,
        BvTerm::Sdiv(a, b) => blast_sdiv(sat, a, b, false, deadline)?,
        BvTerm::Srem(a, b) => blast_sdiv(sat, a, b, true, deadline)?,
        BvTerm::Smod(a, b) => blast_smod(sat, a, b, deadline)?,
    };
    sat.bv_memo.insert(term.clone(), out.clone());
    Some(out)
}

fn blast_flip_msb(mut bits: Vec<BlastLit>) -> Vec<BlastLit> {
    if let Some(msb) = bits.last_mut() {
        *msb = msb.negate();
    }
    bits
}

enum ShiftKind {
    Shl,
    Lshr,
    Ashr,
}

fn blast_shift(
    sat: &mut SatBlaster,
    a: &BvTerm,
    s: &BvTerm,
    kind: ShiftKind,
    deadline: Option<Instant>,
) -> Option<Vec<BlastLit>> {
    let mut cur = blast_bv_term(a, sat, deadline)?;
    let shift = blast_bv_term(s, sat, deadline)?;
    let width = cur.len();
    let fill = match kind {
        ShiftKind::Ashr => *cur.last().unwrap_or(&BlastLit::Const(false)),
        _ => BlastLit::Const(false),
    };
    let mut stage = 1usize;
    for bit in &shift {
        if stage >= width {
            let mut next = Vec::with_capacity(width);
            for c in &cur {
                next.push(sat.blast_ite(*bit, fill, *c)?);
            }
            cur = next;
            continue;
        }
        let mut next = vec![fill; width];
        match kind {
            ShiftKind::Shl => {
                next[..stage].fill(BlastLit::Const(false));
                next[stage..width].copy_from_slice(&cur[..(width - stage)]);
            }
            ShiftKind::Lshr | ShiftKind::Ashr => {
                next[..(width - stage)].copy_from_slice(&cur[stage..width]);
            }
        }
        let mut muxed = Vec::with_capacity(width);
        for i in 0..width {
            muxed.push(sat.blast_ite(*bit, next[i], cur[i])?);
        }
        cur = muxed;
        stage = stage.saturating_mul(2);
    }
    Some(cur)
}

fn blast_udiv(
    sat: &mut SatBlaster,
    a: &BvTerm,
    b: &BvTerm,
    rem: bool,
    deadline: Option<Instant>,
) -> Option<Vec<BlastLit>> {
    let aa = blast_bv_term(a, sat, deadline)?;
    let bb = blast_bv_term(b, sat, deadline)?;
    if aa.len() != bb.len() {
        return None;
    }
    blast_udiv_bits(sat, &aa, &bb, rem, deadline)
}

fn blast_sub_bits(sat: &mut SatBlaster, a: &[BlastLit], b: &[BlastLit]) -> Option<Vec<BlastLit>> {
    let not: Vec<BlastLit> = b.iter().copied().map(BlastLit::negate).collect();
    let sum = sat.blast_add(a, &not)?;
    let mut one = vec![BlastLit::Const(false); sum.len()];
    if !one.is_empty() {
        one[0] = BlastLit::Const(true);
    }
    sat.blast_add(&sum, &one)
}

fn blast_sdiv(
    sat: &mut SatBlaster,
    a: &BvTerm,
    b: &BvTerm,
    rem: bool,
    deadline: Option<Instant>,
) -> Option<Vec<BlastLit>> {
    let aa = blast_bv_term(a, sat, deadline)?;
    let bb = blast_bv_term(b, sat, deadline)?;
    let sa = *aa.last()?;
    let sb = *bb.last()?;
    let abs_a = blast_abs(sat, &aa, sa)?;
    let abs_b = blast_abs(sat, &bb, sb)?;
    let u = blast_udiv_bits(sat, &abs_a, &abs_b, rem, deadline)?;
    let neg = blast_neg_bits(sat, &u)?;
    let sel = if rem { sa } else { sat.blast_xor(sa, sb)? };
    let mut out = Vec::with_capacity(u.len());
    for i in 0..u.len() {
        out.push(sat.blast_ite(sel, neg[i], u[i])?);
    }
    Some(out)
}

fn blast_smod(
    sat: &mut SatBlaster,
    a: &BvTerm,
    b: &BvTerm,
    deadline: Option<Instant>,
) -> Option<Vec<BlastLit>> {
    let aa = blast_bv_term(a, sat, deadline)?;
    let bb = blast_bv_term(b, sat, deadline)?;
    let sa = *aa.last()?;
    let sb = *bb.last()?;
    let abs_a = blast_abs(sat, &aa, sa)?;
    let abs_b = blast_abs(sat, &bb, sb)?;
    let u = blast_udiv_bits(sat, &abs_a, &abs_b, true, deadline)?;
    let mut u_zero = BlastLit::Const(true);
    for &bit in &u {
        u_zero = sat.blast_and(u_zero, bit.negate())?;
    }
    let neg_u = blast_neg_bits(sat, &u)?;
    let neg_u_plus_b = sat.blast_add(&neg_u, &bb)?;
    let u_plus_b = sat.blast_add(&u, &bb)?;
    // Case selection when u != 0:
    //   sa=0, sb=0 -> u
    //   sa=1, sb=0 -> -u + b
    //   sa=0, sb=1 -> u + b
    //   sa=1, sb=1 -> -u
    let mut out = Vec::with_capacity(u.len());
    for i in 0..u.len() {
        let sb0 = sat.blast_ite(sa, neg_u_plus_b[i], u[i])?;
        let sb1 = sat.blast_ite(sa, neg_u[i], u_plus_b[i])?;
        let nz = sat.blast_ite(sb, sb1, sb0)?;
        out.push(sat.blast_ite(u_zero, u[i], nz)?);
    }
    Some(out)
}

fn blast_udiv_bits(
    sat: &mut SatBlaster,
    aa: &[BlastLit],
    bb: &[BlastLit],
    rem: bool,
    deadline: Option<Instant>,
) -> Option<Vec<BlastLit>> {
    let width = aa.len();
    let mut b_zero = BlastLit::Const(true);
    for bit in bb {
        b_zero = sat.blast_and(b_zero, bit.negate())?;
    }
    let mut rem_bits = vec![BlastLit::Const(false); width];
    let mut quot = vec![BlastLit::Const(false); width];
    for i in (0..width).rev() {
        if (i & 15) == 0 && deadline.is_some_and(|dl| Instant::now() >= dl) {
            return None;
        }
        rem_bits.rotate_right(1);
        rem_bits[0] = aa[i];
        let ge = sat.blast_ult(&rem_bits, bb)?.negate();
        quot[i] = ge;
        let sub = blast_sub_bits(sat, &rem_bits, bb)?;
        let mut next = Vec::with_capacity(width);
        for j in 0..width {
            next.push(sat.blast_ite(ge, sub[j], rem_bits[j])?);
        }
        rem_bits = next;
    }
    let mut out = if rem { rem_bits } else { quot };
    let div0 = if rem {
        aa.to_vec()
    } else {
        vec![BlastLit::Const(true); width]
    };
    for i in 0..width {
        out[i] = sat.blast_ite(b_zero, div0[i], out[i])?;
    }
    Some(out)
}

fn blast_abs(sat: &mut SatBlaster, bits: &[BlastLit], sign: BlastLit) -> Option<Vec<BlastLit>> {
    let neg = blast_neg_bits(sat, bits)?;
    let mut out = Vec::with_capacity(bits.len());
    for i in 0..bits.len() {
        out.push(sat.blast_ite(sign, neg[i], bits[i])?);
    }
    Some(out)
}

fn blast_neg_bits(sat: &mut SatBlaster, bits: &[BlastLit]) -> Option<Vec<BlastLit>> {
    let not: Vec<BlastLit> = bits.iter().copied().map(BlastLit::negate).collect();
    let mut one = vec![BlastLit::Const(false); not.len()];
    if !one.is_empty() {
        one[0] = BlastLit::Const(true);
    }
    sat.blast_add(&not, &one)
}

// ----- SAT / CDCL -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlastLit {
    Const(bool),
    Lit(i32),
}

impl BlastLit {
    fn negate(self) -> Self {
        match self {
            Self::Const(b) => Self::Const(!b),
            Self::Lit(l) => Self::Lit(-l),
        }
    }
}

struct SatBlaster {
    next_var: i32,
    clauses: Vec<Vec<i32>>,
    bool_vars: BTreeMap<String, i32>,
    bv_vars: BTreeMap<String, Vec<i32>>,
    bv_memo: BTreeMap<BvTerm, Vec<BlastLit>>,
    bool_memo: BTreeMap<BvBool, BlastLit>,
    and_gates: BTreeMap<(i32, i32), i32>,
    xor_gates: BTreeMap<(i32, i32), i32>,
    overflow: bool,
}

impl SatBlaster {
    fn new() -> Self {
        Self {
            next_var: 1,
            clauses: Vec::new(),
            bool_vars: BTreeMap::new(),
            bv_vars: BTreeMap::new(),
            bv_memo: BTreeMap::new(),
            bool_memo: BTreeMap::new(),
            and_gates: BTreeMap::new(),
            xor_gates: BTreeMap::new(),
            overflow: false,
        }
    }

    fn fresh(&mut self) -> Option<i32> {
        if self.next_var as usize > MAX_SAT_VARS {
            self.overflow = true;
            return None;
        }
        let v = self.next_var;
        self.next_var += 1;
        Some(v)
    }

    fn add_clause(&mut self, clause: Vec<i32>) -> bool {
        if self.clauses.len() >= MAX_SAT_CLAUSES {
            self.overflow = true;
            return false;
        }
        self.clauses.push(clause);
        true
    }

    fn bool_var(&mut self, name: &str) -> Option<i32> {
        if let Some(&v) = self.bool_vars.get(name) {
            return Some(v);
        }
        let v = self.fresh()?;
        self.bool_vars.insert(name.to_string(), v);
        Some(v)
    }

    fn bv_var(&mut self, name: &str, width: u32) -> Option<Vec<BlastLit>> {
        if let Some(bits) = self.bv_vars.get(name) {
            return Some(bits.iter().copied().map(BlastLit::Lit).collect());
        }
        let mut bits = Vec::with_capacity(width as usize);
        for _ in 0..width {
            bits.push(self.fresh()?);
        }
        self.bv_vars.insert(name.to_string(), bits.clone());
        Some(bits.into_iter().map(BlastLit::Lit).collect())
    }

    fn blast_and(&mut self, a: BlastLit, b: BlastLit) -> Option<BlastLit> {
        match (a, b) {
            (BlastLit::Const(false), _) | (_, BlastLit::Const(false)) => {
                Some(BlastLit::Const(false))
            }
            (BlastLit::Const(true), x) | (x, BlastLit::Const(true)) => Some(x),
            (BlastLit::Lit(x), BlastLit::Lit(y)) if x == y => Some(a),
            (BlastLit::Lit(x), BlastLit::Lit(y)) if x == -y => Some(BlastLit::Const(false)),
            (BlastLit::Lit(x), BlastLit::Lit(y)) => {
                let key = if x < y { (x, y) } else { (y, x) };
                if let Some(&z) = self.and_gates.get(&key) {
                    return Some(BlastLit::Lit(z));
                }
                let z = self.fresh()?;
                if !self.add_clause(vec![-z, x])
                    || !self.add_clause(vec![-z, y])
                    || !self.add_clause(vec![z, -x, -y])
                {
                    return None;
                }
                self.and_gates.insert(key, z);
                Some(BlastLit::Lit(z))
            }
        }
    }

    fn blast_or(&mut self, a: BlastLit, b: BlastLit) -> Option<BlastLit> {
        Some(self.blast_and(a.negate(), b.negate())?.negate())
    }

    fn blast_xor(&mut self, a: BlastLit, b: BlastLit) -> Option<BlastLit> {
        match (a, b) {
            (BlastLit::Const(false), x) | (x, BlastLit::Const(false)) => Some(x),
            (BlastLit::Const(true), x) | (x, BlastLit::Const(true)) => Some(x.negate()),
            (BlastLit::Lit(x), BlastLit::Lit(y)) if x == y => Some(BlastLit::Const(false)),
            (BlastLit::Lit(x), BlastLit::Lit(y)) if x == -y => Some(BlastLit::Const(true)),
            (BlastLit::Lit(x), BlastLit::Lit(y)) => {
                let vx = x.abs();
                let vy = y.abs();
                let neg = (x < 0) ^ (y < 0);
                let key = if vx < vy { (vx, vy) } else { (vy, vx) };
                if let Some(&z) = self.xor_gates.get(&key) {
                    return Some(BlastLit::Lit(if neg { -z } else { z }));
                }
                let z = self.fresh()?;
                if !self.add_clause(vec![-z, vx, vy])
                    || !self.add_clause(vec![-z, -vx, -vy])
                    || !self.add_clause(vec![z, -vx, vy])
                    || !self.add_clause(vec![z, vx, -vy])
                {
                    return None;
                }
                self.xor_gates.insert(key, z);
                Some(BlastLit::Lit(if neg { -z } else { z }))
            }
        }
    }

    fn blast_eq_lit(&mut self, a: BlastLit, b: BlastLit) -> Option<BlastLit> {
        self.blast_xor(a, b).map(BlastLit::negate)
    }

    fn blast_ite(&mut self, c: BlastLit, t: BlastLit, e: BlastLit) -> Option<BlastLit> {
        match c {
            BlastLit::Const(true) => Some(t),
            BlastLit::Const(false) => Some(e),
            BlastLit::Lit(_) if t == e => Some(t),
            BlastLit::Lit(_) => {
                let a = self.blast_and(c, t)?;
                let b = self.blast_and(c.negate(), e)?;
                self.blast_or(a, b)
            }
        }
    }

    fn blast_bv_zip(
        &mut self,
        a: &[BlastLit],
        b: &[BlastLit],
        mut f: impl FnMut(&mut Self, BlastLit, BlastLit) -> Option<BlastLit>,
    ) -> Option<Vec<BlastLit>> {
        if a.len() != b.len() {
            return None;
        }
        let mut out = Vec::with_capacity(a.len());
        for i in 0..a.len() {
            out.push(f(self, a[i], b[i])?);
        }
        Some(out)
    }

    fn blast_add(&mut self, a: &[BlastLit], b: &[BlastLit]) -> Option<Vec<BlastLit>> {
        self.blast_add_with_carry(a, b).map(|(out, _)| out)
    }

    fn blast_add_with_carry(
        &mut self,
        a: &[BlastLit],
        b: &[BlastLit],
    ) -> Option<(Vec<BlastLit>, BlastLit)> {
        if a.len() != b.len() {
            return None;
        }
        let mut out = Vec::with_capacity(a.len());
        let mut carry = BlastLit::Const(false);
        for i in 0..a.len() {
            let axb = self.blast_xor(a[i], b[i])?;
            let sum = self.blast_xor(axb, carry)?;
            let c1 = self.blast_and(a[i], b[i])?;
            let c2 = self.blast_and(axb, carry)?;
            carry = self.blast_or(c1, c2)?;
            out.push(sum);
        }
        Some((out, carry))
    }

    fn blast_mul(
        &mut self,
        a: &[BlastLit],
        b: &[BlastLit],
        deadline: Option<Instant>,
    ) -> Option<Vec<BlastLit>> {
        let n = a.len();
        if n != b.len() {
            return None;
        }
        let mut acc = vec![BlastLit::Const(false); n];
        for (i, &bi) in b.iter().enumerate() {
            if (i & 15) == 0 && deadline.is_some_and(|dl| Instant::now() >= dl) {
                return None;
            }
            if bi == BlastLit::Const(false) {
                continue;
            }
            let mut row = vec![BlastLit::Const(false); n];
            for j in i..n {
                row[j] = self.blast_and(a[j - i], bi)?;
            }
            acc = self.blast_add(&acc, &row)?;
        }
        Some(acc)
    }

    fn blast_eq_bv(&mut self, a: &[BlastLit], b: &[BlastLit]) -> Option<BlastLit> {
        if a.len() != b.len() {
            return None;
        }
        let mut acc = BlastLit::Const(true);
        for i in 0..a.len() {
            let eq = self.blast_eq_lit(a[i], b[i])?;
            acc = self.blast_and(acc, eq)?;
        }
        Some(acc)
    }

    fn blast_ult(&mut self, a: &[BlastLit], b: &[BlastLit]) -> Option<BlastLit> {
        if a.len() != b.len() {
            return None;
        }
        let mut lt = BlastLit::Const(false);
        let mut eq = BlastLit::Const(true);
        for i in (0..a.len()).rev() {
            let a_lt_b = self.blast_and(a[i].negate(), b[i])?;
            let this = self.blast_and(eq, a_lt_b)?;
            lt = self.blast_or(lt, this)?;
            let bit_eq = self.blast_eq_lit(a[i], b[i])?;
            eq = self.blast_and(eq, bit_eq)?;
        }
        Some(lt)
    }

    fn solve_with_limit(&self, max_decisions: usize, deadline: Option<Instant>) -> SmtAnswer {
        let mut fuel = max_decisions;
        self.solve_model_with_budget(&mut fuel, deadline).0
    }

    fn solve_model_with_budget(
        &self,
        rem_fuel: &mut usize,
        deadline: Option<Instant>,
    ) -> (SmtAnswer, Option<Vec<bool>>) {
        if self.overflow || *rem_fuel == 0 || deadline.is_some_and(|dl| Instant::now() >= dl) {
            return (SmtAnswer::Unknown, None);
        }
        let nvars = self.next_var as usize - 1;
        if nvars == 0 {
            *rem_fuel = rem_fuel.saturating_sub(1);
            return if self.clauses.iter().any(|c| c.is_empty()) {
                (SmtAnswer::Unsat, None)
            } else {
                (SmtAnswer::Sat, Some(vec![false]))
            };
        }
        let mut solver = super::cdcl::CnfSolver::new(nvars);
        for clause in &self.clauses {
            if !solver.add_clause(clause.clone()) {
                return (SmtAnswer::Unknown, None);
            }
        }
        let before = *rem_fuel;
        match solver.solve_with_deadline(rem_fuel, deadline) {
            super::cdcl::Result::Sat(values) => {
                if *rem_fuel == before {
                    *rem_fuel = rem_fuel.saturating_sub(1);
                }
                let mut model = vec![false; nvars + 1];
                for (i, bit) in values.into_iter().enumerate() {
                    if i + 1 < model.len() {
                        model[i + 1] = bit;
                    }
                }
                (SmtAnswer::Sat, Some(model))
            }
            super::cdcl::Result::Unsat => {
                if *rem_fuel == before {
                    *rem_fuel = rem_fuel.saturating_sub(1);
                }
                (SmtAnswer::Unsat, None)
            }
            super::cdcl::Result::Unknown => (SmtAnswer::Unknown, None),
        }
    }
}

// ---------------------------------------------------------------------------
// QF_LIA (Conflict-Core CDCL(T) over Octagon + Dual Simplex + Scoped let/ite)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct Lin {
    constant: Rat,
    coeffs: BTreeMap<String, Rat>,
}

impl Lin {
    fn zero() -> Self {
        Self {
            constant: Rat::zero(),
            coeffs: BTreeMap::new(),
        }
    }

    fn constant(n: i128) -> Self {
        Self {
            constant: Rat::int(n),
            coeffs: BTreeMap::new(),
        }
    }

    fn var(name: &str) -> Self {
        let mut coeffs = BTreeMap::new();
        coeffs.insert(name.to_string(), Rat::int(1));
        Self {
            constant: Rat::zero(),
            coeffs,
        }
    }

    fn is_constant(&self) -> bool {
        self.coeffs.values().all(|c| c.is_zero())
    }

    fn cleanup(&mut self) {
        self.coeffs.retain(|_, c| !c.is_zero());
    }

    fn checked_add(&self, other: &Self) -> Option<Self> {
        let mut out = self.clone();
        out.constant = out.constant.checked_add(other.constant)?;
        for (k, v) in &other.coeffs {
            let cur = out.coeffs.get(k).copied().unwrap_or_else(Rat::zero);
            out.coeffs.insert(k.clone(), cur.checked_add(*v)?);
        }
        out.cleanup();
        Some(out)
    }

    fn checked_sub(&self, other: &Self) -> Option<Self> {
        self.checked_add(&other.checked_scale(Rat::int(-1))?)
    }

    fn checked_scale(&self, s: Rat) -> Option<Self> {
        let mut out = Self {
            constant: self.constant.checked_mul(s)?,
            coeffs: BTreeMap::new(),
        };
        for (k, v) in &self.coeffs {
            out.coeffs.insert(k.clone(), v.checked_mul(s)?);
        }
        out.cleanup();
        Some(out)
    }

    fn eval(&self, sample: &BTreeMap<String, Rat>) -> Option<Rat> {
        let mut acc = self.constant;
        for (k, c) in &self.coeffs {
            let v = sample.get(k).copied().unwrap_or_else(Rat::zero);
            acc = acc.checked_add(c.checked_mul(v)?)?;
        }
        Some(acc)
    }
}

#[derive(Clone, Debug)]
enum LiaForm {
    True,
    False,
    AtomLe(Lin),
    AtomEq(Lin),
    BoolVar(String),
    Not(Box<LiaForm>),
    And(Vec<LiaForm>),
    Or(Vec<LiaForm>),
}

#[derive(Clone, Debug)]
enum LiaLocal {
    Bool(LiaForm),
    Int(Lin),
}

struct LiaEnv<'a> {
    decls: &'a BTreeMap<String, Sort>,
    defs: &'a BTreeMap<String, DefineFun>,
    expanding: BTreeSet<String>,
    locals: BTreeMap<String, LiaLocal>,
    next_ite_id: usize,
    aux_int_vars: Vec<String>,
    side_constraints: Vec<LiaForm>,
}

impl<'a> LiaEnv<'a> {
    fn new(decls: &'a BTreeMap<String, Sort>, defs: &'a BTreeMap<String, DefineFun>) -> Self {
        Self {
            decls,
            defs,
            expanding: BTreeSet::new(),
            locals: BTreeMap::new(),
            next_ite_id: 0,
            aux_int_vars: Vec::new(),
            side_constraints: Vec::new(),
        }
    }

    fn snapshot_ite(&self) -> (usize, usize, usize) {
        (
            self.next_ite_id,
            self.aux_int_vars.len(),
            self.side_constraints.len(),
        )
    }

    fn restore_ite(&mut self, snap: (usize, usize, usize)) {
        self.next_ite_id = snap.0;
        self.aux_int_vars.truncate(snap.1);
        self.side_constraints.truncate(snap.2);
    }

    fn alloc_aux_int(&mut self) -> String {
        loop {
            let name = format!("__lia_ite_{}", self.next_ite_id);
            self.next_ite_id += 1;
            if !self.decls.contains_key(&name) && !self.defs.contains_key(&name) {
                self.aux_int_vars.push(name.clone());
                return name;
            }
        }
    }

    fn elab_let_bindings(&mut self, binds_sexp: &Sexp) -> Option<BTreeMap<String, LiaLocal>> {
        let binds = binds_sexp.list()?;
        if binds.is_empty() {
            return None;
        }
        // Parallel SMT-LIB2 `let`: evaluate all RHS bindings in the outer scope first.
        let mut evaluated = Vec::with_capacity(binds.len());
        let mut seen = BTreeSet::new();
        for b in binds {
            let pair = b.list()?;
            if pair.len() != 2 {
                return None;
            }
            let name = pair[0].atom()?.to_string();
            if !seen.insert(name.clone()) {
                return None;
            }
            let snap = self.snapshot_ite();
            let val = if let Some(lin) = self.elab_lin(&pair[1]) {
                LiaLocal::Int(lin)
            } else {
                self.restore_ite(snap);
                if let Some(form) = self.elab_form(&pair[1]) {
                    LiaLocal::Bool(form)
                } else {
                    self.restore_ite(snap);
                    return None;
                }
            };
            evaluated.push((name, val));
        }
        let mut next = self.locals.clone();
        for (name, val) in evaluated {
            next.insert(name, val);
        }
        Some(next)
    }

    fn prepare_call_locals(
        &mut self,
        params: &[(String, Sort)],
        args: &[Sexp],
    ) -> Option<BTreeMap<String, LiaLocal>> {
        if params.len() != args.len() {
            return None;
        }
        let mut call_locals = BTreeMap::new();
        for ((pname, psort), arg) in params.iter().zip(args) {
            match psort {
                Sort::Bool => {
                    call_locals.insert(pname.clone(), LiaLocal::Bool(self.elab_form(arg)?));
                }
                Sort::Int => {
                    call_locals.insert(pname.clone(), LiaLocal::Int(self.elab_lin(arg)?));
                }
                Sort::BitVec(_) => return None,
            }
        }
        Some(call_locals)
    }

    fn elab_form(&mut self, sexp: &Sexp) -> Option<LiaForm> {
        if let Some(a) = sexp.atom() {
            return match a {
                "true" => Some(LiaForm::True),
                "false" => Some(LiaForm::False),
                name => {
                    if let Some(local) = self.locals.get(name) {
                        return match local {
                            LiaLocal::Bool(f) => Some(f.clone()),
                            LiaLocal::Int(_) => None,
                        };
                    }
                    if let Some(def) = self.defs.get(name) {
                        if def.sort != Sort::Bool || !def.params.is_empty() {
                            return None;
                        }
                        if !self.expanding.insert(name.to_string()) {
                            return None;
                        }
                        let body = def.body.clone();
                        let saved = std::mem::take(&mut self.locals);
                        let out = self.elab_form(&body);
                        self.locals = saved;
                        self.expanding.remove(name);
                        return out;
                    }
                    match self.decls.get(name) {
                        Some(Sort::Bool) => Some(LiaForm::BoolVar(name.to_string())),
                        _ => None,
                    }
                }
            };
        }
        let list = sexp.list()?;
        if list.is_empty() {
            return None;
        }
        if list[0].atom() == Some("let") {
            if list.len() != 3 {
                return None;
            }
            let next = self.elab_let_bindings(&list[1])?;
            let saved = std::mem::replace(&mut self.locals, next);
            let out = self.elab_form(&list[2]);
            self.locals = saved;
            return out;
        }
        let op = list[0].atom()?;
        if let Some(def) = self.defs.get(op) {
            if !def.params.is_empty() {
                if def.sort != Sort::Bool {
                    return None;
                }
                let params = def.params.clone();
                let body = def.body.clone();
                let call_locals = self.prepare_call_locals(&params, &list[1..])?;
                if !self.expanding.insert(op.to_string()) {
                    return None;
                }
                let saved = std::mem::replace(&mut self.locals, call_locals);
                let out = self.elab_form(&body);
                self.locals = saved;
                self.expanding.remove(op);
                return out;
            }
        }
        match op {
            "not" if list.len() == 2 => Some(LiaForm::Not(Box::new(self.elab_form(&list[1])?))),
            "and" => {
                let mut xs = Vec::new();
                for x in &list[1..] {
                    xs.push(self.elab_form(x)?);
                }
                Some(LiaForm::And(xs))
            }
            "or" => {
                let mut xs = Vec::new();
                for x in &list[1..] {
                    xs.push(self.elab_form(x)?);
                }
                Some(LiaForm::Or(xs))
            }
            "=>" if list.len() >= 3 => {
                let mut acc = self.elab_form(list.last()?)?;
                for x in list[1..list.len() - 1].iter().rev() {
                    acc = LiaForm::Or(vec![LiaForm::Not(Box::new(self.elab_form(x)?)), acc]);
                }
                Some(acc)
            }
            "xor" if list.len() >= 3 => {
                let mut acc = self.elab_form(&list[1])?;
                for x in &list[2..] {
                    let rhs = self.elab_form(x)?;
                    acc = LiaForm::And(vec![
                        LiaForm::Or(vec![acc.clone(), rhs.clone()]),
                        LiaForm::Not(Box::new(LiaForm::And(vec![acc, rhs]))),
                    ]);
                }
                Some(acc)
            }
            "ite" if list.len() == 4 => {
                let c = self.elab_form(&list[1])?;
                let t = self.elab_form(&list[2])?;
                let e = self.elab_form(&list[3])?;
                Some(LiaForm::Or(vec![
                    LiaForm::And(vec![c.clone(), t]),
                    LiaForm::And(vec![LiaForm::Not(Box::new(c)), e]),
                ]))
            }
            "=" if list.len() >= 3 => self.elab_lia_eq(list),
            "<" | "<=" | ">" | ">=" if list.len() == 3 => {
                let a = self.elab_lin(&list[1])?;
                let b = self.elab_lin(&list[2])?;
                lia_cmp(op, a, b)
            }
            "distinct" if list.len() >= 3 => {
                let mut parts = Vec::new();
                for i in 1..list.len() {
                    for j in (i + 1)..list.len() {
                        let eq = self.elab_eq_pair(&list[i], &list[j])?;
                        parts.push(LiaForm::Not(Box::new(eq)));
                    }
                }
                Some(LiaForm::And(parts))
            }
            _ => None,
        }
    }

    fn elab_lia_eq(&mut self, list: &[Sexp]) -> Option<LiaForm> {
        let mut parts = Vec::new();
        for x in &list[2..] {
            parts.push(self.elab_eq_pair(&list[1], x)?);
        }
        Some(LiaForm::And(parts))
    }

    fn elab_eq_pair(&mut self, a: &Sexp, b: &Sexp) -> Option<LiaForm> {
        let snap = self.snapshot_ite();
        if let (Some(la), Some(lb)) = (self.elab_lin(a), self.elab_lin(b)) {
            return Some(LiaForm::AtomEq(la.checked_sub(&lb)?));
        }
        self.restore_ite(snap);
        self.bool_eq(a, b)
    }

    fn bool_eq(&mut self, a: &Sexp, b: &Sexp) -> Option<LiaForm> {
        let fa = self.elab_form(a)?;
        let fb = self.elab_form(b)?;
        Some(LiaForm::Or(vec![
            LiaForm::And(vec![fa.clone(), fb.clone()]),
            LiaForm::And(vec![LiaForm::Not(Box::new(fa)), LiaForm::Not(Box::new(fb))]),
        ]))
    }

    fn elab_lin(&mut self, sexp: &Sexp) -> Option<Lin> {
        if let Some(a) = sexp.atom() {
            if let Ok(n) = a.parse::<i128>() {
                return Some(Lin::constant(n));
            }
            if let Some(local) = self.locals.get(a) {
                return match local {
                    LiaLocal::Int(lin) => Some(lin.clone()),
                    LiaLocal::Bool(_) => None,
                };
            }
            if let Some(def) = self.defs.get(a) {
                if def.sort != Sort::Int || !def.params.is_empty() {
                    return None;
                }
                if !self.expanding.insert(a.to_string()) {
                    return None;
                }
                let body = def.body.clone();
                let saved = std::mem::take(&mut self.locals);
                let out = self.elab_lin(&body);
                self.locals = saved;
                self.expanding.remove(a);
                return out;
            }
            return match self.decls.get(a) {
                Some(Sort::Int) => Some(Lin::var(a)),
                _ => None,
            };
        }
        let list = sexp.list()?;
        if list.is_empty() {
            return None;
        }
        if list[0].atom() == Some("let") {
            if list.len() != 3 {
                return None;
            }
            let next = self.elab_let_bindings(&list[1])?;
            let saved = std::mem::replace(&mut self.locals, next);
            let out = self.elab_lin(&list[2]);
            self.locals = saved;
            return out;
        }
        let op = list[0].atom()?;
        if let Some(def) = self.defs.get(op) {
            if !def.params.is_empty() {
                if def.sort != Sort::Int {
                    return None;
                }
                let params = def.params.clone();
                let body = def.body.clone();
                let call_locals = self.prepare_call_locals(&params, &list[1..])?;
                if !self.expanding.insert(op.to_string()) {
                    return None;
                }
                let saved = std::mem::replace(&mut self.locals, call_locals);
                let out = self.elab_lin(&body);
                self.locals = saved;
                self.expanding.remove(op);
                return out;
            }
        }
        match op {
            "+" => {
                if list.len() < 2 {
                    return None;
                }
                let mut acc = Lin::zero();
                for x in &list[1..] {
                    acc = acc.checked_add(&self.elab_lin(x)?)?;
                }
                Some(acc)
            }
            "-" if list.len() == 2 => {
                if list[1].atom() == Some("170141183460469231731687303715884105728")
                    && !self
                        .locals
                        .contains_key("170141183460469231731687303715884105728")
                    && !self
                        .defs
                        .contains_key("170141183460469231731687303715884105728")
                    && !self
                        .decls
                        .contains_key("170141183460469231731687303715884105728")
                {
                    return Some(Lin::constant(i128::MIN));
                }
                self.elab_lin(&list[1])?.checked_scale(Rat::int(-1))
            }
            "-" if list.len() >= 3 => {
                let mut acc = self.elab_lin(&list[1])?;
                for x in &list[2..] {
                    acc = acc.checked_sub(&self.elab_lin(x)?)?;
                }
                Some(acc)
            }
            "*" => {
                if list.len() < 2 {
                    return None;
                }
                let mut acc = Lin::constant(1);
                for x in &list[1..] {
                    let t = self.elab_lin(x)?;
                    acc = mul_lin(&acc, &t)?;
                }
                Some(acc)
            }
            "ite" if list.len() == 4 => {
                // Elaborate scoped `(ite cond then_int else_int)` in-place with lexical
                // `let` bindings in scope, introducing a fresh auxiliary Int variable.
                let cond = self.elab_form(&list[1])?;
                let then_lin = self.elab_lin(&list[2])?;
                let else_lin = self.elab_lin(&list[3])?;
                if then_lin == else_lin {
                    return Some(then_lin);
                }
                let aux = self.alloc_aux_int();
                let aux_var = Lin::var(&aux);
                let eq_then = LiaForm::AtomEq(aux_var.checked_sub(&then_lin)?);
                let eq_else = LiaForm::AtomEq(aux_var.checked_sub(&else_lin)?);
                self.side_constraints.push(LiaForm::Or(vec![
                    LiaForm::Not(Box::new(cond.clone())),
                    eq_then,
                ]));
                self.side_constraints.push(LiaForm::Or(vec![cond, eq_else]));
                Some(aux_var)
            }
            _ => None,
        }
    }
}

fn mul_lin(a: &Lin, b: &Lin) -> Option<Lin> {
    if a.is_constant() {
        if !a.constant.is_integer() {
            return None;
        }
        return b.checked_scale(a.constant);
    }
    if b.is_constant() {
        if !b.constant.is_integer() {
            return None;
        }
        return a.checked_scale(b.constant);
    }
    None
}

fn lia_cmp(op: &str, a: Lin, b: Lin) -> Option<LiaForm> {
    let diff = a.checked_sub(&b)?;
    match op {
        "<=" => Some(LiaForm::AtomLe(diff)),
        "<" => Some(LiaForm::AtomLe(diff.checked_add(&Lin::constant(1))?)),
        ">=" => Some(LiaForm::AtomLe(diff.checked_scale(Rat::int(-1))?)),
        ">" => Some(LiaForm::AtomLe(
            diff.checked_scale(Rat::int(-1))?
                .checked_add(&Lin::constant(1))?,
        )),
        _ => None,
    }
}

fn solve_qf_lia_with_model(
    script: &ParsedScript,
    max_decisions: usize,
    deadline: Option<Instant>,
) -> (SmtAnswer, Option<BTreeMap<String, String>>) {
    solve_lia_cdclt(script, max_decisions, deadline)
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LiaAtomKey {
    BoolVar(String),
    Le {
        constant: (i128, i128),
        coeffs: BTreeMap<String, (i128, i128)>,
    },
}

#[derive(Clone, Debug)]
enum LiaAtom {
    BoolVar(String),
    Le(Lin),
}

fn atom_key(form: &LiaForm) -> Option<(LiaAtomKey, LiaAtom)> {
    match form {
        LiaForm::BoolVar(name) => Some((
            LiaAtomKey::BoolVar(name.clone()),
            LiaAtom::BoolVar(name.clone()),
        )),
        LiaForm::AtomLe(lin) => {
            let coeffs = lin
                .coeffs
                .iter()
                .filter(|(_, r)| !r.is_zero())
                .map(|(k, r)| (k.clone(), (r.n, r.d)))
                .collect();
            Some((
                LiaAtomKey::Le {
                    constant: (lin.constant.n, lin.constant.d),
                    coeffs,
                },
                LiaAtom::Le(lin.clone()),
            ))
        }
        _ => None,
    }
}

fn solve_lia_cdclt(
    script: &ParsedScript,
    max_decisions: usize,
    deadline: Option<Instant>,
) -> (SmtAnswer, Option<BTreeMap<String, String>>) {
    if max_decisions == 0 || deadline.is_some_and(|dl| Instant::now() >= dl) {
        return (SmtAnswer::Unknown, None);
    }
    for sort in script
        .decls
        .values()
        .chain(script.defs.values().map(|d| &d.sort))
    {
        if !matches!(sort, Sort::Bool | Sort::Int) {
            return (SmtAnswer::Unknown, None);
        }
    }

    let mut env = LiaEnv::new(&script.decls, &script.defs);
    let mut parts = Vec::with_capacity(script.asserts.len());
    for a in &script.asserts {
        if deadline.is_some_and(|dl| Instant::now() >= dl) {
            return (SmtAnswer::Unknown, None);
        }
        let Some(f) = env.elab_form(a) else {
            return (SmtAnswer::Unknown, None);
        };
        parts.push(f);
    }
    parts.extend(env.side_constraints);
    let raw_formula = LiaForm::And(parts);

    let mut vars: Vec<String> = script
        .decls
        .iter()
        .filter(|(_, sort)| **sort == Sort::Int)
        .map(|(name, _)| name.clone())
        .collect();
    vars.extend(env.aux_int_vars);
    vars.sort();
    vars.dedup();

    let (answer, solved_model, rem_fuel) =
        solve_lia_formula_cdclt(&raw_formula, &vars, max_decisions, deadline);
    if answer != SmtAnswer::Sat {
        return (answer, None);
    }
    let Some((ints, booleans)) = solved_model else {
        return (SmtAnswer::Sat, None);
    };
    if !script.decls.is_empty() && rem_fuel == 0 {
        return (SmtAnswer::Sat, None);
    }
    let mut model = BTreeMap::new();
    for (name, sort) in &script.decls {
        match sort {
            Sort::Int => {
                let v = ints.get(name).copied().unwrap_or(0);
                model.insert(name.clone(), format_smt_int(v));
            }
            Sort::Bool => {
                let bit = booleans.get(name).copied().unwrap_or(false);
                model.insert(name.clone(), if bit { "true" } else { "false" }.into());
            }
            Sort::BitVec(_) => return (SmtAnswer::Unknown, None),
        }
    }
    (SmtAnswer::Sat, Some(model))
}

#[allow(clippy::type_complexity)]
fn solve_lia_formula_cdclt(
    raw_formula: &LiaForm,
    vars: &[String],
    max_decisions: usize,
    deadline: Option<Instant>,
) -> (
    SmtAnswer,
    Option<(BTreeMap<String, i128>, BTreeMap<String, bool>)>,
    usize,
) {
    let simplified = simplify_lia(raw_formula.clone());
    let Some(expanded) = expand_lia_equalities(simplified) else {
        return (SmtAnswer::Unknown, None, max_decisions);
    };
    let formula = simplify_lia(expanded);

    let mut atom_map: BTreeMap<LiaAtomKey, usize> = BTreeMap::new();
    let mut atoms: Vec<LiaAtom> = Vec::new();
    collect_lia_atoms(&formula, &mut atom_map, &mut atoms);

    let mut solver = super::cdcl::CnfSolver::new(atoms.len());
    if encode_lia_formula(&formula, &atom_map, &mut solver).is_none() {
        return (SmtAnswer::Unknown, None, max_decisions);
    }

    let mut fuel = max_decisions;
    loop {
        if deadline.is_some_and(|dl| Instant::now() >= dl) {
            return (SmtAnswer::Unknown, None, fuel);
        }
        if fuel == 0 {
            return (SmtAnswer::Unknown, None, fuel);
        }
        let before = fuel;
        match solver.solve_with_deadline(&mut fuel, deadline) {
            super::cdcl::Result::Unsat => return (SmtAnswer::Unsat, None, fuel),
            super::cdcl::Result::Unknown => return (SmtAnswer::Unknown, None, fuel),
            super::cdcl::Result::Sat(assign) => {
                if fuel == before {
                    fuel = fuel.saturating_sub(1);
                }
                let mut relevant = BTreeSet::new();
                collect_relevant_lia_atoms(&formula, true, &atom_map, &assign, &mut relevant);
                let mut constraints = Vec::new();
                let mut lit_for_id: Vec<i32> = Vec::new();
                let mut active_var_set: BTreeSet<String> = BTreeSet::new();
                for &i in &relevant {
                    let atom = &atoms[i];
                    let truth = assign.get(i).copied().unwrap_or(false);
                    let sat_lit = if truth {
                        (i as i32) + 1
                    } else {
                        -((i as i32) + 1)
                    };
                    if let LiaAtom::Le(lin) = atom {
                        let cid = constraints.len();
                        let Some(named) = le_atom_constraint(lin, truth, cid) else {
                            return (SmtAnswer::Unknown, None, fuel);
                        };
                        for k in named.coeffs.keys() {
                            active_var_set.insert(k.clone());
                        }
                        constraints.push(named);
                        lit_for_id.push(sat_lit);
                    }
                }
                let active_vars: Vec<String> = active_var_set.into_iter().collect();

                let theory_result = if constraints.is_empty() {
                    let mut zeros = BTreeMap::new();
                    for v in vars {
                        zeros.insert(v.clone(), 0);
                    }
                    LiaSolveResult::Sat(zeros)
                } else {
                    if fuel == 0 {
                        return (SmtAnswer::Unknown, None, fuel);
                    }
                    let res = super::simplex::solve_lia_conjunction_with_deadline(
                        &active_vars,
                        &constraints,
                        fuel,
                        deadline,
                    );
                    fuel = fuel.saturating_sub(1);
                    res
                };

                match theory_result {
                    LiaSolveResult::Sat(mut ints) => {
                        for v in vars {
                            ints.entry(v.clone()).or_insert(0);
                        }
                        let mut integers = BTreeMap::new();
                        for (name, value) in &ints {
                            integers.insert(name.clone(), Rat::int(*value));
                        }
                        let mut booleans = BTreeMap::new();
                        for (i, atom) in atoms.iter().enumerate() {
                            if let LiaAtom::BoolVar(name) = atom {
                                booleans
                                    .insert(name.clone(), assign.get(i).copied().unwrap_or(false));
                            }
                        }
                        if !eval_lia_form(raw_formula, &integers, &booleans) {
                            return (SmtAnswer::Unknown, None, fuel);
                        }
                        return (SmtAnswer::Sat, Some((ints, booleans)), fuel);
                    }
                    LiaSolveResult::Unsat(core) => {
                        let conflict_clause: Vec<i32> =
                            if !core.is_empty() && core.iter().all(|&cid| cid < lit_for_id.len()) {
                                core.iter().map(|&cid| -lit_for_id[cid]).collect()
                            } else if !lit_for_id.is_empty() {
                                lit_for_id.iter().map(|&lit| -lit).collect()
                            } else {
                                let mut block = Vec::with_capacity(atoms.len());
                                for i in 0..atoms.len() {
                                    let lit = (i as i32) + 1;
                                    if assign.get(i).copied().unwrap_or(false) {
                                        block.push(-lit);
                                    } else {
                                        block.push(lit);
                                    }
                                }
                                block
                            };
                        if !solver.add_clause(conflict_clause) {
                            return (SmtAnswer::Unknown, None, fuel);
                        }
                    }
                    LiaSolveResult::Unknown => return (SmtAnswer::Unknown, None, fuel),
                }
            }
        }
    }
}

fn expand_lia_equalities(form: LiaForm) -> Option<LiaForm> {
    Some(match form {
        LiaForm::AtomEq(lin) => {
            let neg = lin.checked_scale(Rat::int(-1))?;
            LiaForm::And(vec![LiaForm::AtomLe(lin), LiaForm::AtomLe(neg)])
        }
        LiaForm::Not(x) => LiaForm::Not(Box::new(expand_lia_equalities(*x)?)),
        LiaForm::And(xs) => LiaForm::And(
            xs.into_iter()
                .map(expand_lia_equalities)
                .collect::<Option<Vec<_>>>()?,
        ),
        LiaForm::Or(xs) => LiaForm::Or(
            xs.into_iter()
                .map(expand_lia_equalities)
                .collect::<Option<Vec<_>>>()?,
        ),
        other => other,
    })
}

fn eval_lia_skel(form: &LiaForm, atom_map: &BTreeMap<LiaAtomKey, usize>, assign: &[bool]) -> bool {
    match form {
        LiaForm::True => true,
        LiaForm::False => false,
        LiaForm::AtomLe(_) | LiaForm::BoolVar(_) => atom_key(form)
            .and_then(|(k, _)| atom_map.get(&k).copied())
            .and_then(|idx| assign.get(idx).copied())
            .unwrap_or(false),
        LiaForm::AtomEq(_) => false,
        LiaForm::Not(x) => !eval_lia_skel(x, atom_map, assign),
        LiaForm::And(xs) => xs.iter().all(|x| eval_lia_skel(x, atom_map, assign)),
        LiaForm::Or(xs) => xs.iter().any(|x| eval_lia_skel(x, atom_map, assign)),
    }
}

fn lia_theory_atom_weight(form: &LiaForm) -> usize {
    match form {
        LiaForm::True | LiaForm::False | LiaForm::BoolVar(_) => 0,
        LiaForm::AtomLe(_) | LiaForm::AtomEq(_) => 1,
        LiaForm::Not(x) => lia_theory_atom_weight(x),
        LiaForm::And(xs) | LiaForm::Or(xs) => xs.iter().map(lia_theory_atom_weight).sum(),
    }
}

/// DPLL(T) relevancy filter: collects only those `LiaAtom::Le` atoms needed to
/// justify the propositional assignment `assign` on `form`, avoiding dead
/// implications whose guards are already falsified by Boolean variables.
fn collect_relevant_lia_atoms(
    form: &LiaForm,
    want_true: bool,
    atom_map: &BTreeMap<LiaAtomKey, usize>,
    assign: &[bool],
    out: &mut BTreeSet<usize>,
) {
    match (form, want_true) {
        (LiaForm::True | LiaForm::False | LiaForm::BoolVar(_) | LiaForm::AtomEq(_), _) => {}
        (LiaForm::AtomLe(_), _) => {
            if let Some((k, _)) = atom_key(form) {
                if let Some(&idx) = atom_map.get(&k) {
                    out.insert(idx);
                }
            }
        }
        (LiaForm::Not(x), val) => collect_relevant_lia_atoms(x, !val, atom_map, assign, out),
        (LiaForm::And(xs), true) => {
            for x in xs {
                collect_relevant_lia_atoms(x, true, atom_map, assign, out);
            }
        }
        (LiaForm::Or(xs), false) => {
            for x in xs {
                collect_relevant_lia_atoms(x, false, atom_map, assign, out);
            }
        }
        (LiaForm::Or(xs), true) => {
            let best = xs
                .iter()
                .filter(|x| eval_lia_skel(x, atom_map, assign))
                .min_by_key(|x| lia_theory_atom_weight(x));
            if let Some(chosen) = best {
                collect_relevant_lia_atoms(chosen, true, atom_map, assign, out);
            }
        }
        (LiaForm::And(xs), false) => {
            let best = xs
                .iter()
                .filter(|x| !eval_lia_skel(x, atom_map, assign))
                .min_by_key(|x| lia_theory_atom_weight(x));
            if let Some(chosen) = best {
                collect_relevant_lia_atoms(chosen, false, atom_map, assign, out);
            }
        }
    }
}

fn collect_lia_atoms(
    form: &LiaForm,
    atom_map: &mut BTreeMap<LiaAtomKey, usize>,
    atoms: &mut Vec<LiaAtom>,
) {
    match form {
        LiaForm::AtomLe(_) | LiaForm::BoolVar(_) => {
            if let Some((key, atom)) = atom_key(form) {
                atom_map.entry(key).or_insert_with(|| {
                    let idx = atoms.len();
                    atoms.push(atom);
                    idx
                });
            }
        }
        LiaForm::AtomEq(_) => {}
        LiaForm::Not(x) => collect_lia_atoms(x, atom_map, atoms),
        LiaForm::And(xs) | LiaForm::Or(xs) => {
            for x in xs {
                collect_lia_atoms(x, atom_map, atoms);
            }
        }
        LiaForm::True | LiaForm::False => {}
    }
}

fn encode_lia_formula(
    form: &LiaForm,
    atom_map: &BTreeMap<LiaAtomKey, usize>,
    solver: &mut super::cdcl::CnfSolver,
) -> Option<()> {
    let lit = lia_form_lit(form, atom_map, solver)?;
    match lit {
        BlastLit::Const(true) => Some(()),
        BlastLit::Const(false) => {
            if !solver.add_clause(Vec::new()) {
                return None;
            }
            Some(())
        }
        BlastLit::Lit(l) => {
            if !solver.add_clause(vec![l]) {
                return None;
            }
            Some(())
        }
    }
}

fn lia_form_lit(
    form: &LiaForm,
    atom_map: &BTreeMap<LiaAtomKey, usize>,
    solver: &mut super::cdcl::CnfSolver,
) -> Option<BlastLit> {
    match form {
        LiaForm::True => Some(BlastLit::Const(true)),
        LiaForm::False => Some(BlastLit::Const(false)),
        LiaForm::AtomLe(_) | LiaForm::BoolVar(_) => {
            let (key, _) = atom_key(form)?;
            let &idx = atom_map.get(&key)?;
            Some(BlastLit::Lit(i32::try_from(idx + 1).ok()?))
        }
        LiaForm::AtomEq(_) => None,
        LiaForm::Not(x) => Some(lia_form_lit(x, atom_map, solver)?.negate()),
        LiaForm::And(xs) => {
            let mut acc = BlastLit::Const(true);
            for x in xs {
                let rhs = lia_form_lit(x, atom_map, solver)?;
                acc = tseitin_and(solver, acc, rhs)?;
            }
            Some(acc)
        }
        LiaForm::Or(xs) => {
            let mut acc = BlastLit::Const(false);
            for x in xs {
                let rhs = lia_form_lit(x, atom_map, solver)?;
                acc = tseitin_or(solver, acc, rhs)?;
            }
            Some(acc)
        }
    }
}

fn tseitin_and(solver: &mut super::cdcl::CnfSolver, a: BlastLit, b: BlastLit) -> Option<BlastLit> {
    match (a, b) {
        (BlastLit::Const(false), _) | (_, BlastLit::Const(false)) => Some(BlastLit::Const(false)),
        (BlastLit::Const(true), x) | (x, BlastLit::Const(true)) => Some(x),
        (BlastLit::Lit(x), BlastLit::Lit(y)) if x == y => Some(a),
        (BlastLit::Lit(x), BlastLit::Lit(y)) if x == -y => Some(BlastLit::Const(false)),
        (BlastLit::Lit(x), BlastLit::Lit(y)) => {
            let out = solver.fresh_var()?;
            if !solver.add_clause(vec![-out, x])
                || !solver.add_clause(vec![-out, y])
                || !solver.add_clause(vec![out, -x, -y])
            {
                return None;
            }
            Some(BlastLit::Lit(out))
        }
    }
}

fn tseitin_or(solver: &mut super::cdcl::CnfSolver, a: BlastLit, b: BlastLit) -> Option<BlastLit> {
    match (a, b) {
        (BlastLit::Const(true), _) | (_, BlastLit::Const(true)) => Some(BlastLit::Const(true)),
        (BlastLit::Const(false), x) | (x, BlastLit::Const(false)) => Some(x),
        (BlastLit::Lit(x), BlastLit::Lit(y)) if x == y => Some(a),
        (BlastLit::Lit(x), BlastLit::Lit(y)) if x == -y => Some(BlastLit::Const(true)),
        (BlastLit::Lit(x), BlastLit::Lit(y)) => {
            let out = solver.fresh_var()?;
            if !solver.add_clause(vec![out, -x])
                || !solver.add_clause(vec![out, -y])
                || !solver.add_clause(vec![-out, x, y])
            {
                return None;
            }
            Some(BlastLit::Lit(out))
        }
    }
}

fn le_atom_constraint(lin: &Lin, truth: bool, id: usize) -> Option<NamedLinConstraint> {
    if truth {
        lin_to_named(lin, id, LinConstraintKind::LeZero)
    } else {
        // !(lin <= 0) <=> -lin + 1 <= 0 (valid because all QF_LIA Lin terms are integer-valued).
        let flipped = lin
            .checked_scale(Rat::int(-1))?
            .checked_add(&Lin::constant(1))?;
        lin_to_named(&flipped, id, LinConstraintKind::LeZero)
    }
}

fn lin_to_named(lin: &Lin, id: usize, kind: LinConstraintKind) -> Option<NamedLinConstraint> {
    let mut coeffs = BTreeMap::new();
    for (k, v) in &lin.coeffs {
        coeffs.insert(k.clone(), Rat::new(v.n, v.d)?);
    }
    Some(NamedLinConstraint {
        id,
        constant: Rat::new(lin.constant.n, lin.constant.d)?,
        coeffs,
        kind,
    })
}

fn eval_lia_form(
    formula: &LiaForm,
    integers: &BTreeMap<String, Rat>,
    booleans: &BTreeMap<String, bool>,
) -> bool {
    match formula {
        LiaForm::True => true,
        LiaForm::False => false,
        LiaForm::AtomLe(expression) => expression
            .eval(integers)
            .and_then(|value| value.cmp_rat(Rat::zero()))
            .is_some_and(|ordering| ordering != Ordering::Greater),
        LiaForm::AtomEq(expression) => expression
            .eval(integers)
            .and_then(|value| value.cmp_rat(Rat::zero()))
            .is_some_and(|ordering| ordering == Ordering::Equal),
        LiaForm::BoolVar(name) => booleans.get(name).copied().unwrap_or(false),
        LiaForm::Not(value) => !eval_lia_form(value, integers, booleans),
        LiaForm::And(values) => values
            .iter()
            .all(|value| eval_lia_form(value, integers, booleans)),
        LiaForm::Or(values) => values
            .iter()
            .any(|value| eval_lia_form(value, integers, booleans)),
    }
}

fn simplify_lia(form: LiaForm) -> LiaForm {
    match form {
        LiaForm::Not(x) => {
            if let LiaForm::Not(y) = *x {
                return simplify_lia(*y);
            }
            match simplify_lia(*x) {
                LiaForm::True => LiaForm::False,
                LiaForm::False => LiaForm::True,
                LiaForm::Not(y) => *y,
                LiaForm::And(xs) => simplify_lia(LiaForm::Or(
                    xs.into_iter().map(|a| LiaForm::Not(Box::new(a))).collect(),
                )),
                LiaForm::Or(xs) => simplify_lia(LiaForm::And(
                    xs.into_iter().map(|a| LiaForm::Not(Box::new(a))).collect(),
                )),
                LiaForm::AtomLe(l) => {
                    // not (l <= 0) <=> -l + 1 <= 0
                    match l
                        .checked_scale(Rat::int(-1))
                        .and_then(|t| t.checked_add(&Lin::constant(1)))
                    {
                        Some(t) => simplify_lia(LiaForm::AtomLe(t)),
                        None => LiaForm::Not(Box::new(LiaForm::AtomLe(l))),
                    }
                }
                LiaForm::AtomEq(l) => {
                    let Some(gt) = l.checked_add(&Lin::constant(1)) else {
                        return LiaForm::Not(Box::new(LiaForm::AtomEq(l)));
                    };
                    let Some(lt) = l
                        .checked_scale(Rat::int(-1))
                        .and_then(|t| t.checked_add(&Lin::constant(1)))
                    else {
                        return LiaForm::Not(Box::new(LiaForm::AtomEq(l)));
                    };
                    simplify_lia(LiaForm::Or(vec![LiaForm::AtomLe(gt), LiaForm::AtomLe(lt)]))
                }
                other => LiaForm::Not(Box::new(other)),
            }
        }
        LiaForm::And(xs) => {
            let mut out = Vec::new();
            for x in xs {
                match simplify_lia(x) {
                    LiaForm::True => {}
                    LiaForm::False => return LiaForm::False,
                    LiaForm::And(ys) => out.extend(ys),
                    other => out.push(other),
                }
            }
            if out.is_empty() {
                LiaForm::True
            } else if out.len() == 1 {
                out.pop().unwrap()
            } else {
                LiaForm::And(out)
            }
        }
        LiaForm::Or(xs) => {
            let mut out = Vec::new();
            for x in xs {
                match simplify_lia(x) {
                    LiaForm::False => {}
                    LiaForm::True => return LiaForm::True,
                    LiaForm::Or(ys) => out.extend(ys),
                    other => out.push(other),
                }
            }
            if out.is_empty() {
                LiaForm::False
            } else if out.len() == 1 {
                out.pop().unwrap()
            } else {
                LiaForm::Or(out)
            }
        }
        LiaForm::AtomLe(mut l) => {
            l.cleanup();
            if l.is_constant() {
                match l.constant.cmp_rat(Rat::zero()) {
                    Some(Ordering::Greater) => LiaForm::False,
                    Some(_) => LiaForm::True,
                    None => LiaForm::AtomLe(l),
                }
            } else {
                LiaForm::AtomLe(l)
            }
        }
        LiaForm::AtomEq(mut l) => {
            l.cleanup();
            if l.is_constant() {
                if l.constant.is_zero() {
                    LiaForm::True
                } else {
                    LiaForm::False
                }
            } else {
                LiaForm::AtomEq(l)
            }
        }
        other => other,
    }
}
