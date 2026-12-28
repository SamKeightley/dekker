#!/usr/bin/env python3
"""
verify_clean_slate_ll1_and_metrics.py

Shard 8 Verification Suite for Clean-Slate Notation (`Verid`):
  Part A1: Formal Context-Free Grammar (CFG) encoding of `Verid`, least-fixpoint
           NULLABLE / FIRST / FOLLOW computation, reachability & productivity checks,
           and mechanical proof of 0 LL(1) (k = 1) FIRST/FIRST and FIRST/FOLLOW conflicts.
  Part A2: Deterministic 1-lookahead lexer + O(N) non-recursive table-driven LL(1)
           parser mechanically parsing all 5 Phase-4 Rosetta Stone `Verid` programs.
  Part B:  Quantitative 6-language comparison benchmark (`Verid`, `Dekker`, `Rust`,
           `Koka`, `Zig`, `Python`) measuring Exact Lexical Token Count, Non-Whitespace
           Character Count, Peak Syntactic Delimiter Nesting Depth, and Peak Working-Memory
           Chunk Depth (Cowan 4 +/- 1 model).
"""

from __future__ import annotations

import re
import sys
from collections import OrderedDict
from dataclasses import dataclass
from typing import Dict, List, Optional, Sequence, Set, Tuple

EPS = "EPS"
EOF = "EOF"

# ============================================================================
# PART A1: FORMAL CONTEXT-FREE GRAMMAR OF `Verid` & MECHANICAL LL(1) PROVER
# ============================================================================

TERMINALS: Set[str] = {
    # End-of-stream & deterministic statement newline
    EOF,
    "NL",
    # Lexical atoms
    "IDENT",
    "INT_LIT",
    "FLOAT_LIT",
    "STR_LIT",
    "CHAR_LIT",
    # Column-0 / top-level & declaration keywords
    "module",
    "policy",
    "import",
    "as",
    "pub",
    "unit",
    "const",
    "type",
    "record",
    "wire",
    "sum",
    "table",
    "columns",
    "include",
    "case",
    "effect",
    "protocol",
    "initial",
    "terminal",
    "state",
    "on",
    "fn",
    "pipeline",
    "step",
    "barrier",
    "law",
    "forall",
    "verify",
    # Type & contract keywords
    "mut",
    "untrusted",
    "linear",
    "where",
    "with",
    "requires",
    "ensures",
    "invariant",
    # Statement & control-flow keywords
    "let",
    "set",
    "if",
    "else",
    "match",
    "while",
    "for",
    "in",
    "parallel",
    "nursery",
    "spawn",
    "simulate",
    "defer",
    "return",
    "break",
    "continue",
    "assert",
    # Expression & value keywords
    "and",
    "or",
    "not",
    "bit_and",
    "bit_or",
    "bit_xor",
    "shl",
    "shr",
    "true",
    "false",
    "none",
    "ok",
    "err",
    "some",
    "rec",
    "_",
    # Punctuation & operators
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    ",",
    ":",
    ":=",
    "<-",
    "->",
    "|>",
    "??",
    "?.",
    "?",
    ".",
    "..",
    "..=",
    "@",
    "!",
    "^",
    "*",
    "/",
    "%",
    "*%",
    "*|",
    "+",
    "-",
    "+%",
    "-%",
    "+|",
    "-|",
    "=",
    "!=",
    "<",
    "<=",
    ">",
    ">=",
}

# Grammar productions: NonTerminal -> List of RHS symbol tuples (empty tuple = epsilon)
GRAMMAR: "OrderedDict[str, List[Tuple[str, ...]]]" = OrderedDict(
    [
        # 1. Module structure
        ("Module", [("ModuleHeader", "PolicyOpt", "ImportList", "TopDeclList", EOF)]),
        ("ModuleHeader", [("module", "QualIdent", "NL")]),
        ("PolicyOpt", [("policy", "[", "ArgListOpt", "]", "NL"), ()]),
        ("ImportList", [("ImportDecl", "ImportList"), ()]),
        ("ImportDecl", [("import", "IDENT", "ImportTail", "NL")]),
        ("ImportTail", [(".", "ImportDotTarget"), ("as", "IDENT"), ()]),
        ("ImportDotTarget", [("IDENT", "ImportTail"), ("{", "IdentList", "}")]),
        # 2. Top-level declarations (Uniform Column-0 Introducers)
        ("TopDeclList", [("TopDecl", "TopDeclList"), ()]),
        (
            "TopDecl",
            [
                ("pub", "ItemDecl"),
                ("ItemDecl",),
                ("LawDecl",),
                ("VerifyDecl",),
            ],
        ),
        (
            "ItemDecl",
            [
                ("UnitDecl",),
                ("ConstDecl",),
                ("TypeDecl",),
                ("TableDecl",),
                ("EffectDecl",),
                ("ProtocolDecl",),
                ("FnDecl",),
                ("PipelineDecl",),
            ],
        ),
        # 3. Units & Constants
        ("UnitDecl", [("unit", "IDENT", "UnitDefOpt", "NL")]),
        ("UnitDefOpt", [(":=", "UnitExpr"), ()]),
        ("UnitExpr", [("UnitFactor", "UnitChainOpt")]),
        ("UnitChainOpt", [("*", "UnitFactor", "UnitChainOpt"), ("/", "UnitFactor", "UnitChainOpt"), ()]),
        ("UnitFactor", [("QualIdent", "UnitExpOpt"), ("INT_LIT",)]),
        ("UnitExpOpt", [("^", "INT_LIT"), ()]),
        ("ConstDecl", [("const", "IDENT", ":", "TypeExpr", ":=", "Expr", "NL")]),
        # 4. Algebraic, Record, Wire, & Refinement Type declarations
        ("TypeDecl", [("type", "IDENT", "TypeParamsOpt", "TypeBody")]),
        ("TypeParamsOpt", [("[", "IdentList", "]"), ()]),
        (
            "TypeBody",
            [
                (":=", "TypeExpr", "NL"),
                ("record", "{", "RecordFieldListOpt", "}", "NL"),
                ("wire", "(", "IdentList", ")", "{", "RecordFieldListOpt", "}", "NL"),
                ("sum", "{", "VariantListOpt", "}", "NL"),
            ],
        ),
        ("RecordFieldListOpt", [("RecordField", "RecordFieldMore"), ()]),
        ("RecordField", [("IDENT", ":", "TypeExpr", "FieldPropsOpt")]),
        ("FieldPropsOpt", [("with", "[", "AttrList", "]"), ()]),
        ("RecordFieldMore", [(",", "RecordFieldTail"), ("NL", "RecordFieldTail"), ()]),
        ("RecordFieldTail", [("RecordField", "RecordFieldMore"), ()]),
        ("VariantListOpt", [("VariantItem", "VariantMore"), ()]),
        ("VariantItem", [("IDENT", "VariantPayloadOpt")]),
        ("VariantPayloadOpt", [("(", "VariantParamList", ")"), ()]),
        ("VariantParamList", [("TypeOrNamedParam", "VariantParamMore")]),
        ("VariantParamMore", [(",", "VariantParamTail"), ()]),
        ("VariantParamTail", [("TypeOrNamedParam", "VariantParamMore"), ()]),
        # Note: Variant payloads take TypeExpr (named fields use record types); keep LL(1) clean:
        ("TypeOrNamedParam", [("TypeExpr",)]),
        ("VariantMore", [(",", "VariantTail"), ("NL", "VariantTail"), ()]),
        ("VariantTail", [("VariantItem", "VariantMore"), ()]),
        # 5. SoA Tables (`table`) & Shared Column Schemas
        ("TableDecl", [("table", "IDENT", "TableFlavor")]),
        (
            "TableFlavor",
            [
                ("columns", "{", "TableEntryListOpt", "}", "NL"),
                ("[", "Expr", "]", "FieldPropsOpt", "{", "TableEntryListOpt", "}", "NL"),
            ],
        ),
        ("TableEntryListOpt", [("TableEntry", "TableEntryMore"), ()]),
        (
            "TableEntry",
            [
                ("include", "QualIdent"),
                ("case", "IDENT", "{", "RecordFieldListOpt", "}"),
                ("RecordField",),
            ],
        ),
        ("TableEntryMore", [(",", "TableEntryTail"), ("NL", "TableEntryTail"), ()]),
        ("TableEntryTail", [("TableEntry", "TableEntryMore"), ()]),
        # 6. Algebraic Capability Effects (`effect`) & Typestate Automata (`protocol`)
        ("EffectDecl", [("effect", "IDENT", "{", "EffectOpList", "}", "NL")]),
        ("EffectOpList", [("EffectOp", "EffectOpList"), ()]),
        ("EffectOp", [("fn", "IDENT", "(", "ParamListOpt", ")", "ReturnAnnotOpt", "NL")]),
        ("ProtocolDecl", [("protocol", "IDENT", "{", "StateDeclList", "}", "NL")]),
        ("StateDeclList", [("StateDecl", "StateDeclList"), ()]),
        (
            "StateDecl",
            [
                ("initial", "state", "IDENT", "{", "TransitionListOpt", "}", "NL"),
                ("terminal", "state", "IDENT", "{", "TransitionListOpt", "}", "NL"),
                ("state", "IDENT", "{", "TransitionListOpt", "}", "NL"),
            ],
        ),
        ("TransitionListOpt", [("TransitionItem", "TransitionMore"), ()]),
        ("TransitionItem", [("on", "IDENT", "->", "IDENT")]),
        ("TransitionMore", [(",", "TransitionTail"), ("NL", "TransitionTail"), ()]),
        ("TransitionTail", [("TransitionItem", "TransitionMore"), ()]),
        # 7. Functions & Multi-Wave Pipelines
        (
            "FnDecl",
            [
                (
                    "fn",
                    "IDENT",
                    "TypeParamsOpt",
                    "(",
                    "ParamListOpt",
                    ")",
                    "ReturnAnnotOpt",
                    "EffectClauseOpt",
                    "ContractList",
                    "Block",
                    "NL",
                )
            ],
        ),
        ("ParamListOpt", [("Param", "ParamMore"), ()]),
        ("Param", [("IDENT", ":", "TypeExpr")]),
        ("ParamMore", [(",", "ParamTail"), ()]),
        ("ParamTail", [("Param", "ParamMore"), ()]),
        ("ReturnAnnotOpt", [("->", "TypeExpr"), ()]),
        ("EffectClauseOpt", [("with", "[", "AttrListOpt", "]"), ()]),
        ("ContractList", [("ContractClause", "ContractList"), ()]),
        ("ContractClause", [("requires", "Expr"), ("ensures", "Expr")]),
        (
            "PipelineDecl",
            [
                (
                    "pipeline",
                    "IDENT",
                    "(",
                    "ParamListOpt",
                    ")",
                    "EffectClauseOpt",
                    "{",
                    "PipelineStepList",
                    "}",
                    "NL",
                )
            ],
        ),
        ("PipelineStepList", [("PipelineStep", "PipelineStepList"), ()]),
        (
            "PipelineStep",
            [
                ("step", "IDENT", "(", "ArgListOpt", ")", "NL"),
                ("barrier", "NL"),
            ],
        ),
        # 8. First-Class Verification Blocks (`law` & `verify`)
        ("LawDecl", [("law", "IDENT", "{", "LawClauseList", "}", "NL")]),
        ("LawClauseList", [("LawClause", "LawClauseList"), ()]),
        ("LawClause", [("forall", "QuantParam", "QuantParamMore", "WhereClauseOpt", "Block", "NL")]),
        ("QuantParam", [("IDENT", ":", "TypeModified")]),
        ("QuantParamMore", [(",", "QuantParam", "QuantParamMore"), ()]),
        ("VerifyDecl", [("verify", "IDENT", "{", "VerifyStmtList", "}", "NL")]),
        ("VerifyStmtList", [("VerifyStmt", "VerifyStmtList"), ()]),
        ("VerifyStmt", [("policy", "(", "ArgListOpt", ")", "NL"), ("Stmt",)]),
        # 9. Type Expressions (Postfix Units, Typestates, Error Channel `!`, Refinements)
        ("TypeExpr", [("TypeModified", "ErrorTypeTail", "WhereClauseOpt")]),
        ("ErrorTypeTail", [("!", "TypeModified"), ()]),
        ("WhereClauseOpt", [("where", "Expr"), ()]),
        (
            "TypeModified",
            [
                ("TypePrefixMod", "TypePrimary"),
                ("TypePrimary",),
            ],
        ),
        ("TypePrefixMod", [("mut",), ("untrusted",), ("linear",)]),
        (
            "TypePrimary",
            [
                ("fn", "(", "TypeListOpt", ")", "->", "TypeModified"),
                ("(", "TupleTypeInner"),
                ("QualIdent", "TypeBracketOpt", "OptQuest"),
            ],
        ),
        ("TupleTypeInner", [(")",), ("TypeExpr", "TupleTypeTail", ")", "OptQuest")]),
        ("TupleTypeTail", [(",", "TypeListOpt"), ()]),
        ("TypeListOpt", [("TypeExpr", "TypeListMore"), ()]),
        ("TypeListMore", [(",", "TypeListOpt"), ()]),
        ("TypeBracketOpt", [("[", "TypeArgList", "]"), ()]),
        ("TypeArgList", [("TypeArg", "TypeArgMore")]),
        ("TypeArgMore", [(",", "TypeArgList"), ()]),
        (
            "TypeArg",
            [
                ("INT_LIT", "UnitChainOpt"),
                ("TypePrefixMod", "QualIdent", "TypeBracketOpt", "OptQuest"),
                ("QualIdent", "TypeArgTail"),
            ],
        ),
        (
            "TypeArgTail",
            [
                ("[", "TypeArgList", "]", "OptQuest"),
                ("?",),
                ("@", "QualIdent"),
                ("UnitExpOpt", "UnitChainOpt"),
            ],
        ),
        ("OptQuest", [("?",), ()]),
        # 10. Blocks & Statements (Distinct Column-0 Statement Beacons)
        ("Block", [("{", "StmtList", "}")]),
        ("StmtList", [("Stmt", "StmtList"), ()]),
        (
            "Stmt",
            [
                ("LetStmt",),
                ("MutStmt",),
                ("SetStmt",),
                ("IfStmt",),
                ("WhileStmt",),
                ("ForStmt",),
                ("ParallelStmt",),
                ("NurseryStmt",),
                ("SpawnStmt",),
                ("SimulateStmt",),
                ("DeferStmt",),
                ("ReturnStmt",),
                ("BreakStmt",),
                ("ContinueStmt",),
                ("AssertStmt",),
                ("ExprStmt",),
            ],
        ),
        ("LetStmt", [("let", "Pattern", "TypeAnnotOpt", ":=", "Expr", "NL")]),
        ("MutStmt", [("mut", "IDENT", "TypeAnnotOpt", ":=", "Expr", "NL")]),
        ("TypeAnnotOpt", [(":", "TypeExpr"), ()]),
        ("SetStmt", [("set", "PostfixExpr", "<-", "Expr", "NL")]),
        ("IfStmt", [("if", "IfRest", "NL")]),
        ("IfRest", [("Expr", "Block", "ElseTail")]),
        ("ElseTail", [("else", "ElseBody"), ()]),
        ("ElseBody", [("if", "IfRest"), ("Block",)]),
        ("WhileStmt", [("while", "Expr", "LoopInvList", "Block", "NL")]),
        ("LoopInvList", [("invariant", "Expr", "LoopInvList"), ()]),
        ("ForStmt", [("for", "Pattern", "in", "Expr", "RangeTailOpt", "EffectClauseOpt", "Block", "NL")]),
        ("RangeTailOpt", [("..", "Expr"), ("..=", "Expr"), ()]),
        ("ParallelStmt", [("parallel", "ParallelBody")]),
        ("ParallelBody", [("ForStmt",), ("Block", "NL")]),
        ("NurseryStmt", [("nursery", "NurseryCfgOpt", "Block", "NL")]),
        ("NurseryCfgOpt", [("(", "ArgListOpt", ")"), ()]),
        ("SpawnStmt", [("spawn", "Expr", "NL")]),
        ("SimulateStmt", [("simulate", "(", "ArgListOpt", ")", "SimWithOpt", "Block", "NL")]),
        ("SimWithOpt", [("with", "{", "SimArmList", "}"), ()]),
        ("SimArmList", [("SimArm", "SimArmList"), ()]),
        ("SimArm", [("on", "QualIdent", "(", "IdentListOpt", ")", "->", "ArmBody", "NL")]),
        ("DeferStmt", [("defer", "Block", "NL")]),
        ("ReturnStmt", [("return", "ReturnTail", "NL")]),
        ("ReturnTail", [("Expr",), ()]),
        ("BreakStmt", [("break", "NL")]),
        ("ContinueStmt", [("continue", "NL")]),
        ("AssertStmt", [("assert", "Expr", "AssertMsgOpt", "NL")]),
        ("AssertMsgOpt", [(",", "STR_LIT"), ()]),
        ("ExprStmt", [("Expr", "NL")]),
        # 11. Expressions (Left-to-Right Pipelines & Partial Precedence Without Traps)
        (
            "Expr",
            [
                ("fn", "(", "LambdaParamListOpt", ")", "->", "ArmBody"),
                ("CoalesceExpr",),
            ],
        ),
        ("CoalesceExpr", [("PipeExpr", "CoalesceTail")]),
        ("CoalesceTail", [("??", "CoalesceExpr"), ()]),
        ("PipeExpr", [("LogicExpr", "PipeTail")]),
        ("PipeTail", [("|>", "LogicExpr", "PipeTail"), ()]),
        # Grammar-enforced non-mixing of `and` vs `or`
        ("LogicExpr", [("LogicAtom", "LogicTail")]),
        (
            "LogicTail",
            [
                ("and", "LogicAtom", "AndMore"),
                ("or", "LogicAtom", "OrMore"),
                (),
            ],
        ),
        ("AndMore", [("and", "LogicAtom", "AndMore"), ()]),
        ("OrMore", [("or", "LogicAtom", "OrMore"), ()]),
        ("LogicAtom", [("not", "LogicAtom"), ("RelOrBitExpr",)]),
        # Grammar-enforced non-mixing of bitwise ops with arithmetic or comparisons
        ("RelOrBitExpr", [("UnaryExpr", "RelOrBitTail")]),
        (
            "RelOrBitTail",
            [
                ("BitChain",),
                ("MulTail", "AddTail", "CmpTail"),
            ],
        ),
        (
            "BitChain",
            [
                ("bit_and", "UnaryExpr", "BitAndMore"),
                ("bit_or", "UnaryExpr", "BitOrMore"),
                ("bit_xor", "UnaryExpr", "BitXorMore"),
                ("shl", "UnaryExpr"),
                ("shr", "UnaryExpr"),
            ],
        ),
        ("BitAndMore", [("bit_and", "UnaryExpr", "BitAndMore"), ()]),
        ("BitOrMore", [("bit_or", "UnaryExpr", "BitOrMore"), ()]),
        ("BitXorMore", [("bit_xor", "UnaryExpr", "BitXorMore"), ()]),
        ("MulOp", [("*",), ("/",), ("%",), ("*%",), ("*|",)]),
        ("AddOp", [("+",), ("-",), ("+%",), ("-%",), ("+|",), ("-|",)]),
        ("CmpOp", [("=",), ("!=",), ("<",), ("<=",), (">",), (">=",)]),
        ("MulTail", [("MulOp", "UnaryExpr", "MulTail"), ()]),
        ("AddTail", [("AddOp", "UnaryExpr", "MulTail", "AddTail"), ()]),
        ("CmpTail", [("CmpOp", "UnaryExpr", "MulTail", "AddTail"), ()]),
        ("UnaryExpr", [("-", "UnaryExpr"), ("PowExpr",)]),
        ("PowExpr", [("PostfixExpr", "PowTail")]),
        ("PowTail", [("^", "UnaryExpr"), ()]),
        # Postfix chains: field, record literal, optional chain, index/slice/unit, call, try `?`
        ("PostfixExpr", [("PrimaryExpr", "PostfixTail")]),
        ("PostfixTail", [("PostfixOp", "PostfixTail"), ()]),
        (
            "PostfixOp",
            [
                (".", "PostfixDotTarget"),
                ("?.", "IDENT"),
                ("[", "Expr", "RangeTailOpt", "]"),
                ("(", "ArgListOpt", ")"),
                ("?",),
            ],
        ),
        ("PostfixDotTarget", [("IDENT",), ("{", "FieldInitListOpt", "}")]),
        (
            "PrimaryExpr",
            [
                ("IDENT",),
                ("INT_LIT",),
                ("FLOAT_LIT",),
                ("STR_LIT",),
                ("CHAR_LIT",),
                ("true",),
                ("false",),
                ("none",),
                ("ok", "(", "Expr", ")"),
                ("err", "(", "Expr", ")"),
                ("some", "(", "Expr", ")"),
                ("rec", "{", "FieldInitListOpt", "}"),
                ("(", "ParenExprInner"),
                ("[", "ExprListOpt", "]"),
                ("match", "Expr", "{", "MatchArm", "MatchArmMore", "}"),
            ],
        ),
        ("ParenExprInner", [(")",), ("Expr", "TupleExprTail", ")")]),
        ("TupleExprTail", [(",", "ExprListOpt"), ()]),
        ("ExprListOpt", [("Expr", "ExprListMore"), ()]),
        ("ExprListMore", [(",", "ExprListOpt"), ()]),
        ("LambdaParamListOpt", [("LambdaParam", "LambdaParamMore"), ()]),
        ("LambdaParam", [("IDENT", "TypeAnnotOpt")]),
        ("LambdaParamMore", [(",", "LambdaParamTail"), ()]),
        ("LambdaParamTail", [("LambdaParam", "LambdaParamMore"), ()]),
        ("MatchArm", [("case", "Pattern", "MatchGuardOpt", "->", "ArmBody")]),
        ("MatchGuardOpt", [("if", "Expr"), ()]),
        (
            "ArmBody",
            [
                ("Block",),
                ("Expr",),
                ("return", "ReturnTail"),
                ("break",),
                ("continue",),
                ("set", "PostfixExpr", "<-", "Expr"),
            ],
        ),
        ("MatchArmMore", [(",", "MatchArmTail"), ("NL", "MatchArmTail"), ()]),
        ("MatchArmTail", [("MatchArm", "MatchArmMore"), ()]),
        # 12. Patterns, Arguments, Field Initializers, Attributes, & Helpers
        (
            "Pattern",
            [
                ("_",),
                ("INT_LIT",),
                ("CHAR_LIT",),
                ("STR_LIT",),
                ("true",),
                ("false",),
                ("none",),
                ("ok", "(", "Pattern", ")"),
                ("err", "(", "Pattern", ")"),
                ("some", "(", "Pattern", ")"),
                ("(", "Pattern", "PatternTupleMore", ")"),
                ("IDENT", "PatternIdentTail"),
            ],
        ),
        ("PatternTupleMore", [(",", "PatternListOpt"), ()]),
        ("PatternListOpt", [("Pattern", "PatternListMore"), ()]),
        ("PatternListMore", [(",", "PatternListOpt"), ()]),
        ("PatternIdentTail", [(".", "IDENT", "PatternIdentTail"), ("(", "PatternListOpt", ")"), ()]),
        ("ArgListOpt", [("Arg", "ArgMore"), ()]),
        ("Arg", [(".", "IDENT", ":=", "Expr"), ("Expr",)]),
        ("ArgMore", [(",", "ArgTail"), ()]),
        ("ArgTail", [("Arg", "ArgMore"), ()]),
        ("FieldInitListOpt", [("FieldInit", "FieldInitMore"), ()]),
        ("FieldInit", [("IDENT", ":=", "Expr")]),
        ("FieldInitMore", [(",", "FieldInitTail"), ("NL", "FieldInitTail"), ()]),
        ("FieldInitTail", [("FieldInit", "FieldInitMore"), ()]),
        ("AttrListOpt", [("AttrList",), ()]),
        ("AttrList", [("AttrItem", "AttrMore")]),
        ("AttrItem", [("IDENT", "AttrArgsOpt")]),
        ("AttrArgsOpt", [("(", "ArgListOpt", ")"), ()]),
        ("AttrMore", [(",", "AttrTail"), ()]),
        ("AttrTail", [("AttrItem", "AttrMore"), ()]),
        ("QualIdent", [("IDENT", "QualIdentTail")]),
        ("QualIdentTail", [(".", "IDENT", "QualIdentTail"), ()]),
        ("IdentListOpt", [("IdentList",), ()]),
        ("IdentList", [("IDENT", "IdentListMore")]),
        ("IdentListMore", [(",", "IdentListTail"), ()]),
        ("IdentListTail", [("IDENT", "IdentListMore"), ()]),
    ]
)


def verify_ll1_grammar(
    grammar: "OrderedDict[str, List[Tuple[str, ...]]]",
    terminals: Set[str],
    start_symbol: str = "Module",
) -> Tuple[
    Set[str],
    Dict[str, Set[str]],
    Dict[str, Set[str]],
    Dict[Tuple[str, str], Tuple[str, ...]],
    List[str],
]:
    non_terminals = set(grammar.keys())
    overlap = non_terminals & terminals
    if overlap:
        raise ValueError(f"Symbol overlap between terminals and non-terminals: {overlap}")

    # Validate every symbol in every RHS is defined
    for lhs, alts in grammar.items():
        for rhs in alts:
            for sym in rhs:
                if sym not in non_terminals and sym not in terminals:
                    raise ValueError(f"Undefined symbol '{sym}' in rule {lhs} -> {rhs}")

    # Reachability check from start_symbol
    reachable: Set[str] = {start_symbol}
    worklist = [start_symbol]
    while worklist:
        curr = worklist.pop()
        for rhs in grammar[curr]:
            for sym in rhs:
                if sym in non_terminals and sym not in reachable:
                    reachable.add(sym)
                    worklist.append(sym)
    unreachable = non_terminals - reachable
    if unreachable:
        raise ValueError(f"Unreachable non-terminals: {sorted(unreachable)}")

    # Productivity check (every non-terminal derives at least one terminal string)
    productive: Set[str] = set()
    changed = True
    while changed:
        changed = False
        for lhs, alts in grammar.items():
            if lhs in productive:
                continue
            for rhs in alts:
                if all((s in terminals or s in productive) for s in rhs):
                    productive.add(lhs)
                    changed = True
                    break
    unproductive = non_terminals - productive
    if unproductive:
        raise ValueError(f"Unproductive non-terminals: {sorted(unproductive)}")

    # Least-fixpoint NULLABLE
    nullable: Set[str] = set()
    changed = True
    while changed:
        changed = False
        for lhs, alts in grammar.items():
            if lhs in nullable:
                continue
            for rhs in alts:
                if all((s in nullable) for s in rhs):
                    nullable.add(lhs)
                    changed = True
                    break

    def seq_nullable(seq: Sequence[str]) -> bool:
        return all((s in nullable) for s in seq)

    # Least-fixpoint FIRST (excluding EPS; nullable tracked separately)
    first: Dict[str, Set[str]] = {nt: set() for nt in non_terminals}
    for t in terminals:
        first[t] = {t}

    changed = True
    while changed:
        changed = False
        for lhs, alts in grammar.items():
            for rhs in alts:
                for sym in rhs:
                    before = len(first[lhs])
                    first[lhs].update(first[sym])
                    if len(first[lhs]) > before:
                        changed = True
                    if sym not in nullable:
                        break

    def seq_first(seq: Sequence[str]) -> Set[str]:
        out: Set[str] = set()
        for sym in seq:
            out.update(first[sym])
            if sym not in nullable:
                break
        return out

    # Least-fixpoint FOLLOW
    follow: Dict[str, Set[str]] = {nt: set() for nt in non_terminals}
    follow[start_symbol].add(EOF)

    changed = True
    while changed:
        changed = False
        for lhs, alts in grammar.items():
            for rhs in alts:
                for idx, sym in enumerate(rhs):
                    if sym not in non_terminals:
                        continue
                    suffix = rhs[idx + 1 :]
                    before = len(follow[sym])
                    follow[sym].update(seq_first(suffix))
                    if seq_nullable(suffix):
                        follow[sym].update(follow[lhs])
                    if len(follow[sym]) > before:
                        changed = True

    # Build LL(1) predictive parsing table M[A, t] & detect all conflicts
    table: Dict[Tuple[str, str], Tuple[str, ...]] = {}
    conflicts: List[str] = []

    for lhs, alts in grammar.items():
        # Check pairwise FIRST/FIRST & FIRST/FOLLOW
        nullable_alts: List[int] = []
        alt_firsts: List[Set[str]] = []
        for idx, rhs in enumerate(alts):
            f_rhs = seq_first(rhs)
            alt_firsts.append(f_rhs)
            if seq_nullable(rhs):
                nullable_alts.append(idx)

        if len(nullable_alts) > 1:
            conflicts.append(
                f"[NULLABLE/NULLABLE] {lhs}: multiple nullable alternatives {nullable_alts}"
            )

        for i in range(len(alts)):
            for j in range(i + 1, len(alts)):
                inter = alt_firsts[i] & alt_firsts[j]
                if inter:
                    conflicts.append(
                        f"[FIRST/FIRST] {lhs}: alt {i} ({alts[i]}) vs alt {j} ({alts[j]}) on {sorted(inter)}"
                    )

        for n_idx in nullable_alts:
            for other_idx in range(len(alts)):
                if other_idx == n_idx:
                    continue
                inter = alt_firsts[other_idx] & follow[lhs]
                if inter:
                    conflicts.append(
                        f"[FIRST/FOLLOW] {lhs}: nullable alt {n_idx} ({alts[n_idx]}) vs alt {other_idx} ({alts[other_idx]}) on {sorted(inter)}"
                    )

        # Populate predictive table M[lhs, tok]
        for idx, rhs in enumerate(alts):
            predict_set = set(alt_firsts[idx])
            if seq_nullable(rhs):
                predict_set.update(follow[lhs])
            for tok in sorted(predict_set):
                key = (lhs, tok)
                if key in table and table[key] != rhs:
                    conflicts.append(
                        f"[TABLE-COLLISION] M[{lhs}, {tok}]: {table[key]} vs {rhs}"
                    )
                else:
                    table[key] = rhs

    return nullable, first, follow, table, conflicts


# ============================================================================
# PART A2: DETERMINISTIC `Verid` LEXER & O(N) TABLE-DRIVEN LL(1) PARSER
# ============================================================================

KEYWORDS: Set[str] = {
    t for t in TERMINALS if re.fullmatch(r"[a-z_]+", t)
}

MULTI_CHAR_OPS: List[str] = sorted(
    [
        ":=",
        "<-",
        "->",
        "|>",
        "??",
        "?.",
        "..=",
        "..",
        "*%",
        "*|",
        "+%",
        "-%",
        "+|",
        "-|",
        "!=",
        "<=",
        ">=",
    ],
    key=len,
    reverse=True,
)

SINGLE_CHAR_OPS: Set[str] = {
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    ",",
    ":",
    "?",
    ".",
    "@",
    "!",
    "^",
    "*",
    "/",
    "%",
    "+",
    "-",
    "=",
    "<",
    ">",
}

# Disjoint clause/pipeline continuation tokens that suppress a preceding NL
CONTINUATION_LOOKAHEAD: Set[str] = {
    "|>",
    "??",
    "?.",
    "->",
    "and",
    "or",
    "with",
    "requires",
    "ensures",
    "invariant",
    "where",
    "{",
    "else",
}

# Tokens after which an immediate newline is suppressed (line-opening / list-comma)
SUPPRESS_NL_AFTER: Set[str] = {
    "{",
    ",",
    ":=",
    "<-",
    "|>",
    "NL",
}


@dataclass(frozen=True)
class Token:
    kind: str
    lexeme: str
    line: int
    col: int


def lex_verid(source: str) -> List[Token]:
    raw_tokens: List[Token] = []
    n = len(source)
    i = 0
    line = 1
    col = 1
    paren_bracket_depth = 0

    while i < n:
        ch = source[i]

        # Horizontal whitespace
        if ch in (" ", "\t", "\r"):
            i += 1
            col += 1
            continue

        # Line comments
        if ch == "/" and i + 1 < n and source[i + 1] == "/":
            while i < n and source[i] != "\n":
                i += 1
            continue

        # Newlines (suppressed inside (...) and [...])
        if ch == "\n":
            if paren_bracket_depth == 0:
                raw_tokens.append(Token("NL", "\\n", line, col))
            i += 1
            line += 1
            col = 1
            continue

        # String literals
        if ch == '"':
            start_col = col
            start = i
            i += 1
            col += 1
            while i < n and source[i] != '"':
                if source[i] == "\\" and i + 1 < n:
                    i += 2
                    col += 2
                else:
                    i += 1
                    col += 1
            if i >= n:
                raise SyntaxError(f"Unterminated string literal at {line}:{start_col}")
            i += 1
            col += 1
            raw_tokens.append(Token("STR_LIT", source[start:i], line, start_col))
            continue

        # Character literals
        if ch == "'":
            start_col = col
            start = i
            i += 1
            col += 1
            if i < n and source[i] == "\\":
                i += 2
                col += 2
            else:
                i += 1
                col += 1
            if i >= n or source[i] != "'":
                raise SyntaxError(f"Unterminated char literal at {line}:{start_col}")
            i += 1
            col += 1
            raw_tokens.append(Token("CHAR_LIT", source[start:i], line, start_col))
            continue

        # Numeric literals (hex 0x... or decimal int / float with underscores)
        if ch.isdigit():
            start_col = col
            start = i
            is_float = False
            if ch == "0" and i + 1 < n and source[i + 1] in ("x", "X"):
                i += 2
                col += 2
                while i < n and (source[i] in "0123456789abcdefABCDEF_"):
                    i += 1
                    col += 1
            else:
                while i < n and (source[i].isdigit() or source[i] == "_"):
                    i += 1
                    col += 1
                if (
                    i + 1 < n
                    and source[i] == "."
                    and source[i + 1].isdigit()
                ):
                    is_float = True
                    i += 1
                    col += 1
                    while i < n and (source[i].isdigit() or source[i] == "_"):
                        i += 1
                        col += 1
            kind = "FLOAT_LIT" if is_float else "INT_LIT"
            raw_tokens.append(Token(kind, source[start:i], line, start_col))
            continue

        # Identifiers & Keywords
        if ch.isalpha() or ch == "_":
            start_col = col
            start = i
            while i < n and (source[i].isalnum() or source[i] == "_"):
                i += 1
                col += 1
            lex = source[start:i]
            kind = lex if lex in KEYWORDS else "IDENT"
            raw_tokens.append(Token(kind, lex, line, start_col))
            continue

        # Multi-character operators
        matched_multi = False
        for op in MULTI_CHAR_OPS:
            if source.startswith(op, i):
                raw_tokens.append(Token(op, op, line, col))
                i += len(op)
                col += len(op)
                matched_multi = True
                break
        if matched_multi:
            continue

        # Single-character delimiters & operators
        if ch in SINGLE_CHAR_OPS:
            if ch in ("(", "["):
                paren_bracket_depth += 1
            elif ch in (")", "]"):
                paren_bracket_depth = max(0, paren_bracket_depth - 1)
            raw_tokens.append(Token(ch, ch, line, col))
            i += 1
            col += 1
            continue

        raise SyntaxError(f"Unexpected character {ch!r} at {line}:{col}")

    # Deterministic 1-token forward/backward NL filter:
    #  1. Drop leading NLs and any NL immediately following `{`, `,`, `:=`, `<-`, `|>`, `NL`.
    #  2. Drop any NL whose next non-NL token is in CONTINUATION_LOOKAHEAD (`|>`, `?.`, `->`, `with`, `requires`, `ensures`, `invariant`, `where`) or `}`.
    collapsed: List[Token] = []
    for tok in raw_tokens:
        if tok.kind == "NL":
            if not collapsed or collapsed[-1].kind in SUPPRESS_NL_AFTER:
                continue
        collapsed.append(tok)

    filtered: List[Token] = []
    for idx, tok in enumerate(collapsed):
        if tok.kind == "NL" and idx + 1 < len(collapsed):
            nxt = collapsed[idx + 1].kind
            if nxt in CONTINUATION_LOOKAHEAD:
                continue
        filtered.append(tok)

    if filtered and filtered[-1].kind != "NL":
        last = filtered[-1]
        filtered.append(Token("NL", "\\n", last.line, last.col + 1))
    filtered.append(Token(EOF, "", line, col))
    return filtered


def parse_verid_ll1(
    source: str,
    table: Dict[Tuple[str, str], Tuple[str, ...]],
    terminals: Set[str],
    start_symbol: str = "Module",
) -> Tuple[int, int]:
    """
    Non-recursive O(N) table-driven LL(1) predictive parser.
    Returns (token_count_excluding_nl_eof, derivation_steps).
    """
    tokens = lex_verid(source)
    stack: List[str] = [start_symbol]
    pos = 0
    steps = 0

    while stack:
        top = stack.pop()
        lookahead = tokens[pos]

        if top in terminals or top == EOF:
            if top != lookahead.kind:
                context = " ".join(
                    f"{t.kind}({t.lexeme})" for t in tokens[max(0, pos - 3) : min(len(tokens), pos + 4)]
                )
                raise SyntaxError(
                    f"LL(1) terminal mismatch at {lookahead.line}:{lookahead.col}: "
                    f"expected {top!r}, got {lookahead.kind!r} ({lookahead.lexeme!r}) | context: {context}"
                )
            pos += 1
        else:
            prod = table.get((top, lookahead.kind))
            if prod is None:
                expected = sorted(
                    tok for (nt, tok) in table.keys() if nt == top
                )
                context = " ".join(
                    f"{t.kind}({t.lexeme})" for t in tokens[max(0, pos - 3) : min(len(tokens), pos + 4)]
                )
                raise SyntaxError(
                    f"LL(1) table reject at {lookahead.line}:{lookahead.col} on non-terminal {top!r}: "
                    f"got {lookahead.kind!r} ({lookahead.lexeme!r}), expected one of {expected} | context: {context}"
                )
            steps += 1
            for sym in reversed(prod):
                stack.append(sym)

    real_tokens = sum(1 for t in tokens if t.kind not in ("NL", EOF))
    return real_tokens, steps


# ============================================================================
# FIVE COMPLETE PHASE-4 ROSETTA STONE PROGRAMS IN `Verid` (MECHANICALLY PARSED)
# ============================================================================

ROSETTA_A_PHYSICS_DSP = """\
// Rosetta Program (a): Zero-Allocation SIMD Columnar/SoA Kinematics & Biquad DSP Kernel
module Rosetta.KinematicsDsp

policy [
    .deterministic := true,
    .dynamic_heap := false,
    .max_stack := 4_096,
    .forbid := [Net, Fs, Ffi],
]

unit m
unit s
unit kg
unit mps := m / s
unit mps2 := m / s^2
unit newton := kg * m / s^2

pub type BiquadCoeffs record {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

pub table Kinematics columns {
    pos_x: f32[m],
    pos_y: f32[m],
    vel_x: f32[m / s],
    vel_y: f32[m / s],
}

pub table SensorBodies[4_096] with [Static, Aligned64] {
    include Kinematics,
    mass: f32[kg] where self > 0.0[kg],
    force_x: f32[newton],
    force_y: f32[newton],
    raw_accel: f32[m / s^2],
    filt_accel: f32[m / s^2],
    z1: f32[m / s^2],
    z2: f32[m / s^2],
}

pub fn step_kinematics(bodies: mut SensorBodies, dt: f32[s])
    with [
        Read(SensorBodies.force_x, SensorBodies.force_y, SensorBodies.mass),
        Write(SensorBodies.vel_x, SensorBodies.vel_y, SensorBodies.pos_x, SensorBodies.pos_y),
    ]
    requires dt > 0.0[s] and dt <= 0.1[s]
{
    parallel for b in bodies with [noalias, simd(8)] {
        let ax := b.force_x / b.mass
        let ay := b.force_y / b.mass
        set b.vel_x <- b.vel_x + ax * dt
        set b.vel_y <- b.vel_y + ay * dt
        set b.pos_x <- b.pos_x + b.vel_x * dt
        set b.pos_y <- b.pos_y + b.vel_y * dt
    }
}

pub fn step_biquad_df2t(bodies: mut SensorBodies, c: BiquadCoeffs)
    with [
        Read(SensorBodies.raw_accel),
        Write(SensorBodies.filt_accel, SensorBodies.z1, SensorBodies.z2),
    ]
{
    parallel for b in bodies with [noalias, simd(8)] {
        let x := b.raw_accel
        let y := c.b0 * x + b.z1
        let next_z1 := c.b1 * x - c.a1 * y + b.z2
        let next_z2 := c.b2 * x - c.a2 * y
        set b.filt_accel <- y
        set b.z1 <- next_z1
        set b.z2 <- next_z2
    }
}

pub pipeline tick_physics_dsp(bodies: mut SensorBodies, coeffs: BiquadCoeffs, dt: f32[s])
    with [Deterministic]
{
    step step_kinematics(bodies, dt)
    step step_biquad_df2t(bodies, coeffs)
}

pub fn peak_kinetic_energy(bodies: SensorBodies) -> f32
    with [Read(SensorBodies.mass, SensorBodies.vel_x, SensorBodies.vel_y)]
{
    return bodies
        |> filter(fn(b) -> b.mass >= 1.0[kg])
        |> map(fn(b) -> 0.5 * b.mass * (b.vel_x * b.vel_x + b.vel_y * b.vel_y))
        |> max()
        ?? 0.0
}
"""

ROSETTA_B_CAPABILITY_PIPELINE = """\
// Rosetta Program (b): Capability-Sandboxed Concurrent Pipeline & Deterministic Effect Replay
module Rosetta.TelemetryGateway

policy [
    .deterministic := false,
    .dynamic_heap := false,
    .max_stack := 16_384,
    .forbid := [Ffi, Asm],
]

unit ms

pub type GatewayErr sum {
    Timeout,
    QueueFull,
    NetClosed,
    WalWriteFailed,
}

pub type EpochStats record {
    ingested: u32,
    persisted: u32,
    elapsed: u64[ms],
}

pub table IngressQueue[64] with [Static] {
    seq_no: u32,
    sensor_id: u32,
    reading_mv: u32,
    received_at: u64[ms],
    ready: bool,
}

pub effect Clock {
    fn now_ms() -> u64[ms]
    fn check_deadline(deadline: u64[ms]) -> Unit ! GatewayErr
}

pub effect Net {
    fn poll_packet() -> (u32, u32, u32)? ! GatewayErr
    fn send_backpressure_nack(queue_depth: u32) -> Unit ! GatewayErr
}

pub effect Store {
    fn append_wal(seq_no: u32, sensor_id: u32, reading_mv: u32) -> Unit ! GatewayErr
    fn sync_wal() -> Unit ! GatewayErr
}

pub fn ingest_batch(queue: mut IngressQueue, deadline: u64[ms], limit: u32) -> u32 ! GatewayErr
    with [Net, Clock, Write(IngressQueue)]
    requires limit <= 64
{
    mut count : u32 := 0
    while count < limit
        invariant count <= limit
    {
        Clock.check_deadline(deadline)?
        if queue.live_count >= 64 {
            Net.send_backpressure_nack(queue.live_count)?
            return ok(count)
        }
        match Net.poll_packet()? {
            case some((seq, sensor, mv)) -> {
                let slot := queue.try_spawn().ok_or(GatewayErr.QueueFull)?
                set queue[slot].seq_no <- seq
                set queue[slot].sensor_id <- sensor
                set queue[slot].reading_mv <- mv
                set queue[slot].received_at <- Clock.now_ms()
                set queue[slot].ready <- true
                set count <- count + 1
            }
            case none -> return ok(count)
        }
    }
    return ok(count)
}

pub fn flush_to_store(queue: mut IngressQueue) -> u32 ! GatewayErr
    with [Store, Write(IngressQueue)]
{
    mut flushed : u32 := 0
    defer {
        let _ := Store.sync_wal()
    }
    for row in queue {
        if row.ready {
            Store.append_wal(row.seq_no, row.sensor_id, row.reading_mv)?
            set row.ready <- false
            set flushed <- flushed + 1
        }
    }
    return ok(flushed)
}

pub fn run_gateway_epoch(queue: mut IngressQueue, budget: u64[ms]) -> EpochStats ! GatewayErr
    with [Net, Store, Clock, Write(IngressQueue)]
{
    let t0 := Clock.now_ms()
    let deadline := t0 +% budget
    let (rx_half, tx_half) := queue.split_spsc()
    nursery(.timeout := budget, .max_tasks := 2) {
        spawn ingest_batch(rx_half, deadline, 32)
        spawn flush_to_store(tx_half)
    }
    let elapsed := Clock.now_ms() -% t0
    return ok(EpochStats.{
        ingested := queue.ingested_count,
        persisted := queue.flushed_count,
        elapsed := elapsed,
    })
}

pub fn replay_gateway_deterministic(queue: mut IngressQueue) -> EpochStats ! GatewayErr
    with [Write(IngressQueue)]
{
    mut sim_clock : u64[ms] := 1_000[ms]
    mut sim_seq : u32 := 0
    mut result := EpochStats.{ ingested := 0, persisted := 0, elapsed := 0[ms] }
    simulate(.seed := 0x5EED) with {
        on Clock.now_ms() -> {
            set sim_clock <- sim_clock +% 1[ms]
            return sim_clock
        }
        on Clock.check_deadline(dl) -> {
            if sim_clock > dl {
                return err(GatewayErr.Timeout)
            }
            return ok(())
        }
        on Net.poll_packet() -> {
            if sim_seq >= 16 {
                return ok(none)
            }
            set sim_seq <- sim_seq + 1
            return ok(some((sim_seq, 42, 3_300)))
        }
        on Net.send_backpressure_nack(depth) -> ok(())
        on Store.append_wal(seq, sensor, mv) -> ok(())
        on Store.sync_wal() -> ok(())
    } {
        set result <- run_gateway_epoch(queue, 50[ms])?
    }
    return ok(result)
}
"""

ROSETTA_C_ESCROW_LEDGER = """\
// Rosetta Program (c): Typestate Escrow Ledger with Linear Handles & SMT Conservation
module Rosetta.EscrowLedger

policy [
    .deterministic := true,
    .dynamic_heap := false,
    .max_stack := 4_096,
    .forbid := [Net, Fs, Ffi],
]

unit usd_cents
unit epoch_ms

pub type LedgerErr sum {
    InsufficientFunds,
    Overflow,
    SlabFull,
    NotExpiredYet,
}

pub protocol EscrowProto {
    initial state Created {
        on fund -> Funded,
        on cancel -> Cancelled,
    }
    state Funded {
        on release -> Released,
        on dispute -> Disputed,
        on expire -> Refunded,
    }
    state Disputed {
        on resolve_seller -> Released,
        on resolve_buyer -> Refunded,
    }
    terminal state Released {}
    terminal state Refunded {}
    terminal state Cancelled {}
}

pub table Accounts[1_024] with [Static, Tmr] {
    avail: u64[usd_cents],
    locked: u64[usd_cents],
}

pub table Escrows[4_096] with [Static, Tmr] {
    buyer: Id[Accounts],
    seller: Id[Accounts],
    amount: u64[usd_cents] where self > 0[usd_cents],
    deadline: u64[epoch_ms],
}

pub fn total_funds(accounts: Accounts) -> u64[usd_cents]
    with [Read(Accounts.avail, Accounts.locked)]
{
    mut sum_cents : u64[usd_cents] := 0[usd_cents]
    for acct in accounts {
        set sum_cents <- sum_cents +% acct.avail +% acct.locked
    }
    return sum_cents
}

pub fn create_escrow(
    escrows: mut Escrows,
    buyer: Id[Accounts],
    seller: Id[Accounts],
    amount: u64[usd_cents],
    deadline: u64[epoch_ms],
) -> linear Id[Escrows @ Created] ! LedgerErr
    with [Write(Escrows)]
    requires buyer != seller
    requires amount > 0[usd_cents]
{
    let raw_id := escrows.try_spawn_state(EscrowProto.Created).ok_or(LedgerErr.SlabFull)?
    set escrows[raw_id].buyer <- buyer
    set escrows[raw_id].seller <- seller
    set escrows[raw_id].amount <- amount
    set escrows[raw_id].deadline <- deadline
    return ok(raw_id)
}

pub fn fund_escrow(
    accounts: mut Accounts,
    escrows: mut Escrows,
    handle: linear Id[Escrows @ Created],
) -> linear Id[Escrows @ Funded] ! LedgerErr
    with [Write(Accounts.avail, Accounts.locked), Write(Escrows)]
    ensures total_funds(accounts) = old(total_funds(accounts))
{
    let buyer := escrows[handle].buyer
    let amt := escrows[handle].amount
    if accounts[buyer].avail < amt {
        return err(LedgerErr.InsufficientFunds)
    }
    if accounts[buyer].locked > MAX_U64_CENTS - amt {
        return err(LedgerErr.Overflow)
    }
    set accounts[buyer].avail <- accounts[buyer].avail - amt
    set accounts[buyer].locked <- accounts[buyer].locked + amt
    let funded_handle := escrows.transition(handle, EscrowProto.fund)
    return ok(funded_handle)
}

pub fn release_escrow(
    accounts: mut Accounts,
    escrows: mut Escrows,
    handle: linear Id[Escrows @ Funded],
) -> Id[Escrows @ Released] ! LedgerErr
    with [Write(Accounts.avail, Accounts.locked), Write(Escrows)]
    requires accounts[escrows[handle].buyer].locked >= escrows[handle].amount
    ensures total_funds(accounts) = old(total_funds(accounts))
{
    let buyer := escrows[handle].buyer
    let seller := escrows[handle].seller
    let amt := escrows[handle].amount
    if accounts[seller].avail > MAX_U64_CENTS - amt {
        return err(LedgerErr.Overflow)
    }
    set accounts[buyer].locked <- accounts[buyer].locked - amt
    set accounts[seller].avail <- accounts[seller].avail + amt
    let released := escrows.transition(handle, EscrowProto.release)
    return ok(released)
}

pub fn expire_escrow(
    accounts: mut Accounts,
    escrows: mut Escrows,
    handle: linear Id[Escrows @ Funded],
    now: u64[epoch_ms],
) -> Id[Escrows @ Refunded] ! LedgerErr
    with [Write(Accounts.avail, Accounts.locked), Write(Escrows)]
    requires accounts[escrows[handle].buyer].locked >= escrows[handle].amount
    ensures total_funds(accounts) = old(total_funds(accounts))
{
    if now < escrows[handle].deadline {
        return err(LedgerErr.NotExpiredYet)
    }
    let buyer := escrows[handle].buyer
    let amt := escrows[handle].amount
    if accounts[buyer].avail > MAX_U64_CENTS - amt {
        return err(LedgerErr.Overflow)
    }
    set accounts[buyer].locked <- accounts[buyer].locked - amt
    set accounts[buyer].avail <- accounts[buyer].avail + amt
    let refunded := escrows.transition(handle, EscrowProto.expire)
    return ok(refunded)
}
"""

ROSETTA_D_WIRE_PARSER = """\
// Rosetta Program (d): Zero-Copy Binary Wire Parser Over Untrusted Network Bytes
module Rosetta.WireParser

policy [
    .deterministic := true,
    .dynamic_heap := false,
    .max_stack := 4_096,
    .forbid := [Net, Fs, Ffi],
]

const MAGIC_0 : u8 := 'V'
const MAGIC_1 : u8 := 'D'
const PROTO_VERSION : u8 := 1
const HEADER_BYTES : u32 := 10
const CHECKSUM_BYTES : u32 := 4
const ENVELOPE_BYTES : u32 := 14
const MAX_PAYLOAD_BYTES : u32 := 256

pub type ParseErr sum {
    TruncatedHeader,
    BadMagic,
    UnsupportedVersion(u8),
    UnknownKind(u8),
    PayloadTooLarge(u16),
    TruncatedPayload,
    ChecksumMismatch(u32, u32),
    InvalidKindPayloadSize,
    SlabFull,
}

pub type WireHeader wire(big_endian, packed) {
    magic0: u8,
    magic1: u8,
    version: u8,
    kind: u8,
    sequence: u32,
    payload_len: u16,
}

pub type ZeroCopyFrame record {
    sequence: u32,
    kind: u8,
    payload: Slice[u8] where self.len <= 256,
    checksum: u32,
    consumed: u32 where self >= 14 and self <= 270,
}

pub table DecodedFrames[256] with [Static] {
    sequence: u32,
    checksum: u32,
    case Ping {
        reserved: u8,
    },
    case Telemetry {
        sensor_id: u32,
        reading_mv: u32,
    },
    case Command {
        opcode: u32,
    },
}

fn read_be_u16(buf: Slice[u8], off: u32) -> u16
    requires off + 2 <= buf.len
{
    let hi := buf[off].to_u16() shl 8
    let lo := buf[off + 1].to_u16()
    return hi bit_or lo
}

fn read_be_u32(buf: Slice[u8], off: u32) -> u32
    requires off + 4 <= buf.len
{
    let b0 := buf[off].to_u32() shl 24
    let b1 := buf[off + 1].to_u32() shl 16
    let b2 := buf[off + 2].to_u32() shl 8
    let b3 := buf[off + 3].to_u32()
    return b0 bit_or b1 bit_or b2 bit_or b3
}

fn fnv1a_32(buf: Slice[u8]) -> u32 {
    mut hash : u32 := 2_166_136_261
    for b in buf {
        set hash <- (hash bit_xor b.to_u32()) *% 16_777_619
    }
    return hash
}

pub fn decode_one_zero_copy(raw: untrusted Slice[u8]) -> ZeroCopyFrame ! ParseErr
    ensures match result {
        case ok(frame) -> frame.consumed <= raw.len,
        case err(_) -> true,
    }
{
    let trusted := raw.as_checked_slice()
    if trusted.len < ENVELOPE_BYTES {
        return err(ParseErr.TruncatedHeader)
    }
    if trusted[0] != MAGIC_0 or trusted[1] != MAGIC_1 {
        return err(ParseErr.BadMagic)
    }
    let ver := trusted[2]
    if ver != PROTO_VERSION {
        return err(ParseErr.UnsupportedVersion(ver))
    }
    let kind := trusted[3]
    if kind != 1 and kind != 2 and kind != 3 {
        return err(ParseErr.UnknownKind(kind))
    }
    let seq := read_be_u32(trusted, 4)
    let len16 := read_be_u16(trusted, 8)
    let payload_len := len16.to_u32()
    if payload_len > MAX_PAYLOAD_BYTES {
        return err(ParseErr.PayloadTooLarge(len16))
    }
    let total_frame := ENVELOPE_BYTES + payload_len
    if trusted.len < total_frame {
        return err(ParseErr.TruncatedPayload)
    }
    let body_end := HEADER_BYTES + payload_len
    let expected_crc := fnv1a_32(trusted[0..body_end])
    let wire_crc := read_be_u32(trusted, body_end)
    if wire_crc != expected_crc {
        return err(ParseErr.ChecksumMismatch(expected_crc, wire_crc))
    }
    return ok(ZeroCopyFrame.{
        sequence := seq,
        kind := kind,
        payload := trusted[HEADER_BYTES..body_end],
        checksum := wire_crc,
        consumed := total_frame,
    })
}

pub fn decode_stream(raw: untrusted Slice[u8], out_frames: mut DecodedFrames) -> u32 ! ParseErr
    with [Write(DecodedFrames)]
{
    mut cursor := raw
    mut decoded : u32 := 0
    while cursor.len > 0 {
        let view := decode_one_zero_copy(cursor)?
        match view.kind {
            case 1 -> {
                if view.payload.len != 0 {
                    return err(ParseErr.InvalidKindPayloadSize)
                }
                let id := out_frames.try_spawn_case(DecodedFrames.Ping).ok_or(ParseErr.SlabFull)?
                set out_frames[id].sequence <- view.sequence
                set out_frames[id].checksum <- view.checksum
                set out_frames[id].reserved <- 0
            }
            case 2 -> {
                if view.payload.len != 8 {
                    return err(ParseErr.InvalidKindPayloadSize)
                }
                let id := out_frames.try_spawn_case(DecodedFrames.Telemetry).ok_or(ParseErr.SlabFull)?
                set out_frames[id].sequence <- view.sequence
                set out_frames[id].checksum <- view.checksum
                set out_frames[id].sensor_id <- read_be_u32(view.payload, 0)
                set out_frames[id].reading_mv <- read_be_u32(view.payload, 4)
            }
            case _ -> {
                if view.payload.len != 4 {
                    return err(ParseErr.InvalidKindPayloadSize)
                }
                let id := out_frames.try_spawn_case(DecodedFrames.Command).ok_or(ParseErr.SlabFull)?
                set out_frames[id].sequence <- view.sequence
                set out_frames[id].checksum <- view.checksum
                set out_frames[id].opcode <- read_be_u32(view.payload, 0)
            }
        }
        set cursor <- cursor[view.consumed..cursor.len]
        set decoded <- decoded + 1
    }
    return ok(decoded)
}
"""

ROSETTA_E_INLINE_VERIFICATION = """\
// Rosetta Program (e): Inline Property-Based (`forall`), Metamorphic (`law`), & Seeded Simulation Specs
module Rosetta.VerificationSpecs

policy [
    .deterministic := true,
    .dynamic_heap := false,
    .max_stack := 8_192,
    .forbid := [Net, Fs, Ffi],
]

import Rosetta.WireParser.{decode_one_zero_copy, encode_telemetry_frame, encode_command_frame}
import Rosetta.EscrowLedger.{total_funds, create_escrow, fund_escrow, release_escrow, expire_escrow}

unit usd_cents
unit epoch_ms

law WireTelemetryRoundTrip {
    forall seq: u32, sensor_id: u32, reading_mv: u32 {
        let encoded := encode_telemetry_frame(seq, sensor_id, reading_mv)
        let parsed := decode_one_zero_copy(encoded)
        match parsed {
            case ok(frame) -> {
                assert frame.sequence = seq
                assert frame.kind = 2
                assert frame.payload.len = 8
                assert frame.consumed = 22
            }
            case err(_) -> {
                assert false, "valid encoded frame must never fail closed"
            }
        }
    }
}

law WireStrictPrefixFailsClosed {
    forall seq: u32, opcode: u32, cut: u32
        where cut < 18
    {
        let full := encode_command_frame(seq, opcode)
        let prefix := full[0..cut]
        let outcome := decode_one_zero_copy(prefix)
        assert is_err(outcome), "every truncated wire prefix must reject without over-read"
    }
}

law WireMetamorphicSingleBitFlipRejected {
    forall seq: u32, opcode: u32, idx: u32, bit_mask: u8
        where idx < 18 and bit_mask != 0
    {
        let clean := encode_command_frame(seq, opcode)
        let corrupted := flip_byte_at(clean, idx, bit_mask)
        assert is_err(decode_one_zero_copy(corrupted))
    }
}

law EscrowConservationMetamorphic {
    forall buyer_init: u64[usd_cents], seller_init: u64[usd_cents], amount: u64[usd_cents]
        where amount > 0[usd_cents]
            and amount <= buyer_init
            and buyer_init <= 1_000_000_000[usd_cents]
            and seller_init <= 1_000_000_000[usd_cents]
    {
        let conserved := buyer_init + seller_init
        let released_total := run_fund_then_release(buyer_init, seller_init, amount)
        let expired_total := run_fund_then_expire(buyer_init, seller_init, amount)
        assert released_total = conserved
        assert expired_total = conserved
        assert released_total = expired_total
    }
}

verify DeterministicEscrowWireReplay {
    policy(.deterministic := true, .dynamic_heap := false)
    mut virtual_now : u64[epoch_ms] := 10_000[epoch_ms]
    simulate(.seed := 0x5EED, .steps := 256) with {
        on Clock.now_ms() -> {
            set virtual_now <- virtual_now +% 5[epoch_ms]
            return virtual_now
        }
        on Net.next_wire_packet() -> synthetic_valid_or_corrupt_packet(virtual_now)
    } {
        let report := execute_escrow_wire_harness(256)
        assert report.initial_total = report.final_total
        assert report.oob_traps = 0
        assert report.double_releases = 0
    }
}
"""


# ============================================================================
# PART B: 6-LANGUAGE QUANTITATIVE TOKEN, CHARACTER, & WORKING-MEMORY BENCHMARK
# ============================================================================
# Equivalent, complete, idiomatic implementations of the canonical Safe Binary
# Header Validation + Checked Escrow Transfer benchmark across 6 languages:
#   1. Verid (Clean-Slate)
#   2. Dekker (.dk)
#   3. Rust
#   4. Koka
#   5. Zig
#   6. Python (typed 3.12+)

BENCHMARK_VERID = """\
pub fn settle_packet(
    raw: untrusted Slice[u8],
    accounts: mut Accounts,
    src: Id[Accounts],
    dst: Id[Accounts],
) -> u64[usd_cents] ! SettleErr
    with [Write(Accounts.balance)]
    requires src != dst
    ensures total_balance(accounts) = old(total_balance(accounts))
{
    let buf := raw.as_checked_slice()
    if buf.len < 12 or buf[0] != 'V' or buf[1] != 'D' {
        return err(SettleErr.BadHeader)
    }
    let cents := read_be_u64(buf, 4).as_unit[usd_cents]()
    if cents = 0[usd_cents] or accounts[src].balance < cents {
        return err(SettleErr.InsufficientFunds)
    }
    if accounts[dst].balance > MAX_CENTS - cents {
        return err(SettleErr.Overflow)
    }
    set accounts[src].balance <- accounts[src].balance - cents
    set accounts[dst].balance <- accounts[dst].balance + cents
    return ok(cents)
}
"""

BENCHMARK_DEKKER = """\
pub u64 ! SettleErr SettlePacket(
    in Arena raw,
    Accounts accounts,
    Id<Accounts> src,
    Id<Accounts> dst,
)
    requires src != dst
{
    if (raw.UsedBytes < 12 || raw.ByteAt(0) != 'V' || raw.ByteAt(1) != 'D') {
        return err SettleErr.BadHeader;
    }
    u64 cents = ReadBeU64(raw, 4);
    if (!accounts.TryGet(src, out var sRef) || !accounts.TryGet(dst, out var dRef)) {
        return err SettleErr.InvalidAccount;
    }
    if (cents == 0 || sRef.Balance < cents) {
        return err SettleErr.InsufficientFunds;
    }
    if (dRef.Balance > u64.MaxValue - cents) {
        return err SettleErr.Overflow;
    }
    sRef.Balance -= cents;
    dRef.Balance += cents;
    return ok cents;
}
"""

BENCHMARK_RUST = """\
pub fn settle_packet(
    raw: &[u8],
    accounts: &mut AccountsSlab,
    src: AccountId,
    dst: AccountId,
) -> Result<UsdCents, SettleErr> {
    if src == dst {
        return Err(SettleErr::SameAccount);
    }
    if raw.len() < 12 || raw[0] != b'V' || raw[1] != b'D' {
        return Err(SettleErr::BadHeader);
    }
    let cents_raw = u64::from_be_bytes(
        raw[4..12].try_into().map_err(|_| SettleErr::BadHeader)?
    );
    let cents = UsdCents(cents_raw);
    let src_bal = accounts.get(src).ok_or(SettleErr::InvalidAccount)?.balance;
    let dst_bal = accounts.get(dst).ok_or(SettleErr::InvalidAccount)?.balance;
    if cents.0 == 0 || src_bal.0 < cents.0 {
        return Err(SettleErr::InsufficientFunds);
    }
    let new_dst = dst_bal.0.checked_add(cents.0).ok_or(SettleErr::Overflow)?;
    accounts.get_mut(src).ok_or(SettleErr::InvalidAccount)?.balance = UsdCents(src_bal.0 - cents.0);
    accounts.get_mut(dst).ok_or(SettleErr::InvalidAccount)?.balance = UsdCents(new_dst);
    Ok(cents)
}
"""

BENCHMARK_KOKA = """\
pub fun settle-packet(
    raw : vector<int>,
    accounts : vector<account>,
    src : int,
    dst : int
) : <exn,div> either<settle-err, usd-cents>
    if src == dst then return Left(SameAccount)
    if raw.length < 12 || raw[0] != 86 || raw[1] != 68 then
        return Left(BadHeader)
    val cents = Usd-cents(read-be-u64(raw, 4))
    val s-acct = accounts[src]
    val d-acct = accounts[dst]
    if cents.unbox <= 0 || s-acct.balance.unbox < cents.unbox then
        return Left(InsufficientFunds)
    if d-acct.balance.unbox > max-cents - cents.unbox then
        return Left(Overflow)
    val updated1 = accounts.update-at(src, s-acct(balance = Usd-cents(s-acct.balance.unbox - cents.unbox)))
    val _updated2 = updated1.update-at(dst, d-acct(balance = Usd-cents(d-acct.balance.unbox + cents.unbox)))
    Right(cents)
"""

BENCHMARK_ZIG = """\
pub fn settlePacket(
    raw: []const u8,
    accounts: *AccountsSlab,
    src: AccountId,
    dst: AccountId,
) SettleErr!u64 {
    if (src == dst) return error.SameAccount;
    if (raw.len < 12 or raw[0] != 'V' or raw[1] != 'D') {
        return error.BadHeader;
    }
    const cents = std.mem.readInt(u64, raw[4..12], .big);
    const s_ptr = accounts.getPtr(src) orelse return error.InvalidAccount;
    const d_ptr = accounts.getPtr(dst) orelse return error.InvalidAccount;
    if (cents == 0 or s_ptr.balance < cents) {
        return error.InsufficientFunds;
    }
    const next_dst = std.math.add(u64, d_ptr.balance, cents) catch return error.Overflow;
    s_ptr.balance -= cents;
    d_ptr.balance = next_dst;
    return cents;
}
"""

BENCHMARK_PYTHON = """\
def settle_packet(
    raw: bytes,
    accounts: AccountsSlab,
    src: AccountId,
    dst: AccountId,
) -> UsdCents:
    if src == dst:
        raise SettleError("same_account")
    if len(raw) < 12 or raw[0] != 0x56 or raw[1] != 0x44:
        raise SettleError("bad_header")
    cents = int.from_bytes(raw[4:12], byteorder="big")
    src_acct = accounts.get(src)
    dst_acct = accounts.get(dst)
    if cents == 0 or src_acct.balance < cents:
        raise SettleError("insufficient_funds")
    if dst_acct.balance > MAX_U64 - cents:
        raise SettleError("overflow")
    src_acct.balance -= cents
    dst_acct.balance += cents
    return UsdCents(cents)
"""


GENERIC_TOKEN_RE = re.compile(
    r"""
      "(?:\\.|[^"\\])*"                 # double-quoted string
    | b?'(?:\\.|[^'\\])+'               # char / byte literal
    | 0[xX][0-9a-fA-F_]+                # hex number
    | \d+(?:\.\d+)?                     # decimal int / float
    | :=|<-|->|\|>|\?\?|\?\.|\.\.=|\.\. # multi-char Verid/functional ops
    | ::|=>|&&|\|\||==|!=|<=|>=|\+=|-=  # multi-char C/Rust/Dekker ops
    | \*%|\*\||\+%|-%|\+\||-\|          # explicit overflow ops
    | [A-Za-z_][A-Za-z0-9_]*            # identifier or keyword
    | [^\s]                             # single punctuation/operator
    """,
    re.VERBOSE,
)


def strip_comments(code: str, lang: str) -> str:
    out_lines: List[str] = []
    for line in code.splitlines():
        if lang == "Python":
            idx = line.find("#")
        else:
            idx = line.find("//")
        if idx >= 0:
            line = line[:idx]
        out_lines.append(line)
    return "\n".join(out_lines)


@dataclass(frozen=True)
class LangMetrics:
    language: str
    tokens: int
    non_ws_chars: int
    lines: int
    peak_delimiter_nesting: int
    peak_wm_chunks: int


def measure_code_metrics(language: str, code: str) -> LangMetrics:
    clean = strip_comments(code, language)
    tokens = GENERIC_TOKEN_RE.findall(clean)
    non_ws_chars = sum(len(t) for t in tokens)
    non_empty_lines = sum(1 for ln in clean.splitlines() if ln.strip())

    # 1. Peak Syntactic Delimiter / Indentation Nesting Depth
    # Tracks simultaneous open `{`, `(`, `[` plus `<` when used as generic brackets
    depth = 0
    peak_depth = 0
    for idx, tok in enumerate(tokens):
        if tok in ("(", "[", "{"):
            depth += 1
            peak_depth = max(peak_depth, depth)
        elif tok in (")", "]", "}"):
            depth = max(0, depth - 1)
        elif tok == "<" and language in ("Dekker", "Rust", "Koka"):
            # Heuristic: generic angle bracket if preceded by identifier or `:`
            if idx == 0 or (re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", tokens[idx - 1]) or tokens[idx - 1] == ":"):
                # Verify matching `>` on same statement region
                depth += 1
                peak_depth = max(peak_depth, depth)
        elif tok == ">" and language in ("Dekker", "Rust", "Koka") and depth > 0:
            if idx > 0 and (re.fullmatch(r"[A-Za-z0-9_?]+", tokens[idx - 1]) or tokens[idx - 1] in (">", "]")):
                depth = max(0, depth - 1)

    if language == "Python":
        # Python replaces `{ ... }` with significant indentation levels
        for ln in clean.splitlines():
            if ln.strip():
                indent_levels = (len(ln) - len(ln.lstrip(" "))) // 4
                line_parens = 0
                for ch in ln:
                    if ch in "([":
                        line_parens += 1
                        peak_depth = max(peak_depth, indent_levels + line_parens)
                    elif ch in ")]":
                        line_parens = max(0, line_parens - 1)
                peak_depth = max(peak_depth, indent_levels)

    # 2. Peak Working-Memory Chunk Depth per Logical Statement (Cowan 4 +/- 1 model):
    # Counts distinct live cognitive obligations in a single statement/line before
    # syntactic chunk closure:
    #   (a) nesting context >= 1 (+1 per open block/sub-expression level above body base),
    #   (b) distinct state/borrow/unwrap/error/indexing operations chained in one statement,
    #   (c) mixed operator precedence / unwrapping wrappers on the same statement.
    peak_chunks = 0
    block_level = 0
    for raw_ln in clean.splitlines():
        s = raw_ln.strip()
        if not s:
            continue
        ln_tokens = GENERIC_TOKEN_RE.findall(s)
        if not ln_tokens:
            continue

        # Active chunk count on this line
        active_context = max(0, block_level - 1)  # 0 at top of fn body, +1 inside if/loop
        if language == "Python":
            indent = (len(raw_ln) - len(raw_ln.lstrip(" "))) // 4
            active_context = max(0, indent - 1)

        sub_expr_nesting = 0
        max_sub_nesting = 0
        ops_and_wrappers = 0
        for j, tk in enumerate(ln_tokens):
            if tk in ("(", "["):
                sub_expr_nesting += 1
                max_sub_nesting = max(max_sub_nesting, sub_expr_nesting)
            elif tk in (")", "]"):
                sub_expr_nesting = max(0, sub_expr_nesting - 1)

            # Count distinct cognitive transformations on the line:
            # borrows/lifetimes/pointers, error propagation/unwrap, compound logic,
            # explicit newtype boxing/unboxing, mutation, or out-var cursor binding.
            if tk in (
                "?",
                "orelse",
                "catch",
                "map_err",
                "ok_or",
                "try_into",
                "TryGet",
                "out",
                "&",
                "*",
                "unbox",
                "update",
                "raise",
                "&&",
                "||",
                "and",
                "or",
                "<-",
                "+=",
                "-=",
            ):
                ops_and_wrappers += 1

        line_chunks = 1 + active_context + max(0, max_sub_nesting - 1) + min(4, ops_and_wrappers)
        peak_chunks = max(peak_chunks, line_chunks)

        for tk in ln_tokens:
            if tk == "{":
                block_level += 1
            elif tk == "}":
                block_level = max(0, block_level - 1)

    return LangMetrics(
        language=language,
        tokens=len(tokens),
        non_ws_chars=non_ws_chars,
        lines=non_empty_lines,
        peak_delimiter_nesting=peak_depth,
        peak_wm_chunks=peak_chunks,
    )


def main() -> int:
    print("=" * 78)
    print("PART A1: `Verid` FORMAL CFG & MECHANICAL LL(1) (k = 1) PROOF")
    print("=" * 78)
    nullable, first, follow, table, conflicts = verify_ll1_grammar(
        GRAMMAR, TERMINALS, start_symbol="Module"
    )
    num_nts = len(GRAMMAR)
    num_prods = sum(len(alts) for alts in GRAMMAR.values())
    num_terms = len(TERMINALS)

    print(f"Terminals     : {num_terms}")
    print(f"Non-Terminals : {num_nts} (100% reachable, 100% productive)")
    print(f"Productions   : {num_prods}")
    print(f"Nullable NTs  : {len(nullable)}")
    print(f"LL(1) Table   : {len(table)} deterministic (NonTerminal, Lookahead) entries")

    if conflicts:
        print(f"\nLL(1) FAILED WITH {len(conflicts)} CONFLICTS:")
        for c in conflicts:
            print(f"  - {c}")
        return 1

    print(
        f"\nLL(1) VERIFIED: 0 conflicts across {num_nts} non-terminals and {num_prods} productions (k = 1)"
    )

    # Print key non-terminal FIRST/FOLLOW witnesses for formal inclusion
    witness_nts = [
        "TopDecl",
        "ItemDecl",
        "TypeBody",
        "TableFlavor",
        "Stmt",
        "LogicTail",
        "RelOrBitTail",
        "PostfixOp",
        "PrimaryExpr",
        "Arg",
    ]
    print("\nSelected Disjoint FIRST / FOLLOW Witness Sets:")
    for nt in witness_nts:
        f_set = sorted(first[nt])
        fl_set = sorted(follow[nt])
        is_null = "yes" if nt in nullable else "no"
        print(f"  {nt:14s} | nullable={is_null:3s} | |FIRST|={len(f_set):2d} {f_set}")
        if nt in nullable:
            print(f"  {'':14s} | FOLLOW       | |FOLLOW|={len(fl_set):2d} {fl_set}")

    print("\n" + "=" * 78)
    print("PART A2: O(N) TABLE-DRIVEN LL(1) PARSE OF ALL 5 ROSETTA STONE PROGRAMS")
    print("=" * 78)
    rosetta_suite = [
        ("Program (a) SoA Kinematics & Biquad DSP", ROSETTA_A_PHYSICS_DSP),
        ("Program (b) Capability Gateway & Replay", ROSETTA_B_CAPABILITY_PIPELINE),
        ("Program (c) Typestate Escrow & SMT Conservation", ROSETTA_C_ESCROW_LEDGER),
        ("Program (d) Zero-Copy Untrusted Wire Parser", ROSETTA_D_WIRE_PARSER),
        ("Program (e) Inline Laws & Deterministic Sim", ROSETTA_E_INLINE_VERIFICATION),
    ]
    for title, src in rosetta_suite:
        tok_count, deriv_steps = parse_verid_ll1(src, table, TERMINALS)
        m = measure_code_metrics("Verid", src)
        print(
            f"  [PASS] {title:48s} | tokens={tok_count:3d} | non_ws_chars={m.non_ws_chars:4d} "
            f"| lines={m.lines:2d} | LL(1)_steps={deriv_steps:4d} ({deriv_steps / max(1, tok_count):.2f}x O(N))"
        )

    print("\n" + "=" * 78)
    print("PART B: 6-LANGUAGE HEAD-TO-HEAD QUANTITATIVE BENCHMARK (`settle_packet`)")
    print("=" * 78)
    benchmarks = [
        ("Verid (Clean-Slate)", BENCHMARK_VERID),
        ("Dekker (.dk)", BENCHMARK_DEKKER),
        ("Rust", BENCHMARK_RUST),
        ("Koka", BENCHMARK_KOKA),
        ("Zig", BENCHMARK_ZIG),
        ("Python 3.12", BENCHMARK_PYTHON),
    ]
    print(
        f"{'Language':22s} | {'Tokens':>6s} | {'NonWS Chars':>11s} | {'Lines':>5s} | "
        f"{'Peak Nesting':>12s} | {'Peak WM Chunks':>14s}"
    )
    print("-" * 78)
    for label, code in benchmarks:
        lang_key = label.split()[0]
        m = measure_code_metrics(lang_key, code)
        print(
            f"{label:22s} | {m.tokens:6d} | {m.non_ws_chars:11d} | {m.lines:5d} | "
            f"{m.peak_delimiter_nesting:12d} | {m.peak_wm_chunks:14d}"
        )


    # Also verify any standalone .vd files in ../rosetta/ when present on disk
    from pathlib import Path as _Path
    _rosetta_dir = _Path(__file__).resolve().parent.parent / "rosetta"
    if _rosetta_dir.is_dir():
        _vd_files = sorted(_rosetta_dir.glob("*.vd"))
        if _vd_files:
            print()
            print("=" * 78)
            print(f"PART A3: DISK VERIFICATION OF {len(_vd_files)} STANDALONE ROSETTA `.vd` FILES")
            print("=" * 78)
            for _vf in _vd_files:
                _vsrc = _vf.read_text(encoding="utf-8")
                _tc, _st = parse_verid_ll1(_vsrc, table, TERMINALS)
                print(f"  [PASS] {_vf.name:<44} | tokens={_tc:<4} | LL(1)_steps={_st}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
