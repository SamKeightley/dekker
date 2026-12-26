#![forbid(unsafe_code)]

//! Stage 0 frontend for the Dekker programming language (v0.2.0).
//!
//! Structured around flat, index-addressed arenas (`SymId`, `ExprId`, `StmtId`)
//! to mirror Dekker's own Struct-of-Arrays Memory Region model for Stage 1 self-hosting.

pub mod ast;
pub mod diag;
pub mod lexer;
pub mod parser;
pub mod units;
