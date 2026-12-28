#![forbid(unsafe_code)]

use std::fmt::Write;

/// Byte-offset and 1-based line/column source span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub line: u32,
    pub col: u32,
}

impl Span {
    pub const fn new(start: u32, end: u32, line: u32, col: u32) -> Self {
        Self {
            start,
            end,
            line,
            col,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

/// Structured compiler diagnostic aligned with Spec Section 10.3 (`dekker check --json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub category: String,
    pub message: String,
    pub span: Span,
    pub hint: Option<String>,
    pub repair_options: Vec<String>,
    pub ebnf_hint: Option<String>,
}

/// Collection of compiler diagnostics.
#[derive(Debug, Default, Clone)]
pub struct DiagnosticBag {
    items: Vec<Diagnostic>,
}

impl DiagnosticBag {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub fn push(&mut self, diag: Diagnostic) {
        self.items.push(diag);
    }

    pub fn error(&mut self, code: &str, category: &str, message: impl Into<String>, span: Span) {
        self.items.push(Diagnostic {
            code: code.to_string(),
            severity: Severity::Error,
            category: category.to_string(),
            message: message.into(),
            span,
            hint: None,
            repair_options: Vec::new(),
            ebnf_hint: None,
        });
    }

    /// Emits an error that already carries a human help line and a concrete repair.
    pub fn error_with_repair(
        &mut self,
        code: &str,
        category: &str,
        message: impl Into<String>,
        span: Span,
        hint: impl Into<String>,
        repair: impl Into<String>,
    ) {
        self.items.push(Diagnostic {
            code: code.to_string(),
            severity: Severity::Error,
            category: category.to_string(),
            message: message.into(),
            span,
            hint: Some(hint.into()),
            repair_options: vec![repair.into()],
            ebnf_hint: None,
        });
    }

    pub fn foreign_idiom(
        &mut self,
        code: &str,
        message: impl Into<String>,
        span: Span,
        hint: impl Into<String>,
        repair: impl Into<String>,
        ebnf: Option<&str>,
    ) {
        self.items.push(Diagnostic {
            code: code.to_string(),
            severity: Severity::Error,
            category: "foreign_idiom".to_string(),
            message: message.into(),
            span,
            hint: Some(hint.into()),
            repair_options: vec![repair.into()],
            ebnf_hint: ebnf.map(ToString::to_string),
        });
    }

    pub fn has_errors(&self) -> bool {
        self.items.iter().any(|d| d.severity == Severity::Error)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn items(&self) -> &[Diagnostic] {
        &self.items
    }

    pub fn to_human(&self, filename: &str) -> String {
        self.to_human_with_source(filename, None)
    }

    /// Renders diagnostics in the `rustc` layout: code, message, source line, caret, help, repair.
    pub fn to_human_with_source(&self, filename: &str, source: Option<&str>) -> String {
        match source {
            Some(src) => self.to_human_with_sources(filename, &[(filename, src)]),
            None => self.to_human_with_sources(filename, &[]),
        }
    }

    /// Renders diagnostics, attaching the matching source file for each span.
    ///
    /// `sources` is a list of `(path, text)` pairs. Package checks pass the
    /// manifest plus every known `.dk` module so a span can highlight the
    /// offending source even when the CLI label is `dekker.toml`.
    pub fn to_human_with_sources(&self, filename: &str, sources: &[(&str, &str)]) -> String {
        let mut out = String::new();
        for d in &self.items {
            let (label, source) = select_source(d, filename, sources);
            render_diagnostic(&mut out, d, label, source);
            out.push('\n');
        }
        out
    }

    /// Strict zero-dependency JSON serializer for `dekker0 check --json`.
    pub fn to_json(&self, filename: &str) -> String {
        let mut out = String::new();
        out.push_str("{\n");
        let _ = writeln!(out, "  \"compiler_version\": \"0.2.0\",");
        let _ = writeln!(out, "  \"file\": \"{}\",", json_escape(filename));
        let _ = writeln!(
            out,
            "  \"status\": \"{}\",",
            if self.has_errors() { "FAILED" } else { "OK" }
        );
        out.push_str("  \"diagnostics\": [");
        if !self.items.is_empty() {
            out.push('\n');
        }
        for (idx, d) in self.items.iter().enumerate() {
            out.push_str("    {\n");
            let _ = writeln!(out, "      \"code\": \"{}\",", json_escape(&d.code));
            let _ = writeln!(out, "      \"severity\": \"{}\",", d.severity.as_str());
            let _ = writeln!(out, "      \"category\": \"{}\",", json_escape(&d.category));
            let _ = writeln!(out, "      \"message\": \"{}\",", json_escape(&d.message));
            let _ = writeln!(
                out,
                "      \"span\": {{ \"start\": {}, \"end\": {}, \"line\": {}, \"col\": {} }},",
                d.span.start, d.span.end, d.span.line, d.span.col
            );
            match &d.hint {
                Some(h) => {
                    let _ = writeln!(out, "      \"hint\": \"{}\",", json_escape(h));
                }
                None => out.push_str("      \"hint\": null,\n"),
            }
            out.push_str("      \"repair_options\": [");
            for (r_idx, r) in d.repair_options.iter().enumerate() {
                if r_idx > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "\"{}\"", json_escape(r));
            }
            out.push_str("],\n");
            match &d.ebnf_hint {
                Some(e) => {
                    let _ = writeln!(out, "      \"ebnf_hint\": \"{}\"", json_escape(e));
                }
                None => out.push_str("      \"ebnf_hint\": null\n"),
            }
            if idx + 1 < self.items.len() {
                out.push_str("    },\n");
            } else {
                out.push_str("    }\n");
            }
        }
        if !self.items.is_empty() {
            out.push_str("  ]\n");
        } else {
            out.push_str("]\n");
        }
        out.push_str("}\n");
        out
    }
}

fn render_diagnostic(out: &mut String, d: &Diagnostic, filename: &str, source: Option<&str>) {
    let _ = writeln!(out, "{}[{}]: {}", d.severity.as_str(), d.code, d.message);

    let refined = source
        .map(|src| refine_span_for_message(src, d))
        .unwrap_or(d.span);
    let snippet = source.and_then(|src| snippet_for_span(src, refined));
    let (line, col) = snippet
        .as_ref()
        .map(|s| (s.start_line, s.start_col))
        .unwrap_or((d.span.line.max(1), d.span.col.max(1)));
    let _ = writeln!(out, "  --> {}:{}:{}", filename, line, col);

    if let Some(sn) = &snippet {
        render_snippet(out, sn);
    }

    let hint = d
        .hint
        .clone()
        .or_else(|| default_help(&d.code).map(str::to_string));
    if let Some(hint) = hint {
        let _ = writeln!(out, "   = help: {}", hint);
    }

    let line_text = snippet.as_ref().and_then(|s| {
        s.lines
            .iter()
            .find(|l| !l.is_ellipsis)
            .map(|l| l.display.as_str())
    });
    let repairs = if d.repair_options.is_empty() {
        default_repairs(
            d,
            snippet.as_ref().and_then(|s| s.primary_text.as_deref()),
            line_text,
        )
    } else {
        d.repair_options.clone()
    };
    for repair in &repairs {
        let _ = writeln!(out, "   = repair: {}", repair);
    }
    if let Some(ebnf) = &d.ebnf_hint {
        let _ = writeln!(out, "   = note: expected {}", ebnf);
    }
}

struct SourceSnippet {
    start_line: u32,
    start_col: u32,
    end_line: u32,
    lines: Vec<SnippetLine>,
    ellipsis: bool,
    primary_text: Option<String>,
    gutter_width: usize,
}

struct SnippetLine {
    number: u32,
    display: String,
    underline_start: usize,
    underline_width: usize,
    is_ellipsis: bool,
}

fn snippet_for_span(source: &str, span: Span) -> Option<SourceSnippet> {
    if source.is_empty() {
        return None;
    }
    let map = LineMap::new(source);
    if map.lines.is_empty() {
        return None;
    }

    let (start_off, end_off) = resolve_offsets(source, &map, span);
    let start_loc = map.location(start_off);
    let end_loc = if end_off > start_off {
        map.location(end_off.saturating_sub(1))
    } else {
        start_loc
    };

    let start_line = start_loc.0;
    let end_line = end_loc.0.max(start_line);
    let tab_width = map.tab_width;
    let gutter_width = end_line.to_string().len().max(start_line.to_string().len());

    let start_col = map.display_col(start_line, start_loc.1, tab_width).max(1);
    let primary_text = source
        .get(start_off..end_off.min(source.len()))
        .map(|s| s.replace('\n', " ").replace('\r', "").trim().to_string())
        .filter(|s| !s.is_empty());

    let show_all = end_line.saturating_sub(start_line) <= 3;
    let mut lines = Vec::new();
    if start_line == end_line {
        let display = map.display_line(start_line, tab_width);
        let width = underline_width_on_line(&map, start_line, start_off, end_off, tab_width);
        let ul_start = start_col.saturating_sub(1) as usize;
        lines.push(SnippetLine {
            number: start_line,
            display,
            underline_start: ul_start,
            underline_width: width,
            is_ellipsis: false,
        });
    } else {
        let first_display = map.display_line(start_line, tab_width);
        let first_width = first_display
            .chars()
            .count()
            .saturating_sub(start_col.saturating_sub(1) as usize)
            .max(1);
        lines.push(SnippetLine {
            number: start_line,
            display: first_display,
            underline_start: start_col.saturating_sub(1) as usize,
            underline_width: first_width,
            is_ellipsis: false,
        });
        if show_all {
            for n in (start_line + 1)..end_line {
                let display = map.display_line(n, tab_width);
                let width = display.chars().count().max(1);
                lines.push(SnippetLine {
                    number: n,
                    display,
                    underline_start: 0,
                    underline_width: width,
                    is_ellipsis: false,
                });
            }
        } else {
            lines.push(SnippetLine {
                number: 0,
                display: "...".to_string(),
                underline_start: 0,
                underline_width: 0,
                is_ellipsis: true,
            });
        }
        let last_display = map.display_line(end_line, tab_width);
        let last_end_col = map.display_col(end_line, end_loc.1 + 1, tab_width).max(1);
        lines.push(SnippetLine {
            number: end_line,
            display: last_display,
            underline_start: 0,
            underline_width: last_end_col.max(1) as usize,
            is_ellipsis: false,
        });
    }

    Some(SourceSnippet {
        start_line,
        start_col,
        end_line,
        lines,
        ellipsis: !show_all && start_line != end_line,
        primary_text,
        gutter_width,
    })
}

fn render_snippet(out: &mut String, sn: &SourceSnippet) {
    let pad = " ".repeat(sn.gutter_width);
    let _ = writeln!(out, "{} |", pad);
    for line in &sn.lines {
        if line.is_ellipsis {
            let _ = writeln!(out, "{} | ...", pad);
            continue;
        }
        let _ = writeln!(
            out,
            "{:>width$} | {}",
            line.number,
            line.display,
            width = sn.gutter_width
        );
        if line.underline_width > 0 {
            let _ = writeln!(
                out,
                "{} | {}{}",
                pad,
                " ".repeat(line.underline_start),
                "^".repeat(line.underline_width)
            );
        }
    }
    let _ = writeln!(out, "{} |", pad);
    let _ = sn.ellipsis;
    let _ = sn.end_line;
}

struct LineMap<'a> {
    source: &'a str,
    lines: Vec<LineRec<'a>>,
    tab_width: usize,
}

struct LineRec<'a> {
    start: usize,
    text: &'a str,
}

impl<'a> LineMap<'a> {
    fn new(source: &'a str) -> Self {
        let uses_tabs = source.contains('\t');
        let mut lines = Vec::new();
        let bytes = source.as_bytes();
        let mut start = 0usize;
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'\n' {
                let mut end = i;
                if end > start && bytes[end - 1] == b'\r' {
                    end -= 1;
                }
                lines.push(LineRec {
                    start,
                    text: &source[start..end],
                });
                i += 1;
                start = i;
            } else {
                i += 1;
            }
        }
        if start < source.len() || lines.is_empty() {
            let mut end = source.len();
            if end > start && bytes.get(end - 1) == Some(&b'\r') {
                end -= 1;
            }
            lines.push(LineRec {
                start,
                text: &source[start..end],
            });
        }
        Self {
            source,
            lines,
            tab_width: if uses_tabs { 4 } else { 1 },
        }
    }

    fn location(&self, offset: usize) -> (u32, usize) {
        let offset = offset.min(self.source.len());
        let mut line_idx = 0usize;
        for (i, line) in self.lines.iter().enumerate() {
            if line.start <= offset {
                line_idx = i;
            } else {
                break;
            }
        }
        let line = &self.lines[line_idx];
        let col_bytes = offset.saturating_sub(line.start).min(line.text.len());
        ((line_idx as u32) + 1, col_bytes)
    }

    fn display_line(&self, line_no: u32, tab_width: usize) -> String {
        let Some(line) = self.lines.get(line_no.saturating_sub(1) as usize) else {
            return String::new();
        };
        expand_tabs(line.text, tab_width)
    }

    fn display_col(&self, line_no: u32, byte_in_line: usize, tab_width: usize) -> u32 {
        let Some(line) = self.lines.get(line_no.saturating_sub(1) as usize) else {
            return 1;
        };
        (display_width_prefix(line.text, byte_in_line, tab_width) as u32).saturating_add(1)
    }
}

fn resolve_offsets(source: &str, map: &LineMap<'_>, span: Span) -> (usize, usize) {
    let len = source.len();
    let start = span.start as usize;
    let end = span.end as usize;
    if start <= len && end <= len && (start < end || start > 0) {
        let clamped_start = start.min(len);
        let clamped_end = end.min(len).max(clamped_start);
        return (clamped_start, clamped_end);
    }
    // Fall back to 1-based line/col when byte offsets are missing (manifest spans).
    let line_no = span.line.max(1);
    let col = span.col.max(1) as usize;
    if let Some(line) = map.lines.get(line_no.saturating_sub(1) as usize) {
        let byte = byte_offset_for_col(line.text, col, map.tab_width);
        let start = line.start + byte;
        let end = (start + 1).min(line.start + line.text.len()).max(start);
        (start, end)
    } else {
        (0, 0)
    }
}

fn underline_width_on_line(
    map: &LineMap<'_>,
    line_no: u32,
    start_off: usize,
    end_off: usize,
    tab_width: usize,
) -> usize {
    let Some(line) = map.lines.get(line_no.saturating_sub(1) as usize) else {
        return 1;
    };
    let line_end = line.start + line.text.len();
    let slice_start = start_off.max(line.start).min(line_end);
    let slice_end = end_off.max(slice_start).min(line_end);
    if slice_end <= slice_start {
        return 1;
    }
    let prefix = slice_start - line.start;
    let start_col = display_width_prefix(line.text, prefix, tab_width);
    let end_col = display_width_prefix(line.text, slice_end - line.start, tab_width);
    end_col.saturating_sub(start_col).max(1)
}

fn expand_tabs(text: &str, tab_width: usize) -> String {
    if tab_width <= 1 || !text.contains('\t') {
        return text.replace('\t', " ");
    }
    let mut out = String::new();
    let mut col = 0usize;
    for ch in text.chars() {
        if ch == '\t' {
            let next = ((col / tab_width) + 1) * tab_width;
            let spaces = next.saturating_sub(col).max(1);
            for _ in 0..spaces {
                out.push(' ');
            }
            col = next;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

fn display_width_prefix(text: &str, byte_limit: usize, tab_width: usize) -> usize {
    let mut col = 0usize;
    let mut seen = 0usize;
    for ch in text.chars() {
        if seen >= byte_limit {
            break;
        }
        if ch == '\t' {
            if tab_width <= 1 {
                col += 1;
            } else {
                col = ((col / tab_width) + 1) * tab_width;
            }
        } else {
            col += 1;
        }
        seen += ch.len_utf8();
    }
    col
}

fn byte_offset_for_col(text: &str, col: usize, tab_width: usize) -> usize {
    let target = col.saturating_sub(1);
    let mut display = 0usize;
    let mut bytes = 0usize;
    for ch in text.chars() {
        if display >= target {
            break;
        }
        if ch == '\t' {
            if tab_width <= 1 {
                display += 1;
            } else {
                display = ((display / tab_width) + 1) * tab_width;
            }
        } else {
            display += 1;
        }
        bytes += ch.len_utf8();
    }
    bytes.min(text.len())
}

fn select_source<'a>(
    d: &Diagnostic,
    default_filename: &'a str,
    sources: &'a [(&'a str, &'a str)],
) -> (&'a str, Option<&'a str>) {
    if sources.is_empty() {
        return (default_filename, None);
    }
    if sources.len() == 1 {
        return (sources[0].0, Some(sources[0].1));
    }

    let manifestish = d.category == "manifest"
        || d.code == "DK-E711"
        || d.code == "DK-E712"
        || d.code == "DK-E702"
        || d.code == "DK-E703"
        || d.code == "DK-E704"
        || d.code == "DK-E705"
        || d.code == "DK-E709"
        || d.code == "DK-E714";

    if manifestish {
        if let Some((path, text)) = sources.iter().find(|(p, _)| is_manifest_path(p)) {
            return (*path, Some(*text));
        }
    }

    let mut best: Option<(&str, &str, u8)> = None;
    for (path, text) in sources {
        let score = source_match_score(d, path, text);
        if score == 0 {
            continue;
        }
        if best.map(|(_, _, s)| score > s).unwrap_or(true) {
            best = Some((*path, *text, score));
        }
    }
    if let Some((path, text, _)) = best {
        return (path, Some(text));
    }
    if let Some((path, text)) = sources
        .iter()
        .find(|(p, _)| p.ends_with(".dk") || p.ends_with(".bck"))
    {
        return (*path, Some(*text));
    }
    (sources[0].0, Some(sources[0].1))
}

fn is_manifest_path(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    lower.ends_with("dekker.toml") || lower.ends_with(".toml")
}

fn source_match_score(d: &Diagnostic, path: &str, text: &str) -> u8 {
    if text.is_empty() {
        return 0;
    }
    let map = LineMap::new(text);
    let start = d.span.start as usize;
    let end = d.span.end as usize;
    if start <= text.len() && end <= text.len() && (d.span.start > 0 || d.span.end > 0) {
        let (line, col_bytes) = map.location(start);
        if line == d.span.line || d.span.line == 0 {
            let display_col = map.display_col(line, col_bytes, 1);
            if d.span.col == 0 || display_col == d.span.col || d.span.col.abs_diff(display_col) <= 1
            {
                return if path.ends_with(".dk") { 5 } else { 3 };
            }
            return 2;
        }
        return 0;
    }
    if d.span.line > 0 && (d.span.line as usize) <= map.lines.len() {
        if is_manifest_path(path) && d.category == "manifest" {
            return 4;
        }
        if path.ends_with(".dk") {
            return 1;
        }
    }
    0
}

pub const AGENT_DIAGNOSTIC_HELP: &[(&str, &str)] = &[
    ("DK-E001", "close the string or block comment before the end of the line or file"),
    ("DK-E010", "reorder top-level items: `[ModulePolicy]`, `namespace`, `using`, types, functions, then `claim`"),
    ("DK-E012", "rename the local or parameter to camelCase"),
    ("DK-E100", "fix the syntax at the caret so the construct matches the Dekker grammar"),
    ("DK-E101", "fix the syntax at the caret so the construct matches the Dekker grammar"),
    ("DK-E102", "fix the syntax at the caret so the construct matches the Dekker grammar"),
    ("DK-E103", "fix the syntax at the caret so the construct matches the Dekker grammar"),
    ("DK-E108", "fix the syntax at the caret so the construct matches the Dekker grammar"),
    ("DK-E131", "wrap the body in `{ ... }`"),
    ("DK-E140", "fix the syntax at the caret so the construct matches the Dekker grammar"),
    ("DK-E145", "add parentheses around the mixed operators"),
    ("DK-E211", "rename or remove the duplicate declaration"),
    ("DK-E213", "declare the `columns` schema or import the module that defines it"),
    ("DK-E220", "declare or import the `interface` named in the `implement` block"),
    ("DK-E301", "use a declared type, or import the module that defines it"),
    ("DK-E302", "declare the name before use, or check the spelling"),
    ("DK-E303", "make the value type match the expected type, or unwrap `T?` / `T ! E` first"),
    ("DK-E304", "pass the number of arguments declared by the function"),
    ("DK-E305", "return a value of the function's declared type on every path"),
    ("DK-E306", "remove the write, or take the region without `in`"),
    ("DK-E307", "implement every interface method with the declared signature"),
    ("DK-E308", "use a field, column, or method that exists on the receiver"),
    ("DK-E309", "move `break` or `continue` inside a loop"),
    ("DK-E311", "keep `Span<T>` / `ReadOnlySpan<T>` strictly within the lexical scope of its backing owner (do not return, store in structs/columns/consts, assign to outer scopes, or use after owner invalidation)"),
    ("DK-E312", "match physical unit dimensions or declare the unit"),
    ("DK-E313", "mark the declaration `pub` to access it across modules, or qualify ambiguous imports as `Mod.Symbol`"),
    ("DK-E314", "annotate `wire struct` with `[Endian(Big|Little)]`, eliminate implicit padding (or add `[Packed]`), and use only pointer-free fixed-width fields"),
    ("DK-E315", "do not use an affine `OwnedId<R>`, `OwnedRegion`, or `[PageFlip]` slab after it has been moved or released"),
    ("DK-E316", "consume every affine `OwnedId<R>` via `r.Release(move id)` / `move` and every `OwnedRegion` via `Drop()` / `move` / `using var` before scope exit"),
    ("DK-E317", "follow the declared `protocol` state transitions, avoid using moved `OwnedId` handles, and transition every handle to a terminal state before scope exit"),
    ("DK-E318", "validate the handle with `TryGet(id, out var e)` or `with (var e = r.Get(id))` in an `S-`-free scope, or mark the region `[Monotonic]`, before indexing `r[id].Col`"),
    ("DK-E319", "do not let `[Frame]` handles escape across `FlipFrame()`, store them in structs or non-frame columns, or combine `[Frame]` with `Destroy`/`[Monotonic]`"),
    ("DK-E320", "add the missing `case` arms or an explicit `default`"),
    ("DK-E321", "respect declared `phase` ordering, do not write after `Freeze`/`AdvancePhase`, and do not access a region after `Reclaim`"),
    ("DK-E322", "use valid `[PackedBits(1..64)]`, `[Compressed]` integer columns, `[FuseBits]` groups summing to <= 64 bits, and compatible layout attributes"),
    ("DK-E323", "migrate only `[Persistent]` regions and cover every source and target physical column exactly once with type-compatible clauses"),
    ("DK-E324", "resolve conflicting silicon/storage/isolation attributes (`[HardenedGuard]` vs `Deterministic`, pointer-free `[Persistent]`/`[SharedMem]`/`[SharedCap]`, `[Capability(Fs)]`, or `[Tcm]` on `[Static]`)"),
    ("DK-E325", "use valid `[Diff]` float columns/functions, shape-consistent `einsum(...)` contractions, `[Replicated]` `lattice(...)` columns, and valid multi-region `query |>` stages"),
    ("DK-E326", "keep `requires`/`ensures`/`invariant` boolean and pure, `decreases` integer-valued, restrict `result`/`old(...)`/`ok` to `ensures`, and obey `ghost` non-interference"),
    ("DK-E328", "handles (`Id<R>`, `ProvenId<R>`, `OwnedId<R>`) are unforgeable and cannot be forged from or coerced to integers or used in arithmetic"),
    ("DK-E501", "split conflicting writes onto disjoint columns, or run the steps sequentially"),
    ("DK-E502", "pass distinct region variables when any parameter is mutable, or mark all aliased parameters `in`"),
    ("DK-E503", "ensure no handles or cursors to the region survive `Compact()`, avoid calling `Compact()` inside `foreach`/`parallel`, and pass every dependent region holding `Id<R>` columns uniquely by `ref`"),
    ("DK-E504", "keep inferred column effects within declared `reads`/`writes`/`mutates_layout` and `interface` contracts, use `reduce(...)` only on `parallel foreach` with matching accumulator updates, and size `Channel<OwnedId<R>, Cap>` to a power of two >= 2"),
    ("DK-E701", "remove the forbidden capability, or relax `[ModulePolicy]`"),
    ("DK-E706", "add `[Capability(Fs)]` to the function, and allow `Fs` in `[ModulePolicy]`"),
    ("DK-E707", "remove `[Resizable]` or set `NoDynamicGrowth = false` in `[ModulePolicy]` / `dekker.toml` (and do not combine `[Resizable]` with `[Static]`)"),
    ("DK-E711", "use a known `dekker.toml` section and `key = value` entries"),
    ("DK-E712", "remove `[build-dependencies]` and any build script from `dekker.toml`"),
    ("DK-T001", "allocate in a typed `region` or `Arena.Scratch`, never on a global heap"),
    ("DK-T002", "reclaim with `region.Destroy(id)` or lexical `Arena` / `using var` scope exit"),
    ("DK-T003", "replace `class` with `region`, `struct`, `columns`/`include`, or `interface`/`implement`"),
    ("DK-T004", "replace the null literal with `none` and type the value as `T?`"),
    ("DK-T005", "return `T ! E`, propagate with `?`, and match with `is ok` / `is err`"),
    ("DK-T006", "replace `unsafe` with an explicit `[Capability(Ffi|Mmio|Asm)]` gated by `[ModulePolicy]`"),
    ("DK-T007", "replace `dyn` with a static `where T : Interface` bound or a `variant region`"),
    ("DK-T008", "replace the preprocessor directive with `using`, `const`, or `comptime if`"),
    ("DK-T009", "replace `trait` with `interface Name { ... }`"),
    ("DK-T010", "replace `impl` with `implement Name for Target { ... }`"),
    ("DK-W801", "hoist scalar branches out of hot `foreach` loops or use branchless/predicated arithmetic for SIMD vectorization"),
    ("DK-W802", "remove cross-slot lookups or split phases so consecutive pipeline waves can fuse via `F2`"),
    ("DK-W803", "keep `[PackedBits]` / `[Compressed]` / `[Tmr]` columns out of inner SIMD loops or stage them into flat columns"),
    ("DK-W804", "prefer `DirectForeignKey` (`o.Fk == rhs`) or indexed lookups over `NestedLiveScan` joins in `query |>`"),
    ("DK-E150", "use `:=` to bind, `<-` to assign, and `==` to compare; bare `=` is forbidden in Clean C-Brace (`.bck`) syntax"),
    ("DK-E151", "omit semicolons `;` in Clean C-Brace (`.bck`) syntax; statements are newline-terminated"),
    ("DK-E152", "use square brackets `T[Arg]` instead of angle brackets `T<Arg>` in Clean C-Brace (`.bck`) syntax"),
    ("DK-E153", "split chained comparisons such as `a < b < c` into `(a < b) and (b < c)`"),
    ("DK-E154", "use postfix type syntax (`let x : T := ...`, `fn f(x : T) -> R`) in Clean C-Brace (`.bck`) syntax"),
    ("DK-E155", "every `must <cond>` guard requires an `else fail ...`, `else return ...`, or `else { ... }` diverging branch"),
    ("DK-E156", "use a recognized attribute (`@profile`, `@hot`, `@isr`, `@max_scratch`, `@since`, `@tail`)"),
    ("DK-E157", "rename the local binding to avoid shadowing an outer local or parameter in the same function"),
    ("DK-E329", "break recursive direct value cycles in `schema` declarations using a `topology` pool and `Link[T @G]?`"),
    ("DK-E330", "match generational `Link[T @G]` and `topology[T] @G` brand parameters `@G` on the same pool instance"),
    ("DK-E331", "check liveness with `pool.get(link)` or guard before `link ~> field` dereference"),
    ("DK-E332", "declare every symbol listed in `module ... exports [...]` inside the module"),
    ("DK-E333", "project cross-module schema fields through an exported `schema View := Base pick [...]` lens"),
    ("DK-E334", "replace the typed synthesis hole `??` with a concrete expression of the expected type"),
    ("DK-E335", "handle or propagate (`?`, `?>`, `match`) every `T ! E` fallible result"),
    ("DK-E336", "bind or explicitly discard non-unit expression values"),
    ("DK-E337", "ensure `fail`, `?`, and `?>` error types match the enclosing function's `! E` error type"),
    ("DK-E338", "use only features permitted by the active `@profile(...)` execution profile"),
    ("DK-E339", "forbid growable allocation inside `@isr(...)` interrupt handlers; use fixed caller-provided slabs"),
    ("DK-E340", "keep `@isr` call-tree stack usage within the declared `@max_stack` byte budget"),
    ("DK-E341", "keep scoped scratch usage within the declared `@max_scratch` byte budget"),
    ("DK-E708", "declare every required capability in the enclosing function's `using [...]` clause"),
    ("DK-E715", "pass attenuated capability handles (such as `ReadFile` or `WriteDir`) instead of ambient `Fs`/`Net`/`Clock`"),
    ("DK-E920", "never branch on `secret` data; use constant-time selection or `secret_eq`"),
    ("DK-E921", "never index memory or arrays with `secret` data; scan linearly in constant time"),
    ("DK-E922", "never implicitly convert or leak `secret` data to a public sink without explicit declassification"),
];

/// Complete mapping between Dekker `DK-E*` codes and Binchkn Freeze 0.1 `E_*` diagnostic aliases.
pub const BCK_DIAG_ALIASES: &[(&str, &str)] = &[
    ("DK-E100", "E_PARSE"),
    ("DK-E145", "E_MIXED_BOOL"),
    ("DK-E150", "E_BARE_EQ"),
    ("DK-E151", "E_SEMICOLON"),
    ("DK-E152", "E_ANGLE_GENERIC"),
    ("DK-E153", "E_CHAINED_CMP"),
    ("DK-E154", "E_PREFIX_TYPE"),
    ("DK-E155", "E_MUST_ELSE"),
    ("DK-E156", "E_UNKNOWN_ATTR"),
    ("DK-E157", "E_SHADOW"),
    ("DK-E231", "E_IMPORT_CYCLE"),
    ("DK-E302", "E_NAME"),
    ("DK-E303", "E_TYPE"),
    ("DK-E306", "E_IMMUTABLE"),
    ("DK-E311", "E_REF_ESCAPE"),
    ("DK-E312", "E_UNIT_MISMATCH"),
    ("DK-E313", "E_PRIVATE"),
    ("DK-E315", "E_USE_AFTER_MOVE"),
    ("DK-E317", "E_TYPESTATE"),
    ("DK-E320", "E_NONEXHAUSTIVE"),
    ("DK-E328", "E_LINK_FORGE"),
    ("DK-E329", "E_CYCLE_SCHEMA"),
    ("DK-E330", "E_BRAND"),
    ("DK-E331", "E_STALE_LINK"),
    ("DK-E332", "E_EXPORT_MISSING"),
    ("DK-E333", "E_OPAQUE_FIELD"),
    ("DK-E334", "E_HOLE"),
    ("DK-E335", "E_UNUSED_RESULT"),
    ("DK-E336", "E_UNUSED_VALUE"),
    ("DK-E337", "E_ERROR_MISMATCH"),
    ("DK-E338", "E_PROFILE"),
    ("DK-E339", "E_ISR_ALLOC"),
    ("DK-E340", "E_ISR_STACK"),
    ("DK-E341", "E_SCRATCH_BUDGET"),
    ("DK-E502", "E_MUT_ALIAS"),
    ("DK-E708", "E_MISSING_CAP"),
    ("DK-E715", "E_AMBIENT_IO"),
    ("DK-E920", "E_SECRET_BRANCH"),
    ("DK-E921", "E_SECRET_INDEX"),
    ("DK-E922", "E_SECRET_LEAK"),
];

pub fn bck_alias_for_code(code: &str) -> Option<&'static str> {
    BCK_DIAG_ALIASES
        .iter()
        .find_map(|(dk, bck)| (*dk == code).then_some(*bck))
}

pub fn dk_code_for_bck_alias(alias: &str) -> Option<&'static str> {
    BCK_DIAG_ALIASES
        .iter()
        .find_map(|(dk, bck)| (*bck == alias).then_some(*dk))
}

impl DiagnosticBag {
    /// Compact token-minimal JSONL diagnostics for coding agents (`--agent-diag`),
    /// emitting both Dekker `code` (`DK-E*`) and Binchkn `bck_code` (`E_*`) when applicable.
    pub fn to_agent_diag(&self, filename: &str) -> String {
        let mut out = String::new();
        for d in &self.items {
            let sev = match d.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            };
            let bck = bck_alias_for_code(&d.code);
            let _ = write!(
                out,
                "{{\"sev\":\"{}\",\"code\":\"{}\"",
                sev,
                json_escape(&d.code)
            );
            if let Some(alias) = bck {
                let _ = write!(out, ",\"bck_code\":\"{}\"", json_escape(alias));
            }
            let _ = writeln!(
                out,
                ",\"file\":\"{}\",\"line\":{},\"col\":{},\"msg\":\"{}\"}}",
                json_escape(filename),
                d.span.line,
                d.span.col,
                json_escape(&d.message),
            );
        }
        out
    }
}

pub fn agent_diagnostic_help(code: &str) -> Option<&'static str> {
    AGENT_DIAGNOSTIC_HELP
        .iter()
        .find_map(|(known_code, help)| (*known_code == code).then_some(*help))
}

fn default_help(code: &str) -> Option<&'static str> {
    agent_diagnostic_help(code)
}

fn refine_span_for_message(source: &str, d: &Diagnostic) -> Span {
    if d.code != "DK-E012" {
        return d.span;
    }
    let Some(name) = extract_backtick_ident(&d.message) else {
        return d.span;
    };
    let map = LineMap::new(source);
    let line_no = if d.span.line > 0 {
        d.span.line
    } else {
        map.location(d.span.start as usize).0
    };
    let Some(line) = map.lines.get(line_no.saturating_sub(1) as usize) else {
        return d.span;
    };
    if let Some(idx) = line.text.find(&name) {
        let start = (line.start + idx) as u32;
        let end = start + name.len() as u32;
        let col = map.display_col(line_no, idx, map.tab_width);
        return Span::new(start, end, line_no, col);
    }
    d.span
}

fn default_repairs(d: &Diagnostic, snippet: Option<&str>, line: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    match d.code.as_str() {
        "DK-E012" => {
            if let Some(rename) = extract_rename_target(&d.message) {
                out.push(rename);
            } else if let Some(name) = extract_backtick_ident(&d.message) {
                out.push(suggest_camel_case(&name));
            }
        }
        "DK-E131" => {
            if let Some(stmt) = snippet {
                let trimmed = stmt.trim().trim_end_matches(';');
                if !trimmed.is_empty() && !trimmed.starts_with('{') {
                    out.push(format!("{{ {}; }}", trimmed));
                } else {
                    out.push("{ ... }".to_string());
                }
            } else {
                out.push("{ ... }".to_string());
            }
        }
        "DK-E145" => {
            out.push(repair_mixed_precedence(line.or(snippet)));
        }
        "DK-E301" => {
            if let Some(name) = extract_backtick_ident(&d.message) {
                out.push(format!("use a declared type instead of `{}`", name));
            } else {
                out.push("replace the unknown type with a declared type such as `u64`".to_string());
            }
        }
        "DK-E302" => {
            if let Some(name) = extract_backtick_ident(&d.message) {
                out.push(format!("declare `{}` before this use", name));
            } else {
                out.push("declare the missing name before use".to_string());
            }
        }
        "DK-E303" => {
            out.push(repair_for_type_mismatch(&d.message));
        }
        "DK-E304" => {
            if let Some(name) = extract_backtick_ident(&d.message) {
                out.push(format!("call `{}` with the declared argument list", name));
            } else {
                out.push("pass every declared argument, in order".to_string());
            }
        }
        "DK-E305" => {
            if let Some(name) = extract_backtick_ident(&d.message) {
                out.push(format!("add `return <value>;` on every path of `{}`", name));
            } else {
                out.push("add `return <value>;` on every path".to_string());
            }
        }
        "DK-E306" => {
            out.push("remove the write, or declare the region parameter without `in`".to_string());
        }
        "DK-E307" => {
            if let Some(method) = extract_backtick_ident(&d.message) {
                out.push(format!("add or correct method `{}` to match the interface", method));
            } else {
                out.push("implement every interface method with the declared signature".to_string());
            }
        }
        "DK-E308" => {
            if let Some(name) = extract_last_backtick_ident(&d.message) {
                out.push(format!("replace `{}` with a field, column, or method that exists", name));
            } else {
                out.push("use a field, column, or method that exists on the receiver".to_string());
            }
        }
        "DK-E309" => {
            out.push("move `break;` or `continue;` inside `while` / `for` / `foreach`".to_string());
        }
        "DK-E311" => {
            out.push("consume `Span<T>` / `ReadOnlySpan<T>` inside the owner's lexical scope instead of returning, storing, or escaping it".to_string());
        }
        "DK-E312" => {
            out.push("declare the physical unit (`unit m;`) or combine compatible unit dimensions".to_string());
        }
        "DK-E313" => {
            out.push("add `pub` to the declaration in its defining module, or qualify ambiguous symbols as `Mod.Symbol`".to_string());
        }
        "DK-E314" => {
            out.push("add `[Endian(Big)]` or `[Endian(Little)]`, add `[Packed]` or align fields with zero padding, and use only fixed-width pointer-free fields".to_string());
        }
        "DK-E315" => {
            out.push("remove the use after `move` / `Release` / `PageFlip`, or re-acquire a fresh affine handle/region".to_string());
        }
        "DK-E316" => {
            out.push("call `r.Release(move id)` / `island.Drop()`, transfer ownership via `move`, or bind `OwnedRegion` with `using var`".to_string());
        }
        "DK-E318" => {
            out.push("validate with `with (var e = r.Get(id)) { ... }` or `r.Get(id)?.Col ?? fallback`, or remove `Destroy` from this scope".to_string());
        }
        "DK-E319" => {
            out.push("consume `[Frame]` handles before calling `FlipFrame()`, and do not store them in structs, non-frame columns, or return values".to_string());
        }
        "DK-E320" => {
            if let Some(repair) = repair_for_exhaustiveness(&d.message) {
                out.push(repair);
            } else {
                out.push("default: { }".to_string());
            }
        }
        "DK-E321" => {
            out.push("complete all mutations before `Freeze()`/`AdvancePhase()`, ensure cross-phase foreign keys target an equal-or-later phase, and stop using the region after `Reclaim()`".to_string());
        }
        "DK-E322" => {
            out.push("adjust `[PackedBits(W)]`, `[Compressed]`, `[AoSoA(16)]`, or `[FuseBits(Group)]` so bit widths are 1..64, group totals <= 64, and incompatible column attributes are not combined".to_string());
        }
        "DK-E323" => {
            out.push("ensure both regions are `[Persistent]` and add matching `keep`/`rename`/`drop`/`add`/`transform` clauses covering every physical column".to_string());
        }
        "DK-E324" => {
            out.push("remove the conflicting silicon/storage attribute, remove pointer/`str` columns from persistent/shared regions, or add `[Capability(Fs)]`".to_string());
        }
        "DK-E325" => {
            out.push("annotate CRDT regions with `[Replicated]`, apply `[Diff]` only to physical `f32`/`f64` columns and differentiable functions, and match `[Shape(...)]`/`einsum` ranks and dimensions".to_string());
        }
        "DK-E328" => {
            out.push("obtain handles from region `Spawn()`/`TrySpawn()`/`AcquireOwned()`, or use `Id<R>?` with `none` instead of integer literals or arithmetic".to_string());
        }
        "DK-E501" => {
            out.push("run the conflicting steps sequentially in a `pipeline`".to_string());
        }
        "DK-E502" => {
            out.push("pass distinct region variables, or mark both aliased parameters `in`".to_string());
        }
        "DK-E503" => {
            out.push("finish using all `Id<R>`/`Cursor<R>` handles before calling `r.Compact(ref dep, ...)` and pass every dependent region holding `Id<R>` columns uniquely by `ref`".to_string());
        }
        "DK-E504" => {
            out.push("align `reads`/`writes`/`mutates_layout` clauses with inferred column effects, place `reduce(acc : op)` on `parallel foreach`, and use a power-of-two `Channel` capacity >= 2".to_string());
        }
        "DK-E706" => {
            if let Some(fname) = extract_function_name(&d.message) {
                out.push(format!("[Capability(Fs)] on `{}`", fname));
            } else {
                out.push("[Capability(Fs)]".to_string());
            }
        }
        "DK-E707" => {
            out.push("remove `[Resizable]` for fixed-capacity regions, or allow dynamic growth (`NoDynamicGrowth = false`)".to_string());
        }
        "DK-T001" => out.push(
            "Declare a typed `region` slab or lexical `using var scratch = Arena.Scratch(bytes);`."
                .to_string(),
        ),
        "DK-T002" => {
            out.push("Replace `free(...)` with `region.Destroy(id)` or lexical `Arena` scoping.".to_string())
        }
        "DK-T003" => out.push(
            "Use `columns` + `include` + `where P : has Schema`, static `interface`, or `variant region`."
                .to_string(),
        ),
        "DK-T004" => out.push("Use `T?` with `none`, `??`, or `if (opt is some var x)`.".to_string()),
        "DK-T005" => {
            out.push("Return `T ! Err`, propagate with `?`, and return `ok` or `err Err.Kind`.".to_string())
        }
        "DK-T006" => out.push(
            "Use `[Capability(Mmio)]`, `[Capability(Asm)]`, `[Capability(Ffi)]`, or `[Capability(Ring0)]`."
                .to_string(),
        ),
        "DK-T007" => {
            out.push("Use static generic bounds `where T : Interface` or cache-dense `variant region`.".to_string())
        }
        "DK-T008" => {
            out.push("Use `using Qual.Name;`, `const`, or `comptime if (...)` instead.".to_string())
        }
        "DK-T009" => out.push("Replace `trait Name { ... }` with `interface Name { ... }`.".to_string()),
        "DK-T010" => out.push(
            "Replace `impl Interface for Type { ... }` with `implement Interface for Type { ... }`."
                .to_string(),
        ),
        _ => {}
    }
    out
}

fn repair_mixed_precedence(text: Option<&str>) -> String {
    let Some(raw) = text else {
        return "(a && b) || c".to_string();
    };
    let mut expr = raw.trim().trim_end_matches(';').trim().to_string();
    if let Some(rest) = expr.strip_prefix("return ") {
        expr = rest.trim().to_string();
    }
    if let Some(rest) = expr.strip_prefix("if (") {
        if let Some(inner) = rest.strip_suffix(')') {
            expr = inner.trim().to_string();
        } else if let Some(inner) = rest.split(')').next() {
            expr = inner.trim().to_string();
        }
    }
    if expr.contains("&&") && expr.contains("||") && !expr.contains('(') {
        let rebuilt = expr
            .split("||")
            .map(str::trim)
            .map(|part| {
                if part.contains("&&") {
                    format!("({part})")
                } else {
                    part.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" || ");
        return rebuilt;
    }
    if expr.is_empty() || matches!(expr.as_str(), "||" | "&&" | "&" | "|" | "^") {
        return "(a && b) || c".to_string();
    }
    if expr.starts_with('(') && expr.ends_with(')') {
        expr
    } else {
        format!("({expr})")
    }
}

fn repair_for_type_mismatch(message: &str) -> String {
    if message.contains("cannot initialize") {
        if let (Some(expected), Some(_found)) = (
            extract_nth_backtick(message, 0),
            extract_nth_backtick(message, 1),
        ) {
            // Messages may be `cannot initialize `x` of type `u64` ...` or the shorter form.
            let ty = if looks_like_type(&expected) {
                expected
            } else {
                extract_nth_backtick(message, 1).unwrap_or(expected)
            };
            return format!("{} value = {};", ty, default_literal(&ty));
        }
        return "change the initializer to a value of the declared type".to_string();
    }
    if let Some(expected) = message
        .split("expects `")
        .nth(1)
        .and_then(|s| s.split('`').next())
    {
        return default_literal(expected).to_string();
    }
    "change the value so its type matches the expected type".to_string()
}

fn repair_for_exhaustiveness(message: &str) -> Option<String> {
    let enum_name = message
        .split("switch` over `")
        .nth(1)
        .and_then(|s| s.split('`').next())?;
    let missing = message.split("missing case(s): ").nth(1)?;
    let first = missing.split(',').next()?.trim();
    if first.is_empty() {
        return Some("default: { }".to_string());
    }
    Some(format!("case {}.{}: {{ }}", enum_name, first))
}

/// Canonical list of built-in Classic `.dk` scalar, text, arena, and region-handle type names.
pub const BUILTIN_TYPE_NAMES: &[&str] = &[
    "void",
    "bool",
    "u8",
    "byte",
    "u16",
    "u32",
    "u64",
    "i8",
    "i16",
    "i32",
    "i64",
    "f32",
    "f64",
    "str",
    "Text",
    "Arena",
    "TextId",
    "Id",
    "OwnedId",
    "ProvenId",
    "OwnedRegion",
    "Span",
    "ReadOnlySpan",
    "SliceRange",
    "ChunkPool",
    "ChunkRange",
    "SliceBuilder",
];

/// Additional Clean C-Brace (`.bck`) Freeze 0.2 prelude scalar, handle, and capability type names.
///
/// Kept separate from [`BUILTIN_TYPE_NAMES`] so Classic `.dk` continues to reject `.bck`-only
/// prelude identifiers (such as `ReadFile` or `usize`) with `DK-E301` and allows user-defined
/// `.dk` types named `Slice` or `Lines` across modules.
pub const BCK_BUILTIN_TYPE_NAMES: &[&str] = &[
    "usize",
    "isize",
    "unit",
    "Link",
    "Columnar",
    "SealedPool",
    "Slice",
    "Mmio",
    "SpscRing",
    "ReadFile",
    "WriteDir",
    "Lines",
    "IoErr",
    "Option",
    "topology",
];

/// Returns `true` if `name` is a built-in Classic `.dk` scalar, text, arena, or handle type name.
pub fn is_builtin_type_name(name: &str) -> bool {
    BUILTIN_TYPE_NAMES.contains(&name)
}

/// Returns `true` if `name` is a built-in type in Clean C-Brace (`.bck`) syntax
/// (including both shared Dekker primitives and `.bck`-specific Freeze 0.2 prelude types).
pub fn is_bck_builtin_type_name(name: &str) -> bool {
    is_builtin_type_name(name) || BCK_BUILTIN_TYPE_NAMES.contains(&name)
}

fn looks_like_type(name: &str) -> bool {
    is_builtin_type_name(name)
        || name.ends_with('?')
        || name.contains(" ! ")
        || (name.ends_with('>')
            && name
                .split_once('<')
                .is_some_and(|(base, _)| is_builtin_type_name(base)))
}

fn default_literal(ty: &str) -> &'static str {
    match ty {
        "bool" => "false",
        "str" => "\"\"",
        "f32" | "f64" => "0.0",
        t if t.ends_with('?') => "none",
        _ => "0",
    }
}

fn extract_rename_target(message: &str) -> Option<String> {
    message
        .split("rename to `")
        .nth(1)
        .and_then(|s| s.split('`').next())
        .map(ToString::to_string)
}

fn extract_backtick_ident(message: &str) -> Option<String> {
    extract_nth_backtick(message, 0)
}

fn extract_last_backtick_ident(message: &str) -> Option<String> {
    let mut last = None;
    let mut rest = message;
    while let Some(start) = rest.find('`') {
        rest = &rest[start + 1..];
        if let Some(end) = rest.find('`') {
            last = Some(rest[..end].to_string());
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    last
}

fn extract_nth_backtick(message: &str, n: usize) -> Option<String> {
    let mut rest = message;
    let mut idx = 0usize;
    while let Some(start) = rest.find('`') {
        rest = &rest[start + 1..];
        if let Some(end) = rest.find('`') {
            if idx == n {
                return Some(rest[..end].to_string());
            }
            idx += 1;
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    None
}

fn extract_function_name(message: &str) -> Option<String> {
    message
        .split("on function `")
        .nth(1)
        .and_then(|s| s.split('`').next())
        .map(ToString::to_string)
}

fn suggest_camel_case(name: &str) -> String {
    let mut out = String::new();
    let mut cap_next = false;
    for (i, ch) in name.chars().enumerate() {
        if ch == '_' {
            cap_next = true;
            continue;
        }
        if i == 0 {
            out.extend(ch.to_lowercase());
        } else if cap_next {
            out.extend(ch.to_uppercase());
            cap_next = false;
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        "_".to_string()
    } else {
        out
    }
}

/// Escapes a Rust `&str` for safe embedding inside a JSON string literal.
pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bag_with(diag: Diagnostic) -> DiagnosticBag {
        let mut bag = DiagnosticBag::new();
        bag.push(diag);
        bag
    }

    fn error_diag(code: &str, message: &str, span: Span) -> Diagnostic {
        Diagnostic {
            code: code.to_string(),
            severity: Severity::Error,
            category: "type".to_string(),
            message: message.to_string(),
            span,
            hint: None,
            repair_options: Vec::new(),
            ebnf_hint: None,
        }
    }

    #[test]
    fn caret_rendering_underlines_actual_span() {
        let source = "    u64 x = \"hello\";\n";
        let start = source.find("\"hello\"").unwrap() as u32;
        let end = start + "\"hello\"".len() as u32;
        let diag = error_diag(
            "DK-E303",
            "cannot initialize `x` of type `u64` with value of type `str`",
            Span::new(start, end, 1, 13),
        );
        let rendered = bag_with(diag).to_human_with_source("ledger.dk", Some(source));
        assert!(rendered.contains("error[DK-E303]:"), "{rendered}");
        assert!(rendered.contains("--> ledger.dk:1:13"), "{rendered}");
        assert!(rendered.contains("u64 x = \"hello\";"), "{rendered}");
        assert!(rendered.contains("^^^^^^^"), "{rendered}");
        assert!(
            !rendered.contains("^^^^^^^^^^"),
            "caret must match the source span, not a guessed longer token: {rendered}"
        );
    }

    #[test]
    fn help_fallback_fills_empty_hint() {
        let diag = error_diag(
            "DK-E012",
            "parameter `BadParam` must use canonical `camelCase` (rename to `badParam`)",
            Span::new(0, 0, 1, 1),
        );
        let rendered = bag_with(diag).to_human("naming.dk");
        assert!(
            rendered.contains("= help: rename the local or parameter to camelCase"),
            "{rendered}"
        );
        assert!(rendered.contains("= repair: badParam"), "{rendered}");
    }

    #[test]
    fn repair_lines_are_printed() {
        let mut diag = error_diag(
            "DK-E303",
            "cannot initialize `x` of type `u64` with value of type `str`",
            Span::new(0, 0, 12, 14),
        );
        diag.hint = Some("change the initializer to a `u64`, or change the declared type".into());
        diag.repair_options = vec!["u64 x = 0;".into()];
        let rendered = bag_with(diag).to_human("ledger.dk");
        assert!(
            rendered
                .contains("= help: change the initializer to a `u64`, or change the declared type"),
            "{rendered}"
        );
        assert!(rendered.contains("= repair: u64 x = 0;"), "{rendered}");
    }

    #[test]
    fn missing_source_still_prints_code_message_span() {
        let diag = error_diag(
            "DK-E302",
            "unknown name `undeclaredName`",
            Span::new(10, 24, 4, 12),
        );
        let rendered = bag_with(diag).to_human_with_source("missing.dk", None);
        assert!(
            rendered.contains("error[DK-E302]: unknown name `undeclaredName`"),
            "{rendered}"
        );
        assert!(rendered.contains("--> missing.dk:4:12"), "{rendered}");
        assert!(rendered.contains("= help:"), "{rendered}");
        assert!(!rendered.contains(" | "), "{rendered}");
    }

    #[test]
    fn multi_line_span_shows_first_and_last_with_ellipsis() {
        let source = "\
fn Demo() {
    if (ready) {
        stepOne();
        stepTwo();
        stepThree();
        stepFour();
    }
}
";
        let start = source.find("if (ready)").unwrap() as u32;
        let end = source.find("    }\n}").unwrap() as u32 + "    }".len() as u32;
        let start_line = source[..start as usize]
            .bytes()
            .filter(|b| *b == b'\n')
            .count() as u32
            + 1;
        let diag = error_diag(
            "DK-E131",
            "control-flow `if` body requires explicit `{ ... }` braces (One Canonical Form)",
            Span::new(start, end, start_line, 5),
        );
        let rendered = bag_with(diag).to_human_with_source("multi.dk", Some(source));
        assert!(rendered.contains("if (ready) {"), "{rendered}");
        assert!(rendered.contains("..."), "{rendered}");
        assert!(rendered.contains('}'), "{rendered}");
        assert!(rendered.contains('^'), "{rendered}");
        assert!(
            rendered.contains("= help: wrap the body in `{ ... }`"),
            "{rendered}"
        );
    }

    #[test]
    fn mixed_precedence_repair_parenthesizes_the_expression() {
        let source = "    return a && b || c;\n";
        let start = source.find("||").unwrap() as u32;
        let diag = error_diag(
            "DK-E145",
            "explicit parentheses `(...)` are required when mixing bitwise/arithmetic/comparison operators or `&&`/`||` (BODMAS + partial precedence)",
            Span::new(start, start + 2, 1, 19),
        );
        let rendered = bag_with(diag).to_human_with_source("prec.dk", Some(source));
        assert!(rendered.contains("= repair: (a && b) || c"), "{rendered}");
    }

    #[test]
    fn json_shape_stays_stable_when_human_fills_help() {
        let diag = error_diag("DK-E303", "type mismatch", Span::new(0, 0, 1, 1));
        let bag = bag_with(diag);
        let json = bag.to_json("ledger.dk");
        assert!(json.contains("\"hint\": null"), "{json}");
        assert!(json.contains("\"repair_options\": []"), "{json}");
        let human = bag.to_human("ledger.dk");
        assert!(human.contains("= help:"), "{human}");
    }

    #[test]
    fn builtin_type_table_covers_scalars_and_handles() {
        for ty in [
            "void",
            "bool",
            "u8",
            "byte",
            "u64",
            "i64",
            "f64",
            "str",
            "Text",
            "Arena",
            "TextId",
            "Id",
            "OwnedId",
            "SliceRange",
        ] {
            assert!(is_builtin_type_name(ty), "expected builtin type `{ty}`");
            assert!(looks_like_type(ty), "expected looks_like_type(`{ty}`)");
        }
        assert!(looks_like_type("Id<Users>"));
        assert!(looks_like_type("OwnedId<Users>"));
        assert!(looks_like_type("SliceRange<Users>"));
        assert!(looks_like_type("u64?"));
        assert!(looks_like_type("u64 ! Err"));
        assert!(!is_builtin_type_name("Users"));
        assert!(!is_builtin_type_name("ReadFile"));
        assert!(!is_builtin_type_name("Slice"));
        assert!(!is_builtin_type_name("usize"));
        assert!(is_bck_builtin_type_name("ReadFile"));
        assert!(is_bck_builtin_type_name("Slice"));
        assert!(is_bck_builtin_type_name("usize"));
        assert!(is_bck_builtin_type_name("u64"));
        assert!(!is_bck_builtin_type_name("Users"));
        assert!(!looks_like_type("count"));
    }
}
