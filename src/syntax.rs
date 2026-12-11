use std::{collections::HashMap, ops::Range};
use syntect::{
    easy::ScopeRangeIterator,
    parsing::{Scope, ScopeStack, ScopeStackOp},
};

#[derive(Clone)]
pub struct SyntaxToken {
    pub range: Range<usize>,
    pub name: &'static str,
}

// Keep token ranges independent of the palette so changing themes only repaints visible rows.
#[derive(Default)]
pub struct Tokenizer {
    scopes: ScopeStack,
    names: HashMap<Scope, Option<&'static str>>,
}

impl Tokenizer {
    pub fn line(&mut self, line: &str, ops: &[(usize, ScopeStackOp)]) -> Vec<SyntaxToken> {
        let mut tokens: Vec<SyntaxToken> = Vec::new();
        for (range, op) in ScopeRangeIterator::new(ops, line) {
            let _ = self.scopes.apply(op);
            if range.is_empty() {
                continue;
            }
            let name = self
                .scopes
                .as_slice()
                .iter()
                .rev()
                .find_map(|s| *self.names.entry(*s).or_insert_with(|| highlight_name(*s)));
            if let Some(name) = name {
                if let Some(last) = tokens.last_mut()
                    && last.range.end == range.start
                    && last.name == name
                {
                    last.range.end = range.end;
                } else {
                    tokens.push(SyntaxToken { range, name });
                }
            }
        }
        tokens
    }
}

// Translate TextMate scopes to the highlight names used by GPUI Kit themes.
fn highlight_name(scope: Scope) -> Option<&'static str> {
    let path = scope.build_string();
    let mut parts = path.split('.');
    let (a, b, c) = (
        parts.next()?,
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
    );
    Some(match (a, b, c) {
        ("punctuation", "definition", "string" | "comment") => return None,
        ("comment", _, _) => "comment",
        ("constant", "numeric", _) | ("storage", "type", "numeric") => "number",
        ("constant", "character", "escape") => "string.escape",
        ("constant", "language", "boolean") => "boolean",
        ("constant", _, _) | ("support", "constant", _) => "constant",
        ("string", "regexp", _) => "string.regex",
        ("string", _, _) => "string",
        ("keyword", "operator", _) => "operator",
        ("keyword" | "storage", _, _) => "keyword",
        ("entity", "name", "function") | ("support" | "variable", "function", _) => "function",
        ("entity", "name", "class" | "type" | "struct" | "enum")
        | ("support", "type" | "class", _) => "type",
        ("entity", "name", "tag") => "tag",
        ("entity", "other", "attribute-name") => "attribute",
        ("variable", _, _) => "variable",
        ("punctuation", _, _) => "punctuation",
        _ => return None,
    })
}
