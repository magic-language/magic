use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::{ast, check, fmt, mir, mir_regions, modules};

#[derive(Debug, Clone)]
enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Num(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_usize(&self) -> Option<usize> {
        match self {
            Json::Int(n) if *n >= 0 => Some(*n as usize),
            Json::Num(f) if *f >= 0.0 => Some(*f as usize),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    fn write_to(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(n) => out.push_str(&n.to_string()),
            Json::Num(f) => out.push_str(&f.to_string()),
            Json::Str(s) => {
                out.push('"');
                escape_json_into(s, out);
                out.push('"');
            }
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_to(out);
                }
                out.push(']');
            }
            Json::Object(entries) => {
                out.push('{');
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push('"');
                    escape_json_into(k, out);
                    out.push_str("\":");
                    v.write_to(out);
                }
                out.push('}');
            }
        }
    }

    fn encode(&self) -> String {
        let mut out = String::new();
        self.write_to(&mut out);
        out
    }
}

fn escape_json_into(s: &str, out: &mut String) {
    use std::fmt::Write as _;
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..='\u{1f}' => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            _ => out.push(ch),
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { bytes: src.as_bytes(), pos: 0 }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<Json, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'n') => self.parse_lit(b"null", Json::Null),
            Some(b't') => self.parse_lit(b"true", Json::Bool(true)),
            Some(b'f') => self.parse_lit(b"false", Json::Bool(false)),
            Some(b'"') => self.parse_string().map(Json::Str),
            Some(b'[') => self.parse_array(),
            Some(b'{') => self.parse_object(),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(c) => Err(format!("unexpected json byte '{}'", c as char)),
            None => Err("unexpected end of json".into()),
        }
    }

    fn parse_lit(&mut self, expected: &[u8], val: Json) -> Result<Json, String> {
        if self.bytes.get(self.pos..self.pos + expected.len()) == Some(expected) {
            self.pos += expected.len();
            Ok(val)
        } else {
            Err("invalid json literal".into())
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("incomplete unicode escape".into());
        }
        let s = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4]).map_err(|_| "invalid utf8")?;
        let v = u16::from_str_radix(s, 16).map_err(|_| "invalid hex escape")?;
        self.pos += 4;
        Ok(v)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err("expected string".into());
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos).ok_or("unterminated escape")?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u")
                        {
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if (0xDC00..=0xDFFF).contains(&low) {
                                let cp = 0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                if let Some(ch) = char::from_u32(cp) {
                                    out.push(ch);
                                    continue;
                                }
                            }
                            out.push('\u{FFFD}');
                        } else {
                            out.push(char::from_u32(code as u32).unwrap_or('\u{FFFD}'));
                        }
                    }
                    _ => return Err("unknown json escape".into()),
                }
            } else {
                let s = std::str::from_utf8(&self.bytes[self.pos..]).map_err(|_| "invalid utf8")?;
                let ch = s.chars().next().ok_or("unexpected eof")?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated json string".into())
    }

    fn parse_number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| "invalid number")?;
        if !is_float {
            if let Ok(n) = text.parse::<i64>() {
                return Ok(Json::Int(n));
            }
        }
        let f = text.parse::<f64>().map_err(|_| "invalid float")?;
        Ok(Json::Num(f))
    }

    fn parse_array(&mut self) -> Result<Json, String> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Array(items));
                }
                _ => return Err("expected ',' or ']' in array".into()),
            }
        }
    }

    fn parse_object(&mut self) -> Result<Json, String> {
        self.pos += 1;
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err("expected ':' in object".into());
            }
            self.pos += 1;
            let val = self.parse_value()?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Object(entries));
                }
                _ => return Err("expected ',' or '}' in object".into()),
            }
        }
    }
}

fn parse_json(src: &str) -> Result<Json, String> {
    let mut p = JsonParser::new(src);
    p.parse_value()
}

fn read_message(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().ok();
            }
        }
    }
    let Some(len) = content_length else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let text = String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(text))
}

fn write_message(writer: &mut impl Write, payload: &Json) -> io::Result<()> {
    let body = payload.encode();
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    let mut out = Vec::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok().map(PathBuf::from)
}

fn path_to_uri(path: &Path) -> String {
    format!("file://{}", path.to_string_lossy())
}

fn utf16_to_byte(line: &str, col_utf16: usize) -> usize {
    let mut utf16 = 0usize;
    for (byte_idx, ch) in line.char_indices() {
        if utf16 >= col_utf16 {
            return byte_idx;
        }
        utf16 += ch.len_utf16();
    }
    line.len()
}

fn byte_to_utf16(line: &str, byte_idx: usize) -> usize {
    let clamped = byte_idx.min(line.len());
    let mut utf16 = 0usize;
    for (i, ch) in line.char_indices() {
        if i >= clamped {
            break;
        }
        utf16 += ch.len_utf16();
    }
    utf16
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn ident_at_position(src: &str, line_idx: usize, col_utf16: usize) -> Option<(String, usize, usize)> {
    let line = src.lines().nth(line_idx)?;
    let bytes = line.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut pos = utf16_to_byte(line, col_utf16).min(bytes.len());
    if pos == bytes.len() && pos > 0 {
        pos -= 1;
    }
    if !is_ident_byte(bytes[pos]) {
        if pos > 0 && is_ident_byte(bytes[pos - 1]) {
            pos -= 1;
        } else {
            return None;
        }
    }
    let mut start = pos;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = pos + 1;
    while end < bytes.len() && is_ident_byte(bytes[end]) {
        end += 1;
    }
    let word = &line[start..end];
    if word.is_empty() || word.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    Some((word.to_string(), byte_to_utf16(line, start), byte_to_utf16(line, end)))
}

fn alias_before_ident(src: &str, line_idx: usize, start_col_utf16: usize) -> Option<String> {
    let line = src.lines().nth(line_idx)?;
    let byte_start = utf16_to_byte(line, start_col_utf16);
    if byte_start < 2 || line.as_bytes()[byte_start - 1] != b'.' {
        return None;
    }
    let end = byte_start - 1;
    let mut start = end;
    let bytes = line.as_bytes();
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    if start == end || bytes[start].is_ascii_digit() {
        return None;
    }
    Some(line[start..end].to_string())
}

fn find_word_on_line(line: &str, word: &str) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    let wbytes = word.as_bytes();
    if wbytes.is_empty() || wbytes.len() > bytes.len() {
        return None;
    }
    let mut i = 0;
    while i + wbytes.len() <= bytes.len() {
        if &bytes[i..i + wbytes.len()] == wbytes {
            let left_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
            let right_ok = i + wbytes.len() == bytes.len() || !is_ident_byte(bytes[i + wbytes.len()]);
            if left_ok && right_ok {
                return Some((byte_to_utf16(line, i), byte_to_utf16(line, i + wbytes.len())));
            }
        }
        i += 1;
    }
    None
}

fn extract_line_number(msg: &str) -> usize {
    if let Some(rest) = msg.strip_prefix("line ") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<usize>() {
            return n.saturating_sub(1);
        }
    }
    if let Some((_, rest)) = msg.split_once("line ") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<usize>() {
            return n.saturating_sub(1);
        }
    }
    0
}

fn extract_backtick_ident(msg: &str) -> Option<&str> {
    let rest = msg.split_once('`')?.1;
    let ident = rest.split_once('`')?.0;
    if !ident.is_empty() && ident.bytes().all(is_ident_byte) {
        Some(ident)
    } else {
        None
    }
}

fn line_span(src: &str, line0: usize, msg: &str) -> (usize, usize, usize) {
    let lines: Vec<&str> = src.lines().collect();
    if lines.is_empty() {
        return (0, 0, 0);
    }
    let clamped = line0.min(lines.len() - 1);
    let text = lines[clamped];
    if let Some(ident) = extract_backtick_ident(msg) {
        if let Some((s, e)) = find_word_on_line(text, ident) {
            return (clamped, s, e);
        }
    }
    let lead = text.bytes().take_while(|b| b.is_ascii_whitespace()).count();
    let end = text.trim_end().len().max(lead);
    (clamped, byte_to_utf16(text, lead), byte_to_utf16(text, end))
}

fn make_range(line: usize, start_col: usize, end_col: usize) -> Json {
    Json::Object(vec![
        (
            "start".into(),
            Json::Object(vec![
                ("line".into(), Json::Int(line as i64)),
                ("character".into(), Json::Int(start_col as i64)),
            ]),
        ),
        (
            "end".into(),
            Json::Object(vec![
                ("line".into(), Json::Int(line as i64)),
                ("character".into(), Json::Int(end_col as i64)),
            ]),
        ),
    ])
}

fn make_diagnostic(src: &str, line0: usize, code: &str, message: &str, hint: Option<&str>) -> Json {
    let (l, s, e) = line_span(src, line0, message);
    let full_msg = match hint {
        Some(h) => format!("{message}\nhint: {h}"),
        None => message.to_string(),
    };
    let mut fields = vec![
        ("range".into(), make_range(l, s, e)),
        ("severity".into(), Json::Int(1)),
        ("code".into(), Json::Str(code.into())),
        ("source".into(), Json::Str("magic".into())),
        ("message".into(), Json::Str(full_msg)),
    ];
    if let Some(h) = hint {
        fields.push((
            "data".into(),
            Json::Object(vec![("hint".into(), Json::Str(h.into()))]),
        ));
    }
    Json::Object(fields)
}

fn format_func_hover(f: &ast::FuncDef, impl_target: Option<&str>) -> String {
    let vis = if f.is_priv { "priv " } else { "" };
    let display_name = ast::demangle_module_name(&f.name);
    if f.extern_c.is_some() {
        let ps: Vec<String> = f
            .params
            .iter()
            .map(|p| format!("{}: {}", p.name, p.ty.display()))
            .collect();
        let ret = if f.ret == ast::Type::Void {
            String::new()
        } else {
            format!(" -> {}", f.ret.display())
        };
        return format!("```magic\n{vis}extern \"C\" fn {display_name}({}){ret} needs {{ ffi }}\n```", ps.join(", "));
    }
    let tp = if f.type_params.is_empty() {
        String::new()
    } else {
        format!("<{}>", f.type_params.join(", "))
    };
    let ps: Vec<String> = f
        .params
        .iter()
        .map(|p| {
            let mut pref = String::new();
            if p.is_move {
                pref.push_str("move ");
            }
            if p.is_mut {
                pref.push_str("mut ");
            }
            if p.name == "self" && impl_target.is_some() {
                format!("{pref}self")
            } else {
                format!("{pref}{}: {}", p.name, p.ty.display())
            }
        })
        .collect();
    let ret = if f.ret == ast::Type::Void {
        String::new()
    } else {
        format!(" -> {}", f.ret.display())
    };
    let needs = if f.needs.is_empty() {
        String::new()
    } else {
        format!(" needs {{ {} }}", f.needs.join(", "))
    };
    let mut lines = Vec::new();
    if let Some(target) = impl_target {
        lines.push(format!("impl {}", ast::demangle_module_name(target)));
    }
    lines.push(format!("{vis}fn {display_name}{tp}({}){ret}{needs}", ps.join(", ")));
    for req in &f.requires {
        lines.push(format!("    requires {}", req.fmt_clean()));
    }
    for ens in &f.ensures {
        lines.push(format!("    ensures {}", ens.fmt_clean()));
    }
    format!("```magic\n{}\n```", lines.join("\n"))
}

fn format_struct_hover(s: &ast::StructDef) -> String {
    let prefix = if s.linear { "linear struct" } else { "struct" };
    let tp = if s.type_params.is_empty() {
        String::new()
    } else {
        format!("<{}>", s.type_params.join(", "))
    };
    let mut lines = vec![format!("{prefix} {}{tp} {{", ast::demangle_module_name(&s.name))];
    for f in s.fields.iter().filter(|_| !s.opaque) {
        if let Some(ref ja) = f.json {
            let mut parts = Vec::new();
            if let Some(ref rename) = ja.rename {
                parts.push(format!("\"{}\"", ast::escape_str_text(rename)));
            }
            if let Some(ref def_expr) = ja.default {
                parts.push(format!("default: {}", def_expr.fmt_clean()));
            }
            lines.push(format!("    @json({})", parts.join(", ")));
        }
        lines.push(format!("    {}: {}", f.name, f.ty.display()));
    }
    for inv in &s.invariants {
        lines.push(format!("    invariant {}", inv.fmt_clean()));
    }
    lines.push("}".into());
    format!("```magic\n{}\n```", lines.join("\n"))
}

fn format_enum_hover(e: &ast::EnumDef) -> String {
    let mut lines = Vec::new();
    if let Some(mode) = e.json_case.and_then(ast::EnumJsonCase::attr_name) {
        lines.push(format!("@json({mode})"));
    }
    lines.push(format!("enum {} {{", ast::demangle_module_name(&e.name)));
    for v in &e.variants {
        if v.fields.is_empty() {
            lines.push(format!("    {}", v.name));
        } else {
            let ts: Vec<String> = v.fields.iter().map(ast::Type::display).collect();
            lines.push(format!("    {}({})", v.name, ts.join(", ")));
        }
    }
    lines.push("}".into());
    format!("```magic\n{}\n```", lines.join("\n"))
}

fn builtin_hover(name: &str) -> Option<&'static str> {
    let doc = match name {
        "print" => "```magic\nfn print(values...) needs { io }\n```\nWrite values separated by spaces followed by a newline to stdout.",
        "eprint" => "```magic\nfn eprint(text: str) -> Result<i64, str> needs { io }\n```\nWrite a line to stderr.",
        "args" => "```magic\nfn args() -> Result<[str], str> needs { io }\n```\nReturn command-line arguments excluding the executable.",
        "read_stdin" => "```magic\nfn read_stdin() -> Result<str, str> needs { io }\n```\nRead remaining UTF-8 text from stdin through EOF.",
        "stdin_read_line" => "```magic\nfn stdin_read_line() -> Result<Option<str>, str> needs { io }\n```\nRead one UTF-8 line from stdin with trailing newline stripped, or `Ok(None)` on EOF.",
        "exit" => "```magic\nfn exit(code: u8) needs { io }\n```\nTerminate the process with the given exit status.",
        "min" => "```magic\nfn min(a: T, b: T) -> T\n```\nReturn the smaller of two numeric values.",
        "max" => "```magic\nfn max(a: T, b: T) -> T\n```\nReturn the larger of two numeric values.",
        "clamp" => "```magic\nfn clamp(x: T, lo: T, hi: T) -> T\n```\nClamp `x` into the closed range `[lo, hi]`.",
        "abs" => "```magic\nfn abs(x: T) -> T\n```\nReturn the absolute value of `x` (traps on signed integer minimum overflow).",
        "sin" => "```magic\nfn sin(x: f64) -> f64\n```\nReturn the sine of `x` in radians.",
        "cos" => "```magic\nfn cos(x: f64) -> f64\n```\nReturn the cosine of `x` in radians.",
        "sqrt" => "```magic\nfn sqrt(x: f64) -> f64\n```\nReturn the square root of `x`.",
        "consume" => "```magic\nfn consume(move x: T)\n```\nExplicitly consume a `linear struct` inside its defining module.",
        "range" => "```magic\nfn range(n: i64) -> [i64]\n```\nIterate integers `0..n` (or use `for i in 0..n`).",
        "fs_read_text" => "```magic\nfn fs_read_text(path: str) -> Result<str, str> needs { fs }\n```\nRead an entire UTF-8 file.",
        "fs_write_text" => "```magic\nfn fs_write_text(path: str, text: str) -> Result<i64, str> needs { fs }\n```\nCreate or truncate a file and write UTF-8 text.",
        "fs_read_bytes" => "```magic\nfn fs_read_bytes(path: str) -> Result<[u8], str> needs { fs }\n```\nRead an entire file as raw bytes `[u8]`.",
        "fs_write_bytes" => "```magic\nfn fs_write_bytes(path: str, data: [u8]) -> Result<i64, str> needs { fs }\n```\nCreate or truncate a file and write all raw bytes from `data`.",
        "env_get" => "```magic\nfn env_get(key: str) -> Option<str> needs { env }\n```\nRead an environment variable (`Some(val)` if set, `None` if unset).",
        "str_join" => "```magic\nfn str_join(parts: [str], sep: str) -> str\n```\nJoin a list of strings with `sep` between elements.",
        "fs_append_text" => "```magic\nfn fs_append_text(path: str, text: str) -> Result<i64, str> needs { fs }\n```\nAppend UTF-8 text and sync the file to disk.",
        "fs_rename" => "```magic\nfn fs_rename(old: str, new: str) -> Result<bool, str> needs { fs }\n```\nRename a file.",
        "fs_exists" => "```magic\nfn fs_exists(path: str) -> Result<bool, str> needs { fs }\n```\nCheck whether a file exists.",
        "fs_open_rw" => "```magic\nfn fs_open_rw(path: str) -> Result<File, str> needs { fs }\n```\nOpen an existing file or create a new file for read/write without truncating.",
        "fs_pread" => "```magic\nfn fs_pread(f: File, offset: i64, len: i64) -> Result<[u8], str> needs { fs }\n```\nRead up to `len` bytes starting at `offset` without moving the file cursor.",
        "fs_pwrite" => "```magic\nfn fs_pwrite(f: File, offset: i64, data: [u8]) -> Result<i64, str> needs { fs }\n```\nWrite all bytes of `data` at `offset` without moving the file cursor.",
        "fs_size" => "```magic\nfn fs_size(f: File) -> Result<i64, str> needs { fs }\n```\nReturn the current byte size of an open file.",
        "str_to_bytes" => "```magic\nfn str_to_bytes(s: str) -> [u8]\n```\nConvert a UTF-8 string into a byte list `[u8]`.",
        "bytes_to_str" => "```magic\nfn bytes_to_str(b: [u8]) -> Result<str, str>\n```\nValidate UTF-8 bytes and convert `[u8]` into a `str`.",
        "Context" => "```magic\nContext\n```\nAn opaque, shareable cancellation scope.",
        "ctx_background" => "```magic\nfn ctx_background() -> Context\n```\nReturn the permanent root scope.",
        "ctx_with_cancel" => "```magic\nfn ctx_with_cancel(parent: Context) -> Context needs { async }\n```\nCreate an independently cancellable child scope.",
        "ctx_with_timeout" => "```magic\nfn ctx_with_timeout(parent: Context, ms: i64) -> Context needs { async, clock }\n```\nCreate a child with a monotonic deadline bounded by the parent.",
        "ctx_cancel" => "```magic\nfn ctx_cancel(ctx: Context) needs { async }\n```\nCancel this scope and its descendants.",
        "ctx_is_done" => "```magic\nfn ctx_is_done(ctx: Context) -> bool needs { async }\n```\nCheck whether the context has completed.",
        "ctx_err" => "```magic\nfn ctx_err(ctx: Context) -> Option<str> needs { async }\n```\nReturn the first completion cause, if any.",
        "ctx_remaining_ms" => "```magic\nfn ctx_remaining_ms(ctx: Context) -> i64 needs { async, clock }\n```\nReturn remaining milliseconds, zero when done and -1 for a live scope with no deadline.",
        "sleep_ctx" => "```magic\nfn sleep_ctx(ctx: Context, ms: i64) -> Result<bool, str> needs { async, clock }\n```\nSleep until the duration elapses or the context completes.",
        "chan_recv_ctx" => "```magic\nfn chan_recv_ctx<T>(ctx: Context, ch: chan<T>) -> Result<T, str> needs { async }\n```\nReceive from a channel while the context is live.",
        "chan_send_ctx" => "```magic\nfn chan_send_ctx<T>(ctx: Context, ch: chan<T>, value: T) -> Result<bool, str> needs { async }\n```\nSend a value while the context is live.",
        "tcp_connect_ctx" => "```magic\nfn tcp_connect_ctx(ctx: Context, addr: str) -> Result<i64, str> needs { async, net }\n```\nOpen a TCP connection with cancellation.",
        "tcp_read_ctx" => "```magic\nfn tcp_read_ctx(ctx: Context, conn: i64, max_bytes: i64) -> Result<[u8], str> needs { async, net }\n```\nRead TCP bytes with cancellation. The connection can be read again after cancellation.",
        "http_request_ctx" => "```magic\nfn http_request_ctx(ctx: Context, method: str, url: str, headers: Map<str, str>, body: str) -> Result<(i64, Map<str, str>, str), str> needs { async, net }\n```\nPerform a cancellable HTTP or HTTPS exchange.",
        "http_req_context" => "```magic\nfn http_req_context(conn: i64) -> Context needs { net }\n```\nReturn a context tied to the lifetime of the inbound request.",
        "http_stream_start_keep_alive" => "```magic\nfn http_stream_start_keep_alive(conn: i64, status: i64, content_type: str) -> Result<bool, str> needs { net }\n```\nStart a chunked reply that can reuse the HTTP/1.1 connection.",
        "http_listen" => "```magic\nfn http_listen(addr: str) -> Result<i64, str> needs { net }\n```\nBind a TCP HTTP/1.1 listener (supports `127.0.0.1:0`) and return its handle.",
        "http_local_port" => "```magic\nfn http_local_port(srv: i64) -> Result<i64, str> needs { net }\n```\nReturn the bound TCP port of an HTTP listener.",
        "http_accept" => "```magic\nfn http_accept(srv: i64) -> Result<i64, str> needs { net }\n```\nAccept and parse one HTTP/1.1 request, returning its connection handle.",
        "http_accept_timeout" => "```magic\nfn http_accept_timeout(srv: i64, timeout_ms: i64) -> Result<Option<i64>, str> needs { net }\n```\nPoll the listening socket up to `timeout_ms` and accept one HTTP/1.1 request (`Ok(None)` on timeout or signal interrupt, ignoring empty speculative preconnect closes).",
        "http_req_method" => "```magic\nfn http_req_method(conn: i64) -> str\n```\nReturn the parsed HTTP request method.",
        "http_req_path" => "```magic\nfn http_req_path(conn: i64) -> str\n```\nReturn the parsed HTTP request target path (before `?`).",
        "http_req_query" => "```magic\nfn http_req_query(conn: i64) -> str\n```\nReturn the HTTP request query string after `?` (empty if none).",
        "http_req_body" => "```magic\nfn http_req_body(conn: i64) -> str\n```\nReturn the parsed HTTP request body (UTF-8 lossy if binary).",
        "http_req_body_bytes" => "```magic\nfn http_req_body_bytes(conn: i64) -> [u8] needs { net }\n```\nReturn the exact lossless raw bytes of the HTTP request body.",
        "http_req_header" => "```magic\nfn http_req_header(conn: i64, name: str) -> str\n```\nLookup a request header case-insensitively (`\"\"` if missing).",
        "http_req_headers" => "```magic\nfn http_req_headers(conn: i64) -> Map<str, str>\n```\nReturn all HTTP request headers with lowercased keys.",
        "http_respond" => "```magic\nfn http_respond(conn: i64, status: i64, content_type: str, body: str) -> Result<i64, str> needs { net }\n```\nSend an HTTP/1.1 response with `Content-Length` and close the connection.",
        "http_respond_bytes" => "```magic\nfn http_respond_bytes(conn: i64, status: i64, content_type: str, body: [u8]) -> Result<i64, str> needs { net }\n```\nSend a binary HTTP/1.1 response with exact `Content-Type` and `Content-Length` and close the connection.",
        "http_respond_full" => "```magic\nfn http_respond_full(conn: i64, status: i64, headers: Map<str, str>, body: [u8]) -> Result<i64, str> needs { net }\n```\nSend an HTTP/1.1 response with custom headers and exact binary body, then close the connection.",
        "http_stream_start" => "```magic\nfn http_stream_start(conn: i64, status: i64, content_type: str) -> Result<bool, str> needs { net }\n```\nStart a chunked HTTP/1.1 streaming response (`Transfer-Encoding: chunked`, `Cache-Control: no-cache`).",
        "http_stream_write" => "```magic\nfn http_stream_write(conn: i64, chunk: str) -> Result<i64, str> needs { net }\n```\nWrite and flush one HTTP chunk on a streaming connection.",
        "http_stream_end" => "```magic\nfn http_stream_end(conn: i64) needs { net }\n```\nFinish a chunked HTTP stream (`0\\r\\n\\r\\n`) and close the connection.",
        "http_close" => "```magic\nfn http_close(srv: i64) needs { net }\n```\nClose an HTTP listener or connection handle.",
        "http_get" => "```magic\nfn http_get(url: str) -> Result<str, str> needs { net }\n```\nSend an HTTP/HTTPS GET request and return the response body on 2xx.",
        "http_post" => "```magic\nfn http_post(url: str, content_type: str, body: str) -> Result<str, str> needs { net }\n```\nSend an HTTP/HTTPS POST request and return the response body on 2xx.",
        "http_request" => "```magic\nfn http_request(method: str, url: str, headers: Map<str, str>, body: str) -> Result<(i64, Map<str, str>, str), str> needs { net }\n```\nSend an HTTP/HTTPS request with custom method and headers, returning `(status, response_headers, body)` (30s default deadline).",
        "http_request_timeout" => "```magic\nfn http_request_timeout(method: str, url: str, headers: Map<str, str>, body: str, timeout_ms: i64) -> Result<(i64, Map<str, str>, str), str> needs { net }\n```\nSend an HTTP/HTTPS request with an overall end-to-end deadline in milliseconds (`<= 0` defaults to 30000ms).",
        "http_client_open" => "```magic\nfn http_client_open(method: str, url: str, headers: Map<str, str>, body: str, timeout_ms: i64) -> Result<(i64, i64, Map<str, str>), str> needs { net }\n```\nOpen a streaming HTTP/HTTPS request, reading only through the response headers and returning `(handle, status, lowercased_headers)`.",
        "http_client_read" => "```magic\nfn http_client_read(handle: i64, max_bytes: i64, timeout_ms: i64) -> Result<[u8], str> needs { net }\n```\nRead the next available decoded body chunk (up to `max_bytes`; empty `[u8]` on EOF; `Err(\"timeout\")` preserves the stream).",
        "http_client_close" => "```magic\nfn http_client_close(handle: i64) needs { net }\n```\nClose a streaming HTTP/HTTPS client handle idempotently and release socket and TLS resources.",
        "tcp_connect" => "```magic\nfn tcp_connect(addr: str) -> Result<i64, str> needs { net }\n```\nOpen a TCP client socket to `host:port`.",
        "tcp_read" => "```magic\nfn tcp_read(conn: i64, max_bytes: i64) -> Result<[u8], str> needs { net }\n```\nRead up to `max_bytes` from a TCP socket (empty `[u8]` on EOF).",
        "tcp_write" => "```magic\nfn tcp_write(conn: i64, data: [u8]) -> Result<i64, str> needs { net }\n```\nWrite bytes to a TCP socket.",
        "tcp_set_timeout" => "```magic\nfn tcp_set_timeout(conn: i64, ms: i64) -> Result<bool, str> needs { net }\n```\nSet read and write timeout in milliseconds on a TCP socket (`<= 0` clears timeout).",
        "tcp_close" => "```magic\nfn tcp_close(conn: i64) needs { net }\n```\nClose a TCP socket handle.",
        "signal_should_stop" => "```magic\nfn signal_should_stop() -> bool needs { io }\n```\nInstall `SIGINT`/`SIGTERM` handler once and return `true` after a stop signal arrives.",
        "sleep_ms" => "```magic\nfn sleep_ms(ms: i64) needs { clock }\n```\nSleep for `ms` milliseconds (advances deterministic `fake_clock` in `test` blocks).",
        "ed25519_public_key" => "```magic\nfn ed25519_public_key(seed: [u8]) -> Result<[u8], str>\n```\nDerive the 32-byte RFC 8032 Ed25519 public key from a 32-byte seed.",
        "ed25519_sign" => "```magic\nfn ed25519_sign(seed: [u8], msg: [u8]) -> Result<[u8], str>\n```\nSign `msg` with a 32-byte RFC 8032 Ed25519 seed, returning a 64-byte signature.",
        "ed25519_verify" => "```magic\nfn ed25519_verify(pubkey: [u8], msg: [u8], sig: [u8]) -> bool\n```\nVerify an RFC 8032 Ed25519 signature (never traps on bad lengths or encodings).",
        "exec_run_ex" => "```magic\nfn exec_run_ex(cmd: str, args: [str], cwd: str, env_map: Map<str, str>, stdin_text: str, timeout_ms: i64) -> Result<(i64, str, str), str> needs { exec }\n```\nSpawn `cmd` directly in its own process group with optional `cwd` and `env_map` overrides, capturing `(exit_code, stdout, stderr)` (capped at 16 MiB per stream) and killing the entire process group on timeout.",
        "exec_spawn" => "```magic\nfn exec_spawn(cmd: str, args: [str], cwd: str, env_map: Map<str, str>, clean_env: bool, stdin_text: str) -> Result<i64, str> needs { exec }\n```\nSpawn `cmd` in its own process group with optional `cwd`, clean or overlaid environment, and stdin payload, returning a thread-safe handle.",
        "exec_kill" => "```magic\nfn exec_kill(handle: i64) -> bool needs { exec }\n```\nImmediately send `SIGKILL` to a spawned child process group from any thread.",
        "exec_wait" => "```magic\nfn exec_wait(handle: i64, timeout_ms: i64, max_bytes: i64) -> Result<(i64, str, str), str> needs { exec }\n```\nWait for a spawned subprocess up to `timeout_ms`, capping stdout and stderr at `max_bytes` each (default 16 MiB), and reap it cleanly.",
        "recv_timeout" => "```magic\nfn recv_timeout(ch: Channel<T>, timeout_ms: i64) -> Option<T> needs { async }\n```\nReceive a value from `ch` waiting up to `timeout_ms`, returning `None` on timeout.",
        "Mutex" => "```magic\nMutex<T>  |  Mutex.new(val: T) -> Mutex<T>\n```\nThread-safe mutual exclusion container for shared mutable state across `spawn` workers. Access with `lock mu as [mut] s { ... }` (auto-unlocks on all exits and deep-clones escaping mutable collections).",
        "mutex_new" => "```magic\nfn mutex_new(val: T) -> Mutex<T>\n```\nWrap `val` inside a thread-safe `Mutex<T>` (deep-cloning mutable collections on creation to prevent aliasing).",
        "lock" => "```magic\nlock mu as [mut] s { ... }\n```\nAcquire `mu` for the lexical scope, binding its interior to `s` (read-only) or `mut s` (mutable with write-back). Always unlocks on fallthrough, `return`, `?`, `break`, and `continue`.",
        "json_valid" => "```magic\nfn json_valid(s: str) -> bool\n```\nValidate whether `s` is strict RFC-8259 JSON.",
        "json_get_str" => "```magic\nfn json_get_str(obj: str, key: str) -> Result<str, str>\n```\nExtract and unescape a string field from a JSON object.",
        "json_get_i64" => "```magic\nfn json_get_i64(obj: str, key: str) -> Result<i64, str>\n```\nExtract a signed 64-bit integer field from a JSON object.",
        "json_get_bool" => "```magic\nfn json_get_bool(obj: str, key: str) -> Result<bool, str>\n```\nExtract a boolean field from a JSON object.",
        "json_get_raw" => "```magic\nfn json_get_raw(obj: str, key: str) -> Result<str, str>\n```\nExtract the raw JSON slice for a field in a JSON object.",
        "json_array_items" => "```magic\nfn json_array_items(arr: str) -> Result<[str], str>\n```\nSplit a JSON array into raw JSON element strings.",
        "json_escape" => "```magic\nfn json_escape(s: str) -> str\n```\nEncode `s` as a quoted RFC-8259 JSON string literal.",
        "json_parse_str" => "```magic\nfn json_parse_str(raw: str) -> Result<str, str>\n```\nDecode and unescape a raw RFC-8259 JSON string literal.",
        "json_encode" => "```magic\nfn json_encode(val: T) -> str\n```\nSerialize a value (scalars, `str`, unit `enum`, `Option<T>`, `[T]`, `Map<str, V>`, or `struct` with optional `@json` field renames) to strict deterministic RFC-8259 JSON.",
        "json_decode" => "```magic\nfn json_decode<T>(s: str) -> Result<T, str>\n```\nParse strict RFC-8259 JSON into target type `T` with `@json` field renames, missing-field defaults, unit enum casing, and path-aware error diagnostics.",
        "sha256_bytes" => "```magic\nfn sha256_bytes(data: [u8]) -> [u8]\n```\nCompute the 32-byte raw SHA-256 digest of `data`.",
        "sha256_hex" => "```magic\nfn sha256_hex(s: str) -> str\n```\nCompute the 64-character lowercase hex SHA-256 digest of UTF-8 string `s`.",
        "hmac_sha256" => "```magic\nfn hmac_sha256(key: [u8], msg: [u8]) -> [u8]\n```\nCompute the 32-byte raw HMAC-SHA256 authentication tag.",
        "hmac_sha256_hex" => "```magic\nfn hmac_sha256_hex(key: str, msg: str) -> str\n```\nCompute the 64-character lowercase hex HMAC-SHA256 tag of UTF-8 `key` and `msg`.",
        "const_time_eq" => "```magic\nfn const_time_eq(a: str, b: str) -> bool\n```\nCompare two strings in constant time to prevent timing side-channels.",
        "hex_encode" => "```magic\nfn hex_encode(data: [u8]) -> str\n```\nEncode bytes as lowercase hexadecimal.",
        "hex_decode" => "```magic\nfn hex_decode(s: str) -> Result<[u8], str>\n```\nDecode a hexadecimal string into raw bytes.",
        "base64_encode" => "```magic\nfn base64_encode(data: [u8]) -> str\n```\nEncode bytes with standard RFC 4648 Base64 (`=` padded).",
        "base64_decode" => "```magic\nfn base64_decode(s: str) -> Result<[u8], str>\n```\nDecode a standard RFC 4648 Base64 string into raw bytes.",
        "base64url_encode" => "```magic\nfn base64url_encode(data: [u8]) -> str\n```\nEncode bytes with URL-safe RFC 4648 Base64 without `=` padding.",
        "base64url_decode" => "```magic\nfn base64url_decode(s: str) -> Result<[u8], str>\n```\nDecode an unpadded URL-safe RFC 4648 Base64 string into raw bytes.",
        "url_encode" => "```magic\nfn url_encode(s: str) -> str\n```\nPercent-encode a UTF-8 string per RFC 3986.",
        "url_decode" => "```magic\nfn url_decode(s: str) -> Result<str, str>\n```\nPercent-decode an RFC 3986 string and validate UTF-8.",
        "rand_bytes" => "```magic\nfn rand_bytes(n: i64) -> Result<[u8], str> needs { rand }\n```\nRead `n` (`0..=1048576`) cryptographically secure random bytes from the OS CSPRNG.",
        "rand_u64" => "```magic\nfn rand_u64() -> u64 needs { rand }\n```\nRead 8 cryptographically secure random bytes as `u64`.",
        "fs_mkdir_all" => "```magic\nfn fs_mkdir_all(path: str) -> Result<bool, str> needs { fs }\n```\nCreate a directory and all missing parent directories recursively.",
        "fs_list_dir" => "```magic\nfn fs_list_dir(path: str) -> Result<[str], str> needs { fs }\n```\nList directory entry names (excluding `.` and `..`) in deterministic sorted order.",
        "fs_is_dir" => "```magic\nfn fs_is_dir(path: str) -> bool needs { fs }\n```\nReturn `true` if `path` exists and is a directory.",
        "fs_stat_size" => "```magic\nfn fs_stat_size(path: str) -> Result<i64, str> needs { fs }\n```\nReturn the byte size of `path` via `stat` without opening a handle.",
        "fs_chmod" => "```magic\nfn fs_chmod(path: str, mode: i64) -> Result<bool, str> needs { fs }\n```\nChange POSIX permissions of `path` to `mode` (`0..=0o7777`).",
        "fs_create_private" => "```magic\nfn fs_create_private(path: str, data: [u8]) -> Result<i64, str> needs { fs }\n```\nAtomically create a `0600` temp file in the same directory, write `data`, `fsync`, and rename onto `path`.",
        "fs_write_atomic" => "```magic\nfn fs_write_atomic(path: str, data: [u8]) -> Result<i64, str> needs { fs }\n```\nAtomically write `data` to a `0644` temp file in the same directory, `fsync`, and rename onto `path`.",
        "exec_run" => "```magic\nfn exec_run(cmd: str, args: [str], stdin_text: str, timeout_ms: i64) -> Result<(i64, str, str), str> needs { exec }\n```\nSpawn `cmd` directly (no shell), feed `stdin_text`, capture `(exit_code, stdout, stderr)`, and enforce `timeout_ms` (> 0 kills with SIGKILL and returns `Err(\"timeout\")`).",
        "StrBuf" => "```magic\nStrBuf.new(cap: i64) -> StrBuf\n```\nGrowable UTF-8 string builder with `.push(...)` and `.to_str()`.",
        "Map" => "```magic\nMap<K, V>\n```\nHash map over hashable keys (`i8`..`u64`, `bool`, `str`, `Idx<T>`) with `.get(k)`, `.set(k, v)`, `.insert(k, v)`, `.add(k, delta)`, `.remove(k)`, `.contains(k)`, `.contains_key(k)`, `.is_empty()`, `.copy()`, sorted `.keys()`, and key-sorted `.values()`.",
        "Set" => "```magic\nSet<T>  |  Set.new()  |  Set<T>.new()\n```\nOpen-addressed hash set over hashable keys (`i8`..`u64`, `bool`, `str`, `Idx<T>`) with `.insert(v) -> bool`, `.contains(v) -> bool`, `.remove(v) -> bool`, `.len()`, `.is_empty()`, sorted `.items()`, `.copy()`, `for x in s`, and structural `==`/`!=`.",
        "Table" => "```magic\nTable<T>  |  Table.new()  |  Table<T>.new()\n```\nAppend-only contiguous growable typed slab storage returning compact 4-byte `Idx<T>` handles (`t.add(v) -> Idx<T>`, `t[idx] -> T`, `t[idx] = v`, `.len()`, `.is_empty()`, `.copy()`, `for item in t`, structural `==`/`!=`).",
        "Idx" => "```magic\nIdx<T>\n```\nCompact 4-byte (`u32`) typed index into `Table<T>`. Copyable, allowed inside recursive `enum`/`struct`, hashable as a `Map`/`Set` key, supports `==`/`!=` and `.raw() -> u32`.",
        "view" => "```magic\nfor item in xs.view(start, end) { ... }\n```\nLoop-only zero-copy subrange iteration over `[T]` with a single upfront bounds check and zero heap allocation; mutating `xs` inside the loop is statically rejected (`[cannot_mutate_viewed]`).",
        "raw" => "```magic\nfn Idx<T>.raw() -> u32\n```\nReturns the underlying 32-bit unsigned table index.",
        "is_empty" => "```magic\nfn .is_empty() -> bool\n```\nReturns `true` when the list, string, map, set, table, buffer, or pool has length `0`.",
        "copy" => "```magic\nfn .copy() -> Self\n```\nAllocates an independent shallow heap copy of a `[T]`, `Map<K, V>`, `Set<T>`, or `Table<T>` so mutations never alias the original.",
        "extend" => "```magic\nfn [T].extend(other: [T]) -> void\n```\nBulk-appends all elements of `other` into the list in place (safe for self-extension `xs.extend(xs)`).",
        "items" => "```magic\nfn Set<T>.items() -> [T]\n```\nReturns set elements in deterministic ascending sorted order.",
        "to_le_bytes" => "```magic\nfn .to_le_bytes() -> [u8]\n```\nEncodes `u32`, `u64`, `i32`, `i64`, `f32`, or `f64` as exact little-endian bytes.",
        "to_bits" => "```magic\nfn f32.to_bits() -> u32  |  fn f64.to_bits() -> u64\n```\nReturns the exact IEEE-754 bit pattern of a float.",
        "f32_from_bits" => "```magic\nfn f32_from_bits(bits: u32) -> f32\n```\nReinterprets a 32-bit IEEE-754 bit pattern as `f32`.",
        "f64_from_bits" => "```magic\nfn f64_from_bits(bits: u64) -> f64\n```\nReinterprets a 64-bit IEEE-754 bit pattern as `f64`.",
        "pop" => "```magic\nfn [T].pop() -> Option<T>\n```\nRemoves and returns `Some(last)` from a list, or `None` if empty.",
        "join" => "```magic\nfn [str].join(sep: str) -> str\n```\nJoins a list of strings with `sep` between elements.",
        "as_bytes" => "```magic\nfn str.as_bytes() -> [u8]\n```\nReturns a copy of the string's UTF-8 bytes as `[u8]`.",
        "parse_f64" => "```magic\nfn str.parse_f64() -> Option<f64>\n```\nParses a strict finite ASCII decimal/scientific float, returning `None` on invalid input, `NaN`, `inf`, or overflow.",
        "contains_key" => "```magic\nfn Map<K, V>.contains_key(k: K) -> bool\n```\nReturns `true` if `k` is present in the map (alias of `.contains(k)`).",
        "insert" => "```magic\nfn Map<K, V>.insert(k: K, v: V) -> void  |  fn Set<T>.insert(v: T) -> bool\n```\nInserts into a `Map` or single-probe inserts into a `Set` (returning `true` if newly inserted).",
        "values" => "```magic\nfn Map<K, V>.values() -> [V]\n```\nReturns map values in deterministic ascending key order matching `.keys()`.",
        "Pool" => "```magic\nPool<T>\n```\nGenerational arena pool returning `Id<T>` handles.",
        "Option" | "Some" | "None" => "```magic\nenum Option<T> { Some(T), None }\n```\nOptional value supporting `match` and `?` propagation.",
        "Result" | "Ok" | "Err" => "```magic\nenum Result<T, E> { Ok(T), Err(E) }\n```\nError-returning result supporting `match` and `?` propagation.",
        _ => return None,
    };
    Some(doc)
}

fn find_module_line(src: &str, name: &str) -> Option<(usize, usize, usize)> {
    for (idx, line) in src.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("module") {
            let after_ws = rest.trim_start();
            if after_ws.len() < rest.len() {
                let ident: String = after_ws.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                if ident == name {
                    if let Some((s, e)) = find_word_on_line(line, name) {
                        return Some((idx, s, e));
                    }
                }
            }
        }
    }
    None
}

fn has_module_named(items: &[ast::TopItem], name: &str) -> bool {
    for item in items {
        if let ast::TopItem::Module(mname, children, _) = item {
            if mname == name || has_module_named(children, name) {
                return true;
            }
        }
    }
    false
}

struct Server {
    docs: HashMap<String, String>,
    asts: HashMap<String, ast::Program>,
    aliases: HashMap<String, HashMap<String, modules::ModuleExportInfo>>,
    shutdown_requested: bool,
}

impl Server {
    fn new() -> Self {
        Self {
            docs: HashMap::new(),
            asts: HashMap::new(),
            aliases: HashMap::new(),
            shutdown_requested: false,
        }
    }

    fn analyze(&mut self, uri: &str, src: &str) -> Vec<Json> {
        let root_path = uri_to_path(uri);
        let loaded = match modules::load_program_for_lsp(root_path.as_deref(), src, &self.docs) {
            Ok(l) => l,
            Err(e) => {
                let line0 = extract_line_number(&e);
                return vec![make_diagnostic(src, line0, "parse_error", &e, None)];
            }
        };
        let mut combined = loaded.program;
        self.asts.insert(uri.to_string(), combined.clone());
        self.aliases.insert(uri.to_string(), loaded.root_aliases);

        if !loaded.import_errors.is_empty() {
            return loaded
                .import_errors
                .iter()
                .map(|(line, msg)| {
                    make_diagnostic(
                        src,
                        line.saturating_sub(1),
                        "import_error",
                        msg,
                        Some("verify the imported `.mg` file path or `magic.toml` dependency"),
                    )
                })
                .collect();
        }

        let expr_count = ast::assign_expr_ids(&mut combined);
        let (diags, type_info, concrete_prog) = check::check_program(&combined, expr_count);
        if !diags.is_empty() {
            return diags
                .iter()
                .map(|d| {
                    make_diagnostic(
                        src,
                        d.line.saturating_sub(1),
                        d.code,
                        &d.message,
                        d.hint.as_deref(),
                    )
                })
                .collect();
        }
        let mir_prog = mir::lower_program(&concrete_prog, &type_info);
        let region_diags = mir_regions::check(&mir_prog);
        region_diags
            .iter()
            .map(|d| {
                make_diagnostic(
                    src,
                    d.line.saturating_sub(1),
                    d.code,
                    &d.message,
                    d.hint.as_deref(),
                )
            })
            .collect()
    }

    fn publish_diagnostics(&self, writer: &mut impl Write, uri: &str, diagnostics: Vec<Json>) -> io::Result<()> {
        let notif = Json::Object(vec![
            ("jsonrpc".into(), Json::Str("2.0".into())),
            ("method".into(), Json::Str("textDocument/publishDiagnostics".into())),
            (
                "params".into(),
                Json::Object(vec![
                    ("uri".into(), Json::Str(uri.into())),
                    ("diagnostics".into(), Json::Array(diagnostics)),
                ]),
            ),
        ]);
        write_message(writer, &notif)
    }

    fn handle_hover(&self, uri: &str, line: usize, col: usize) -> Json {
        let Some(src) = self.docs.get(uri) else {
            return Json::Null;
        };
        let Some((word, start_col, end_col)) = ident_at_position(src, line, col) else {
            return Json::Null;
        };
        let mut markdown: Option<String> = None;
        if let Some(prog) = self.asts.get(uri) {
            if let Some(alias) = alias_before_ident(src, line, start_col) {
                if let Some(mod_info) = self.aliases.get(uri).and_then(|m| m.get(&alias)) {
                    if let Some((mangled, _)) = mod_info.funcs.get(&word) {
                        if let Some(f) = prog.funcs.iter().find(|f| &f.name == mangled) {
                            markdown = Some(format_func_hover(f, None));
                        } else if let Some(bh) = builtin_hover(mangled) {
                            markdown = Some(bh.to_string());
                        }
                    } else if let Some(mangled) = mod_info.structs.get(&word) {
                        if let Some(s) = prog.structs.iter().find(|s| &s.name == mangled) {
                            markdown = Some(format_struct_hover(s));
                        }
                    } else if let Some(mangled) = mod_info.enums.get(&word) {
                        if let Some(e) = prog.enums.iter().find(|e| &e.name == mangled) {
                            markdown = Some(format_enum_hover(e));
                        }
                    }
                }
            }
            if markdown.is_some() {
            } else if let Some(f) = prog.funcs.iter().rev().find(|f| f.name == word) {
                markdown = Some(format_func_hover(f, None));
            } else if let Some(s) = prog.structs.iter().rev().find(|s| s.name == word) {
                markdown = Some(format_struct_hover(s));
            } else if let Some(e) = prog.enums.iter().rev().find(|e| e.name == word) {
                markdown = Some(format_enum_hover(e));
            } else {
                'outer: for imp in prog.impls.iter().rev() {
                    for m in &imp.methods {
                        if m.name == word {
                            markdown = Some(format_func_hover(m, Some(&imp.struct_name)));
                            break 'outer;
                        }
                    }
                }
                if markdown.is_none() {
                    'enum_search: for e in prog.enums.iter().rev() {
                        for v in &e.variants {
                            if v.name == word {
                                let payload = if v.fields.is_empty() {
                                    String::new()
                                } else {
                                    let ts: Vec<String> = v.fields.iter().map(ast::Type::display).collect();
                                    format!("({})", ts.join(", "))
                                };
                                markdown = Some(format!("```magic\n{}.{}{payload}\n```", e.name, v.name));
                                break 'enum_search;
                            }
                        }
                    }
                }
            }
        }
        if markdown.is_none() && alias_before_ident(src, line, start_col).is_some() {
            markdown = match word.as_str() {
                "reserve" => Some("```magic\nfn Map<K, V>.reserve(self, total: i64) -> Result<bool, str>\n```\nReserve room for at least this many total entries on the VM and native targets."),
                "capacity" => Some("```magic\nfn Map<K, V>.capacity(self) -> i64\n```\nReturn the total number of entries that fit without growth on the VM and native targets."),
                _ => None,
            }.map(str::to_string);
        }
        if markdown.is_none() {
            markdown = builtin_hover(&word).map(str::to_string);
        }
        let Some(value) = markdown else {
            return Json::Null;
        };
        Json::Object(vec![
            (
                "contents".into(),
                Json::Object(vec![
                    ("kind".into(), Json::Str("markdown".into())),
                    ("value".into(), Json::Str(value)),
                ]),
            ),
            ("range".into(), make_range(line, start_col, end_col)),
        ])
    }

    fn location_for_line(&self, target_uri: &str, line1: usize, name: &str) -> Json {
        let line0 = line1.saturating_sub(1);
        let text_owned;
        let doc_text: Option<&str> = match self.docs.get(target_uri) {
            Some(s) => Some(s.as_str()),
            None => {
                text_owned = uri_to_path(target_uri).and_then(|p| fs::read_to_string(p).ok());
                text_owned.as_deref()
            }
        };
        let (s, e) = doc_text
            .and_then(|t| t.lines().nth(line0))
            .and_then(|l| find_word_on_line(l, name))
            .unwrap_or((0, name.len()));
        Json::Object(vec![
            ("uri".into(), Json::Str(target_uri.into())),
            ("range".into(), make_range(line0, s, e)),
        ])
    }

    fn handle_definition(&self, uri: &str, line: usize, col: usize) -> Json {
        let Some(src) = self.docs.get(uri) else {
            return Json::Null;
        };
        let Some((word, start_col, _)) = ident_at_position(src, line, col) else {
            return Json::Null;
        };
        let Some(prog) = self.asts.get(uri) else {
            return Json::Null;
        };
        let root_canon = uri_to_path(uri)
            .and_then(|p| fs::canonicalize(p).ok())
            .map(|p| p.to_string_lossy().to_string());

        if let Some(alias) = alias_before_ident(src, line, start_col) {
            if let Some(mod_info) = self.aliases.get(uri).and_then(|m| m.get(&alias)) {
                let target_uri = path_to_uri(Path::new(&mod_info.source_file));
                if let Some((mangled, _)) = mod_info.funcs.get(&word) {
                    if let Some(f) = prog.funcs.iter().find(|f| &f.name == mangled) {
                        return self.location_for_line(&target_uri, f.line, &word);
                    }
                }
                if let Some(mangled) = mod_info.structs.get(&word) {
                    if let Some(s) = prog.structs.iter().find(|s| &s.name == mangled) {
                        return self.location_for_line(&target_uri, s.line, &word);
                    }
                }
                if let Some(mangled) = mod_info.enums.get(&word) {
                    if let Some(e) = prog.enums.iter().find(|e| &e.name == mangled) {
                        return self.location_for_line(&target_uri, e.line, &word);
                    }
                }
            }
        }

        if let Some(f) = prog.funcs.iter().rev().find(|f| f.name == word) {
            let target_uri = match &f.source_file {
                Some(sf) if root_canon.as_deref() != Some(sf.as_str()) => path_to_uri(Path::new(sf)),
                _ => uri.to_string(),
            };
            return self.location_for_line(&target_uri, f.line, &f.name);
        }
        if let Some(s) = prog.structs.iter().rev().find(|s| s.name == word) {
            return self.location_for_line(uri, s.line, &s.name);
        }
        if let Some(e) = prog.enums.iter().rev().find(|e| e.name == word) {
            return self.location_for_line(uri, e.line, &e.name);
        }
        if has_module_named(&prog.items, &word) {
            if let Some((l, s, e)) = find_module_line(src, &word) {
                return Json::Object(vec![
                    ("uri".into(), Json::Str(uri.into())),
                    ("range".into(), make_range(l, s, e)),
                ]);
            }
        }
        for imp in prog.impls.iter().rev() {
            for m in &imp.methods {
                if m.name == word {
                    let target_uri = match &m.source_file {
                        Some(sf) if root_canon.as_deref() != Some(sf.as_str()) => path_to_uri(Path::new(sf)),
                        _ => uri.to_string(),
                    };
                    return self.location_for_line(&target_uri, m.line, &m.name);
                }
            }
        }
        for e in prog.enums.iter().rev() {
            if e.variants.iter().any(|v| v.name == word) {
                return self.location_for_line(uri, e.line, &e.name);
            }
        }
        Json::Null
    }

    fn handle_formatting(&self, uri: &str) -> Json {
        let Some(src) = self.docs.get(uri) else {
            return Json::Array(Vec::new());
        };
        let Ok(formatted) = fmt::format_source(src) else {
            return Json::Array(Vec::new());
        };
        if formatted == *src {
            return Json::Array(Vec::new());
        }
        let end_line = src.bytes().filter(|&b| b == b'\n').count();
        let last_line_str = src.rsplit_once('\n').map_or(src.as_str(), |(_, tail)| tail);
        let end_char = byte_to_utf16(last_line_str, last_line_str.len());
        let edit = Json::Object(vec![
            (
                "range".into(),
                Json::Object(vec![
                    (
                        "start".into(),
                        Json::Object(vec![
                            ("line".into(), Json::Int(0)),
                            ("character".into(), Json::Int(0)),
                        ]),
                    ),
                    (
                        "end".into(),
                        Json::Object(vec![
                            ("line".into(), Json::Int(end_line as i64)),
                            ("character".into(), Json::Int(end_char as i64)),
                        ]),
                    ),
                ]),
            ),
            ("newText".into(), Json::Str(formatted)),
        ]);
        Json::Array(vec![edit])
    }
}

fn respond_ok(writer: &mut impl Write, id: Json, result: Json) -> io::Result<()> {
    let resp = Json::Object(vec![
        ("jsonrpc".into(), Json::Str("2.0".into())),
        ("id".into(), id),
        ("result".into(), result),
    ]);
    write_message(writer, &resp)
}

fn respond_err(writer: &mut impl Write, id: Json, code: i64, message: &str) -> io::Result<()> {
    let resp = Json::Object(vec![
        ("jsonrpc".into(), Json::Str("2.0".into())),
        ("id".into(), id),
        (
            "error".into(),
            Json::Object(vec![
                ("code".into(), Json::Int(code)),
                ("message".into(), Json::Str(message.into())),
            ]),
        ),
    ]);
    write_message(writer, &resp)
}

pub fn run_stdio() -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut server = Server::new();

    loop {
        let raw = match read_message(&mut reader) {
            Ok(Some(msg)) => msg,
            Ok(None) => return if server.shutdown_requested { 0 } else { 1 },
            Err(_) => return 1,
        };
        let Ok(msg) = parse_json(&raw) else {
            continue;
        };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Json::as_str).unwrap_or("");
        let params = msg.get("params");

        let io_res = match method {
            "initialize" => {
                let result = Json::Object(vec![
                    (
                        "capabilities".into(),
                        Json::Object(vec![
                            ("textDocumentSync".into(), Json::Int(1)),
                            ("hoverProvider".into(), Json::Bool(true)),
                            ("definitionProvider".into(), Json::Bool(true)),
                            ("documentFormattingProvider".into(), Json::Bool(true)),
                        ]),
                    ),
                    (
                        "serverInfo".into(),
                        Json::Object(vec![
                            ("name".into(), Json::Str("magic-lsp".into())),
                            ("version".into(), Json::Str(env!("CARGO_PKG_VERSION").into())),
                        ]),
                    ),
                ]);
                match id {
                    Some(req_id) => respond_ok(&mut writer, req_id, result),
                    None => Ok(()),
                }
            }
            "initialized" => Ok(()),
            "shutdown" => {
                server.shutdown_requested = true;
                match id {
                    Some(req_id) => respond_ok(&mut writer, req_id, Json::Null),
                    None => Ok(()),
                }
            }
            "exit" => return if server.shutdown_requested { 0 } else { 1 },
            "textDocument/didOpen" => {
                if let Some(td) = params.and_then(|p| p.get("textDocument")) {
                    if let (Some(uri), Some(text)) = (
                        td.get("uri").and_then(Json::as_str),
                        td.get("text").and_then(Json::as_str),
                    ) {
                        server.docs.insert(uri.to_string(), text.to_string());
                        let diags = server.analyze(uri, text);
                        server.publish_diagnostics(&mut writer, uri, diags)
                    } else {
                        Ok(())
                    }
                } else {
                    Ok(())
                }
            }
            "textDocument/didChange" => {
                if let Some(p) = params {
                    let uri = p
                        .get("textDocument")
                        .and_then(|td| td.get("uri"))
                        .and_then(Json::as_str);
                    let new_text = p
                        .get("contentChanges")
                        .and_then(Json::as_array)
                        .and_then(|arr| arr.last())
                        .and_then(|c| c.get("text"))
                        .and_then(Json::as_str);
                    if let (Some(uri), Some(text)) = (uri, new_text) {
                        server.docs.insert(uri.to_string(), text.to_string());
                        let diags = server.analyze(uri, text);
                        server.publish_diagnostics(&mut writer, uri, diags)
                    } else {
                        Ok(())
                    }
                } else {
                    Ok(())
                }
            }
            "textDocument/didSave" => {
                if let Some(p) = params {
                    if let Some(uri) = p
                        .get("textDocument")
                        .and_then(|td| td.get("uri"))
                        .and_then(Json::as_str)
                    {
                        if let Some(text) = p.get("text").and_then(Json::as_str) {
                            server.docs.insert(uri.to_string(), text.to_string());
                        }
                        if let Some(text) = server.docs.get(uri).cloned() {
                            let diags = server.analyze(uri, &text);
                            server.publish_diagnostics(&mut writer, uri, diags)
                        } else {
                            Ok(())
                        }
                    } else {
                        Ok(())
                    }
                } else {
                    Ok(())
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|td| td.get("uri"))
                    .and_then(Json::as_str)
                {
                    server.docs.remove(uri);
                    server.asts.remove(uri);
                    server.aliases.remove(uri);
                    server.publish_diagnostics(&mut writer, uri, Vec::new())
                } else {
                    Ok(())
                }
            }
            "textDocument/hover" => {
                let res = params
                    .and_then(|p| {
                        let uri = p.get("textDocument")?.get("uri")?.as_str()?;
                        let pos = p.get("position")?;
                        let line = pos.get("line")?.as_usize()?;
                        let col = pos.get("character")?.as_usize()?;
                        Some(server.handle_hover(uri, line, col))
                    })
                    .unwrap_or(Json::Null);
                match id {
                    Some(req_id) => respond_ok(&mut writer, req_id, res),
                    None => Ok(()),
                }
            }
            "textDocument/definition" => {
                let res = params
                    .and_then(|p| {
                        let uri = p.get("textDocument")?.get("uri")?.as_str()?;
                        let pos = p.get("position")?;
                        let line = pos.get("line")?.as_usize()?;
                        let col = pos.get("character")?.as_usize()?;
                        Some(server.handle_definition(uri, line, col))
                    })
                    .unwrap_or(Json::Null);
                match id {
                    Some(req_id) => respond_ok(&mut writer, req_id, res),
                    None => Ok(()),
                }
            }
            "textDocument/formatting" => {
                let res = params
                    .and_then(|p| {
                        let uri = p.get("textDocument")?.get("uri")?.as_str()?;
                        Some(server.handle_formatting(uri))
                    })
                    .unwrap_or_else(|| Json::Array(Vec::new()));
                match id {
                    Some(req_id) => respond_ok(&mut writer, req_id, res),
                    None => Ok(()),
                }
            }
            _ => match id {
                Some(req_id) => respond_err(&mut writer, req_id, -32601, "Method not found"),
                None => Ok(()),
            },
        };
        if io_res.is_err() {
            return 1;
        }
    }
}
