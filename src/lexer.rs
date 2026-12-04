#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexInterpPart {
    Text(String),
    Expr(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokKind {
    Ident(String),
    Int(i128),
    Float(String),
    Str(String),
    RawStr(String, usize),
    InterpStr(Vec<LexInterpPart>),
    Import,
    Module,
    Struct,
    Enum,
    Trait,
    Impl,
    Linear,
    Priv,
    Fn,
    Test,
    Fuzz,
    With,
    Assert,
    Move,
    Mut,
    Requires,
    Ensures,
    Invariant,
    Let,
    If,
    Else,
    While,
    For,
    In,
    Break,
    Continue,
    Match,
    Arena,
    Scope,
    Spawn,
    Defer,
    Return,
    And,
    Or,
    Not,
    True,
    False,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Pipe,
    PipeGt,
    Amp,
    Caret,
    Shl,
    Shr,
    Colon,
    ColonColon,
    Comma,
    Dot,
    DotDot,
    DotDotEq,
    Arrow,
    FatArrow,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    EqEq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Question,
    At,
    Newline,
    ArraySep,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokKind,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineComment {
    pub line: usize,
    pub text: String,
    pub trailing: bool,
}

fn interpolation(line: &str, start: &mut usize, line_no: usize) -> Result<String, String> {
    use Frame::*;
    enum Frame { Expression, PlainString, FString, EscapedLiteral }

    let mut frames = vec![Expression];
    let mut expr = String::new();
    let mut input = line[*start..].char_indices().peekable();
    while let Some((i, mut c)) = input.next() {
        let next = input.peek().map(|(_, ch)| *ch);
        match frames.last() {
            Some(Expression) => match c {
                '{' => frames.push(Expression),
                '}' => {
                    frames.pop();
                    if frames.is_empty() {
                        *start += i + 1;
                        return Ok(expr);
                    }
                }
                'f' if next == Some('"')
                    && !expr.chars().last().is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_') =>
                {
                    expr.push('f');
                    if let Some((_, ch)) = input.next() {
                        expr.push(ch);
                    }
                    frames.push(FString);
                    continue;
                }
                '"' => frames.push(PlainString),
                '\\' if next == Some('"') => {
                    input.next();
                    c = '"';
                    frames.push(EscapedLiteral);
                }
                _ => {}
            },
            Some(PlainString) => match c {
                '"' => { frames.pop(); }
                '\\' => {
                    expr.push(c);
                    if let Some((_, ch)) = input.next() {
                        expr.push(ch);
                    }
                    continue;
                }
                _ => {}
            },
            Some(FString) => match c {
                '"' => { frames.pop(); }
                '\\' | '{' | '}' if c == '\\' || next == Some(c) => {
                    expr.push(c);
                    if let Some((_, ch)) = input.next() {
                        expr.push(ch);
                    }
                    continue;
                }
                '{' => frames.push(Expression),
                _ => {}
            },
            Some(EscapedLiteral) => {
                if c == '\\' && next == Some('"') {
                    input.next();
                    c = '"';
                    frames.pop();
                }
            }
            None => break,
        }
        expr.push(c);
    }
    Err(format!("line {line_no}: unclosed '{{' in string interpolation"))
}

fn unescape_char(escaped: char) -> char {
    match escaped {
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        '0' => '\0',
        other => other,
    }
}

fn find_raw_str_end(bytes: &[u8], start: usize, hashes: usize) -> Option<usize> {
    let mut k = start;
    while k < bytes.len() {
        if bytes[k] == b'"' && k + 1 + hashes <= bytes.len() {
            let mut ok = true;
            for m in 0..hashes {
                if bytes[k + 1 + m] != b'#' {
                    ok = false;
                    break;
                }
            }
            if ok {
                return Some(k);
            }
        }
        k += 1;
    }
    None
}

pub fn lex(src: &str) -> Result<Vec<Token>, String> {
    lex_with_comments(src).map(|(tokens, _)| tokens)
}

pub fn lex_with_comments(src: &str) -> Result<(Vec<Token>, Vec<LineComment>), String> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut comments = Vec::new();
    let mut brackets = Vec::new();
    let mut brace_depth = 0usize;
    let mut paren_depth: usize = 0;
    let mut block_comment_lines: Vec<usize> = Vec::new();
    let mut raw_str: Option<(usize, usize, String)> = None;

    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line_token_start = tokens.len();
        let bytes = raw_line.as_bytes();
        let mut i = 0;
        if let Some((start_line, hashes, mut buf)) = raw_str.take() {
            buf.push('\n');
            if let Some(end) = find_raw_str_end(bytes, 0, hashes) {
                buf.push_str(&raw_line[..end]);
                tokens.push(Token { kind: TokKind::RawStr(buf, hashes), line: start_line });
                i = end + 1 + hashes;
            } else {
                buf.push_str(raw_line);
                raw_str = Some((start_line, hashes, buf));
                continue;
            }
        } else if raw_line.trim().is_empty() {
            continue;
        }
        while i < bytes.len() {
            if !block_comment_lines.is_empty() {
                if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    block_comment_lines.push(line_no);
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    block_comment_lines.pop();
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            let b = bytes[i];
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                let text = raw_line[i..].trim_end().to_string();
                let trailing = tokens[line_token_start..].iter().any(|t| t.kind != TokKind::Newline);
                comments.push(LineComment { line: line_no, text, trailing });
                break;
            }
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                block_comment_lines.push(line_no);
                i += 2;
                continue;
            }
            if b == b'"' {
                i += 1;
                let mut cur = String::new();
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 1;
                        let escaped = raw_line[i..].chars().next().unwrap();
                        cur.push(unescape_char(escaped));
                        i += escaped.len_utf8();
                    } else {
                        let ch = raw_line[i..].chars().next().unwrap();
                        cur.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if i >= bytes.len() {
                    return Err(format!("line {line_no}: unterminated string"));
                }
                i += 1;
                tokens.push(Token { kind: TokKind::Str(cur), line: line_no });
                continue;
            }
            if b == b'f' && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                i += 2;
                let mut parts: Vec<LexInterpPart> = Vec::new();
                let mut cur = String::new();
                let mut has_interp = false;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 1;
                        let escaped = raw_line[i..].chars().next().unwrap();
                        cur.push(unescape_char(escaped));
                        i += escaped.len_utf8();
                    } else if bytes[i] == b'{' {
                        if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                            cur.push('{');
                            i += 2;
                            continue;
                        }
                        has_interp = true;
                        if !cur.is_empty() {
                            parts.push(LexInterpPart::Text(std::mem::take(&mut cur)));
                        }
                        i += 1;
                        let expr_src = interpolation(raw_line, &mut i, line_no)?;
                        if expr_src.trim().is_empty() {
                            return Err(format!("line {line_no}: empty interpolation '{{}}' in f-string"));
                        }
                        parts.push(LexInterpPart::Expr(expr_src));
                    } else if bytes[i] == b'}' {
                        if i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                            cur.push('}');
                            i += 2;
                            continue;
                        }
                        return Err(format!("line {line_no}: unmatched '}}' in f-string (use '}}}}' for literal brace)"));
                    } else {
                        let ch = raw_line[i..].chars().next().unwrap();
                        cur.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if i >= bytes.len() {
                    return Err(format!("line {line_no}: unterminated f-string"));
                }
                i += 1;
                if has_interp {
                    if !cur.is_empty() {
                        parts.push(LexInterpPart::Text(cur));
                    }
                    tokens.push(Token { kind: TokKind::InterpStr(parts), line: line_no });
                } else {
                    tokens.push(Token { kind: TokKind::Str(cur), line: line_no });
                }
                continue;
            }
            if b.is_ascii_digit() {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                let mut is_float = false;
                if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    is_float = true;
                    i += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
                    let save = i;
                    i += 1;
                    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i].is_ascii_digit() {
                        is_float = true;
                        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                    } else {
                        i = save;
                    }
                }
                let text: String = raw_line[start..i].chars().filter(|&c| c != '_').collect();
                if is_float {
                    let _ = text.parse::<f64>().map_err(|_| format!("line {line_no}: invalid float {text}"))?;
                    tokens.push(Token { kind: TokKind::Float(text), line: line_no });
                } else {
                    let n = match text.parse::<i128>() {
                        Ok(n) => n,
                        Err(_) if tokens.last().is_some_and(|token| token.kind == TokKind::ArraySep) => 0,
                        Err(_) => return Err(format!("line {line_no}: invalid integer {text}")),
                    };
                    tokens.push(Token { kind: TokKind::Int(n), line: line_no });
                }
                continue;
            }
            if b == b'r' {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] == b'#' {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    let hashes = j - (i + 1);
                    let start = j + 1;
                    if let Some(end) = find_raw_str_end(bytes, start, hashes) {
                        tokens.push(Token {
                            kind: TokKind::RawStr(raw_line[start..end].to_string(), hashes),
                            line: line_no,
                        });
                        i = end + 1 + hashes;
                        continue;
                    }
                    raw_str = Some((line_no, hashes, raw_line[start..].to_string()));
                    break;
                }
            }
            if b.is_ascii_alphabetic() || b == b'_' {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &raw_line[start..i];
                let kind = match word {
                    "import" => TokKind::Import,
                    "module" => TokKind::Module,
                    "struct" => TokKind::Struct,
                    "enum" => TokKind::Enum,
                    "trait" => TokKind::Trait,
                    "impl" => TokKind::Impl,
                    "linear" => TokKind::Linear,
                    "priv" => TokKind::Priv,
                    "fn" => TokKind::Fn,
                    "test" => TokKind::Test,
                    "fuzz" => TokKind::Fuzz,
                    "with" => TokKind::With,
                    "assert" => TokKind::Assert,
                    "move" => TokKind::Move,
                    "mut" => TokKind::Mut,
                    "requires" => TokKind::Requires,
                    "ensures" => TokKind::Ensures,
                    "invariant" => TokKind::Invariant,
                    "let" => TokKind::Let,
                    "if" => TokKind::If,
                    "else" => TokKind::Else,
                    "while" => TokKind::While,
                    "for" => TokKind::For,
                    "in" => TokKind::In,
                    "break" => TokKind::Break,
                    "continue" => TokKind::Continue,
                    "match" => TokKind::Match,
                    "arena" => TokKind::Arena,
                    "scope" => TokKind::Scope,
                    "spawn" => TokKind::Spawn,
                    "defer" => TokKind::Defer,
                    "return" => TokKind::Return,
                    "and" => TokKind::And,
                    "or" => TokKind::Or,
                    "not" => TokKind::Not,
                    "true" => TokKind::True,
                    "false" => TokKind::False,
                    _ => TokKind::Ident(word.to_string()),
                };
                tokens.push(Token { kind, line: line_no });
                continue;
            }
            if i + 2 < bytes.len() && b == b'.' && bytes[i + 1] == b'.' && bytes[i + 2] == b'=' {
                i += 3;
                tokens.push(Token { kind: TokKind::DotDotEq, line: line_no });
                continue;
            }
            let two = if i + 1 < bytes.len() { Some((b, bytes[i + 1])) } else { None };
            let kind = match two {
                Some((b'-', b'>')) => { i += 2; TokKind::Arrow }
                Some((b'=', b'>')) => { i += 2; TokKind::FatArrow }
                Some((b'|', b'>')) => { i += 2; TokKind::PipeGt }
                Some((b'<', b'<')) => { i += 2; TokKind::Shl }
                Some((b'>', b'>')) => { i += 2; TokKind::Shr }
                Some((b'+', b'=')) => { i += 2; TokKind::PlusEq }
                Some((b'-', b'=')) => { i += 2; TokKind::MinusEq }
                Some((b'*', b'=')) => { i += 2; TokKind::StarEq }
                Some((b'/', b'=')) => { i += 2; TokKind::SlashEq }
                Some((b'=', b'=')) => { i += 2; TokKind::EqEq }
                Some((b'!', b'=')) => { i += 2; TokKind::Ne }
                Some((b'<', b'=')) => { i += 2; TokKind::Le }
                Some((b'>', b'=')) => { i += 2; TokKind::Ge }
                Some((b'.', b'.')) => { i += 2; TokKind::DotDot }
                Some((b':', b':')) => { i += 2; TokKind::ColonColon }
                _ => {
                    i += 1;
                    match b {
                        b'(' => { paren_depth += 1; TokKind::LParen }
                        b')' => { paren_depth = paren_depth.saturating_sub(1); TokKind::RParen }
                        b'{' => { brace_depth += 1; TokKind::LBrace },
                        b'}' => { brace_depth = brace_depth.saturating_sub(1); TokKind::RBrace },
                        b'[' => { paren_depth += 1; brackets.push((paren_depth, brace_depth)); TokKind::LBracket }
                        b']' => { brackets.pop(); paren_depth = paren_depth.saturating_sub(1); TokKind::RBracket }
                        b'|' => TokKind::Pipe,
                        b'&' => TokKind::Amp,
                        b'^' => TokKind::Caret,
                        b':' => TokKind::Colon,
                        b',' => TokKind::Comma,
                        b'.' => TokKind::Dot,
                        b'+' => TokKind::Plus,
                        b'-' => TokKind::Minus,
                        b'*' => TokKind::Star,
                        b'/' => TokKind::Slash,
                        b'%' => TokKind::Percent,
                        b'<' => TokKind::Lt,
                        b'>' => TokKind::Gt,
                        b'=' => TokKind::Eq,
                        b'?' => TokKind::Question,
                        b'@' => TokKind::At,
                        b';' if brackets.last() == Some(&(paren_depth, brace_depth)) => TokKind::ArraySep,
                        b';' => TokKind::Newline,
                        b'\'' => {
                            return Err(format!(
                                "line {line_no}: unexpected char '\\'': Magic strings use double quotes \"...\" or raw r#\"...\"#"
                            ))
                        }
                        _ => return Err(format!("line {line_no}: unexpected char '{}'", b as char)),
                    }
                }
            };
            tokens.push(Token { kind, line: line_no });
        }
        if paren_depth == 0
            && block_comment_lines.is_empty()
            && raw_str.is_none()
            && !matches!(tokens.last().map(|t| &t.kind), None | Some(TokKind::Newline))
        {
            tokens.push(Token { kind: TokKind::Newline, line: line_no });
        }
    }

    if let Some((start_line, _, _)) = raw_str {
        return Err(format!("line {start_line}: unterminated raw string"));
    }

    if let Some(&start_line) = block_comment_lines.last() {
        return Err(format!("line {start_line}: unterminated block comment"));
    }

    let last_line = src.lines().count().max(1);
    tokens.push(Token { kind: TokKind::Eof, line: last_line });
    Ok((tokens, comments))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokKind> {
        lex(src).expect("lex succeeds").into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn single_quoted_string_emits_helpful_diagnostic() {
        let err = lex("'hello'").expect_err("single quotes are rejected");
        assert!(err.starts_with("line 1:"), "unexpected prefix: {err}");
        assert!(err.contains("unexpected char '\\''"), "missing char: {err}");
        assert!(
            err.contains("Magic strings use double quotes \"...\" or raw r#\"...\"#"),
            "missing hint: {err}"
        );
    }

    #[test]
    fn single_quote_reports_line_of_offending_token() {
        let err = lex("let x = 1\nlet y = 'oops'").expect_err("single quotes are rejected");
        assert!(err.starts_with("line 2:"), "unexpected prefix: {err}");
        assert!(
            err.contains("Magic strings use double quotes \"...\" or raw r#\"...\"#"),
            "missing hint: {err}"
        );
    }

    #[test]
    fn double_quoted_string_lexing_unchanged() {
        assert_eq!(
            kinds("\"hello\""),
            vec![TokKind::Str("hello".to_string()), TokKind::Newline, TokKind::Eof]
        );
    }

    #[test]
    fn fstring_lexing_unchanged() {
        assert_eq!(
            kinds("f\"hi {name}!\""),
            vec![
                TokKind::InterpStr(vec![
                    LexInterpPart::Text("hi ".to_string()),
                    LexInterpPart::Expr("name".to_string()),
                    LexInterpPart::Text("!".to_string()),
                ]),
                TokKind::Newline,
                TokKind::Eof,
            ]
        );
    }

    #[test]
    fn raw_string_lexing_unchanged() {
        assert_eq!(
            kinds("r#\"a\"b\"#"),
            vec![TokKind::RawStr("a\"b".to_string(), 1), TokKind::Newline, TokKind::Eof]
        );
    }
}
