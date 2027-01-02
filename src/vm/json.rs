use super::*;

const MAX_DEPTH: usize = 128;

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn skip_ws(s: &[u8], pos: &mut usize) {
    while *pos < s.len() && is_ws(s[*pos]) {
        *pos += 1;
    }
}

fn hex_val(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some((b - b'0') as u32),
        b'a'..=b'f' => Some((b - b'a' + 10) as u32),
        b'A'..=b'F' => Some((b - b'A' + 10) as u32),
        _ => None,
    }
}

fn parse_hex4(s: &[u8], pos: &mut usize) -> Option<u32> {
    if *pos + 4 > s.len() {
        return None;
    }
    let a = hex_val(s[*pos])?;
    let b = hex_val(s[*pos + 1])?;
    let c = hex_val(s[*pos + 2])?;
    let d = hex_val(s[*pos + 3])?;
    *pos += 4;
    Some((a << 12) | (b << 8) | (c << 4) | d)
}

fn scan_string(s: &[u8], pos: &mut usize, mut out: Option<&mut String>) -> bool {
    if *pos >= s.len() || s[*pos] != b'"' {
        return false;
    }
    *pos += 1;
    while *pos < s.len() {
        let b = s[*pos];
        if b == b'"' {
            *pos += 1;
            return true;
        }
        if b < 0x20 {
            return false;
        }
        if b == b'\\' {
            *pos += 1;
            if *pos >= s.len() {
                return false;
            }
            let esc = s[*pos];
            *pos += 1;
            let ch = match esc {
                b'"' => Some('"'),
                b'\\' => Some('\\'),
                b'/' => Some('/'),
                b'b' => Some('\x08'),
                b'f' => Some('\x0c'),
                b'n' => Some('\n'),
                b'r' => Some('\r'),
                b't' => Some('\t'),
                b'u' => {
                    let Some(u1) = parse_hex4(s, pos) else { return false };
                    let cp = if (0xD800..=0xDBFF).contains(&u1) {
                        if *pos + 2 > s.len() || s[*pos] != b'\\' || s[*pos + 1] != b'u' {
                            return false;
                        }
                        *pos += 2;
                        let Some(u2) = parse_hex4(s, pos) else { return false };
                        if !(0xDC00..=0xDFFF).contains(&u2) {
                            return false;
                        }
                        0x10000 + ((u1 - 0xD800) << 10) + (u2 - 0xDC00)
                    } else if (0xDC00..=0xDFFF).contains(&u1) {
                        return false;
                    } else {
                        u1
                    };
                    char::from_u32(cp)
                }
                _ => return false,
            };
            let Some(c) = ch else { return false };
            if let Some(buf) = out.as_deref_mut() {
                buf.push(c);
            }
        } else {
            let start = *pos;
            *pos += 1;
            while *pos < s.len() && s[*pos] >= 0x20 && s[*pos] != b'"' && s[*pos] != b'\\' {
                *pos += 1;
            }
            if let Some(buf) = out.as_deref_mut() {
                let Ok(seg) = std::str::from_utf8(&s[start..*pos]) else { return false };
                buf.push_str(seg);
            }
        }
    }
    false
}

fn scan_number(s: &[u8], pos: &mut usize) -> bool {
    if *pos < s.len() && s[*pos] == b'-' {
        *pos += 1;
    }
    if *pos >= s.len() {
        return false;
    }
    if s[*pos] == b'0' {
        *pos += 1;
    } else if matches!(s[*pos], b'1'..=b'9') {
        *pos += 1;
        while *pos < s.len() && s[*pos].is_ascii_digit() {
            *pos += 1;
        }
    } else {
        return false;
    }
    if *pos < s.len() && s[*pos] == b'.' {
        *pos += 1;
        if *pos >= s.len() || !s[*pos].is_ascii_digit() {
            return false;
        }
        while *pos < s.len() && s[*pos].is_ascii_digit() {
            *pos += 1;
        }
    }
    if *pos < s.len() && (s[*pos] == b'e' || s[*pos] == b'E') {
        *pos += 1;
        if *pos < s.len() && (s[*pos] == b'+' || s[*pos] == b'-') {
            *pos += 1;
        }
        if *pos >= s.len() || !s[*pos].is_ascii_digit() {
            return false;
        }
        while *pos < s.len() && s[*pos].is_ascii_digit() {
            *pos += 1;
        }
    }
    true
}

fn scan_value(s: &[u8], pos: &mut usize, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    skip_ws(s, pos);
    if *pos >= s.len() {
        return false;
    }
    match s[*pos] {
        b'"' => scan_string(s, pos, None),
        b'{' => {
            *pos += 1;
            skip_ws(s, pos);
            if *pos < s.len() && s[*pos] == b'}' {
                *pos += 1;
                return true;
            }
            loop {
                skip_ws(s, pos);
                if !scan_string(s, pos, None) {
                    return false;
                }
                skip_ws(s, pos);
                if *pos >= s.len() || s[*pos] != b':' {
                    return false;
                }
                *pos += 1;
                if !scan_value(s, pos, depth + 1) {
                    return false;
                }
                skip_ws(s, pos);
                if *pos >= s.len() {
                    return false;
                }
                if s[*pos] == b',' {
                    *pos += 1;
                } else if s[*pos] == b'}' {
                    *pos += 1;
                    return true;
                } else {
                    return false;
                }
            }
        }
        b'[' => {
            *pos += 1;
            skip_ws(s, pos);
            if *pos < s.len() && s[*pos] == b']' {
                *pos += 1;
                return true;
            }
            loop {
                if !scan_value(s, pos, depth + 1) {
                    return false;
                }
                skip_ws(s, pos);
                if *pos >= s.len() {
                    return false;
                }
                if s[*pos] == b',' {
                    *pos += 1;
                } else if s[*pos] == b']' {
                    *pos += 1;
                    return true;
                } else {
                    return false;
                }
            }
        }
        b't' => {
            if s[*pos..].starts_with(b"true") {
                *pos += 4;
                true
            } else {
                false
            }
        }
        b'f' => {
            if s[*pos..].starts_with(b"false") {
                *pos += 5;
                true
            } else {
                false
            }
        }
        b'n' => {
            if s[*pos..].starts_with(b"null") {
                *pos += 4;
                true
            } else {
                false
            }
        }
        b'-' | b'0'..=b'9' => scan_number(s, pos),
        _ => false,
    }
}

pub(super) fn is_valid(text: &str) -> bool {
    let s = text.as_bytes();
    let mut pos = 0;
    if !scan_value(s, &mut pos, 0) {
        return false;
    }
    skip_ws(s, &mut pos);
    pos == s.len()
}

fn find_field(obj: &str, key: &str) -> Result<(usize, usize), &'static str> {
    let s = obj.as_bytes();
    let mut pos = 0;
    skip_ws(s, &mut pos);
    if pos >= s.len() {
        return Err("invalid json");
    }
    if s[pos] != b'{' {
        return Err(if is_valid(obj) { "expected json object" } else { "invalid json" });
    }
    pos += 1;
    skip_ws(s, &mut pos);
    let mut found: Option<(usize, usize)> = None;
    if pos < s.len() && s[pos] == b'}' {
        pos += 1;
    } else {
        let mut kbuf = String::new();
        loop {
            skip_ws(s, &mut pos);
            kbuf.clear();
            if !scan_string(s, &mut pos, Some(&mut kbuf)) {
                return Err("invalid json");
            }
            skip_ws(s, &mut pos);
            if pos >= s.len() || s[pos] != b':' {
                return Err("invalid json");
            }
            pos += 1;
            skip_ws(s, &mut pos);
            let val_start = pos;
            if !scan_value(s, &mut pos, 1) {
                return Err("invalid json");
            }
            let val_end = pos;
            if kbuf == key {
                found = Some((val_start, val_end));
            }
            skip_ws(s, &mut pos);
            if pos >= s.len() {
                return Err("invalid json");
            }
            if s[pos] == b',' {
                pos += 1;
            } else if s[pos] == b'}' {
                pos += 1;
                break;
            } else {
                return Err("invalid json");
            }
        }
    }
    skip_ws(s, &mut pos);
    if pos != s.len() {
        return Err("invalid json");
    }
    found.ok_or("missing key")
}

pub(super) fn get_str(obj: &str, key: &str, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    let (start, end) = match find_field(obj, key) {
        Ok(span) => span,
        Err(msg) => return Ok(Val::Err(Box::new(Val::Str(msg.into())))),
    };
    let s = &obj.as_bytes()[start..end];
    if s.first() != Some(&b'"') {
        return Ok(Val::Err(Box::new(Val::Str("expected string".into()))));
    }
    let mut out = String::new();
    let mut pos = 0;
    if !scan_string(s, &mut pos, Some(&mut out)) || pos != s.len() {
        return Ok(Val::Err(Box::new(Val::Str("invalid json".into()))));
    }
    rt.charge_heap(out.len())?;
    Ok(Val::Ok(Box::new(Val::Str(out.into()))))
}

fn parse_i64_token(s: &[u8]) -> Option<i64> {
    if s.is_empty() {
        return None;
    }
    let (neg, digits) = if s[0] == b'-' { (true, &s[1..]) } else { (false, s) };
    if digits.is_empty() {
        return None;
    }
    if digits[0] == b'0' && digits.len() > 1 {
        return None;
    }
    let limit: u64 = if neg { 9223372036854775808 } else { 9223372036854775807 };
    let mut acc: u64 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        let d = (b - b'0') as u64;
        if acc > limit / 10 || (acc == limit / 10 && d > limit % 10) {
            return None;
        }
        acc = acc * 10 + d;
    }
    if neg {
        if acc == 9223372036854775808 {
            Some(i64::MIN)
        } else {
            Some(-(acc as i64))
        }
    } else {
        Some(acc as i64)
    }
}

pub(super) fn get_i64(obj: &str, key: &str) -> Val {
    let (start, end) = match find_field(obj, key) {
        Ok(span) => span,
        Err(msg) => return Val::Err(Box::new(Val::Str(msg.into()))),
    };
    match parse_i64_token(&obj.as_bytes()[start..end]) {
        Some(n) => Val::Ok(Box::new(Val::Int(n))),
        None => Val::Err(Box::new(Val::Str("expected i64".into()))),
    }
}

pub(super) fn get_bool(obj: &str, key: &str) -> Val {
    let (start, end) = match find_field(obj, key) {
        Ok(span) => span,
        Err(msg) => return Val::Err(Box::new(Val::Str(msg.into()))),
    };
    match &obj[start..end] {
        "true" => Val::Ok(Box::new(Val::Bool(true))),
        "false" => Val::Ok(Box::new(Val::Bool(false))),
        _ => Val::Err(Box::new(Val::Str("expected bool".into()))),
    }
}

pub(super) fn get_raw(obj: &str, key: &str, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    let (start, end) = match find_field(obj, key) {
        Ok(span) => span,
        Err(msg) => return Ok(Val::Err(Box::new(Val::Str(msg.into())))),
    };
    let slice = &obj[start..end];
    rt.charge_heap(slice.len())?;
    Ok(Val::Ok(Box::new(Val::Str(slice.into()))))
}

pub(super) fn array_items(arr: &str, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    let s = arr.as_bytes();
    let mut pos = 0;
    skip_ws(s, &mut pos);
    if pos >= s.len() {
        return Ok(Val::Err(Box::new(Val::Str("invalid json".into()))));
    }
    if s[pos] != b'[' {
        let msg = if is_valid(arr) { "expected json array" } else { "invalid json" };
        return Ok(Val::Err(Box::new(Val::Str(msg.into()))));
    }
    pos += 1;
    skip_ws(s, &mut pos);
    let mut spans: Vec<(usize, usize)> = Vec::new();
    if pos < s.len() && s[pos] == b']' {
        pos += 1;
    } else {
        loop {
            skip_ws(s, &mut pos);
            let start = pos;
            if !scan_value(s, &mut pos, 1) {
                return Ok(Val::Err(Box::new(Val::Str("invalid json".into()))));
            }
            spans.push((start, pos));
            skip_ws(s, &mut pos);
            if pos >= s.len() {
                return Ok(Val::Err(Box::new(Val::Str("invalid json".into()))));
            }
            if s[pos] == b',' {
                pos += 1;
            } else if s[pos] == b']' {
                pos += 1;
                break;
            } else {
                return Ok(Val::Err(Box::new(Val::Str("invalid json".into()))));
            }
        }
    }
    skip_ws(s, &mut pos);
    if pos != s.len() {
        return Ok(Val::Err(Box::new(Val::Str("invalid json".into()))));
    }
    let mut items = reserve_values(spans.len())?;
    rt.charge_heap(spans.len() * size_of::<Val>())?;
    for (start, end) in spans {
        let part = &arr[start..end];
        rt.charge_heap(part.len())?;
        items.push(Val::Str(part.into()));
    }
    Ok(Val::Ok(Box::new(Val::List(Arc::new(Mutex::new(items))))))
}

pub(super) fn escape(input: &str, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    let fixed = String::from_utf8(escape_bytes(input.as_bytes())).unwrap_or_default();
    rt.charge_heap(fixed.len())?;
    Ok(Val::Str(fixed.into()))
}

fn escape_bytes(input: &[u8]) -> Vec<u8> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = Vec::with_capacity(input.len() + 2);
    out.push(b'"');
    for &b in input {
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0C => out.extend_from_slice(b"\\f"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            c if c < 0x20 => {
                out.extend_from_slice(b"\\u00");
                out.push(HEX[(c >> 4) as usize]);
                out.push(HEX[(c & 0x0f) as usize]);
            }
            c => out.push(c),
        }
    }
    out.push(b'"');
    out
}

pub(super) fn parse_str(raw: &str, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    let s = raw.as_bytes();
    let mut pos = 0;
    skip_ws(s, &mut pos);
    if pos >= s.len() {
        return Ok(Val::Err(Box::new(Val::Str("invalid json".into()))));
    }
    if s[pos] != b'"' {
        let msg = if is_valid(raw) { "expected string" } else { "invalid json" };
        return Ok(Val::Err(Box::new(Val::Str(msg.into()))));
    }
    let mut out = String::new();
    if !scan_string(s, &mut pos, Some(&mut out)) {
        return Ok(Val::Err(Box::new(Val::Str("invalid json".into()))));
    }
    skip_ws(s, &mut pos);
    if pos != s.len() {
        return Ok(Val::Err(Box::new(Val::Str("invalid json".into()))));
    }
    rt.charge_heap(out.len())?;
    Ok(Val::Ok(Box::new(Val::Str(out.into()))))
}

fn push_escaped_str(input: &str, out: &mut String) {
    let escaped = escape_bytes(input.as_bytes());
    if let Ok(s) = std::str::from_utf8(&escaped) {
        out.push_str(s);
    }
}

fn encode_value(
    val: &Val,
    ty: &Type,
    structs: &HashMap<String, Vec<VmJsonField>>,
    enums: &HashMap<String, (usize, Vec<String>)>,
    arena: &mut super::Arena,
    out: &mut String,
    depth: usize,
) -> Result<(), RuntimeTrap> {
    if depth > MAX_DEPTH {
        return Err(RuntimeTrap::error("json depth limit exceeded"));
    }
    match ty {
        Type::I8 | Type::I16 | Type::I32 | Type::I64 => {
            out.push_str(&val.as_i64()?.to_string());
        }
        Type::U8 | Type::U16 | Type::U32 | Type::U64 => {
            let n = match val {
                Val::U8(v) => *v as u64,
                Val::U16(v) => *v as u64,
                Val::U32(v) => *v as u64,
                Val::U64(v) => *v,
                other => other.as_i64()? as u64,
            };
            out.push_str(&n.to_string());
        }
        Type::F32 => {
            let x = match val {
                Val::F32(v) => *v,
                Val::F64(v) => *v as f32,
                _ => return Err(RuntimeTrap::error("expected f32")),
            };
            if x.is_finite() {
                out.push_str(&x.to_string());
            } else {
                out.push_str("null");
            }
        }
        Type::F64 => {
            let x = match val {
                Val::F64(v) => *v,
                Val::F32(v) => *v as f64,
                _ => return Err(RuntimeTrap::error("expected f64")),
            };
            if x.is_finite() {
                out.push_str(&x.to_string());
            } else {
                out.push_str("null");
            }
        }
        Type::Bool => {
            out.push_str(if val.as_bool()? { "true" } else { "false" });
        }
        Type::Str => {
            push_escaped_str(val.as_str()?, out);
        }
        Type::Enum(name) => {
            let Val::Enum(_, vi, _) = val else {
                return Err(RuntimeTrap::error("expected enum"));
            };
            let Some((_, variants)) = enums.get(name.as_str()) else {
                return Err(RuntimeTrap::error("unknown enum"));
            };
            let Some(vname) = variants.get(*vi) else {
                return Err(RuntimeTrap::error("invalid enum variant"));
            };
            push_escaped_str(vname, out);
        }
        Type::Option(inner) => match val {
            Val::None => out.push_str("null"),
            Val::Some(v) => encode_value(v, inner, structs, enums, arena, out, depth + 1)?,
            _ => return Err(RuntimeTrap::error("expected Option")),
        },
        Type::List(inner) => {
            let elems = match val {
                Val::List(items) => items.lock().unwrap().clone(),
                Val::BoolList(items) => items.lock().unwrap().iter().copied().map(Val::Bool).collect(),
                Val::ArenaList(list) => {
                    let len = list.len(arena);
                    let mut values = Vec::with_capacity(len);
                    for i in 0..len {
                        values.push(arena.list_get(list, i as i64)?);
                    }
                    values
                }
                _ => return Err(RuntimeTrap::error("expected list")),
            };
            out.push('[');
            for (i, item) in elems.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                encode_value(item, inner, structs, enums, arena, out, depth + 1)?;
            }
            out.push(']');
        }
        Type::Map(_, vty) => {
            let Val::Map(map) = val else {
                return Err(RuntimeTrap::error("expected map"));
            };
            let entries: Vec<(MapKey, Val)> = map
                .lock()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let MapKey::Str(ks) = k else {
                    return Err(RuntimeTrap::error("expected string map key"));
                };
                push_escaped_str(ks, out);
                out.push(':');
                encode_value(v, vty, structs, enums, arena, out, depth + 1)?;
            }
            out.push('}');
        }
        Type::Struct(name) => {
            let Val::Struct(fields) = val else {
                return Err(RuntimeTrap::error("expected struct"));
            };
            let Some(defs) = structs.get(name.as_str()) else {
                return Err(RuntimeTrap::error("unknown struct"));
            };
            out.push('{');
            for (i, fdef) in defs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                push_escaped_str(&fdef.wire_name, out);
                out.push(':');
                let fval = fields
                    .values
                    .get(i)
                    .ok_or_else(|| RuntimeTrap::error("missing struct field"))?;
                encode_value(fval, &fdef.ty, structs, enums, arena, out, depth + 1)?;
            }
            out.push('}');
        }
        _ => return Err(RuntimeTrap::error("unsupported type for json_encode")),
    }
    Ok(())
}

pub(super) fn encode(
    val: &Val,
    ty: &Type,
    structs: &HashMap<String, Vec<VmJsonField>>,
    enums: &HashMap<String, (usize, Vec<String>)>,
    rt: &mut RuntimeCtx,
) -> Result<Val, RuntimeTrap> {
    let mut out = String::new();
    encode_value(val, ty, structs, enums, &mut rt.arena, &mut out, 0)?;
    rt.charge_heap(out.len())?;
    Ok(Val::Str(out.into()))
}

fn fmt_path_err(path: &str, msg: &str) -> String {
    if path.is_empty() {
        msg.to_string()
    } else {
        format!("{path}: {msg}")
    }
}

fn materialize_default(def: &MirJsonDefault, ty: &Type, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    match def {
        MirJsonDefault::Int(n) => Ok(match ty {
            Type::I8 => Val::I8(*n as i8),
            Type::I16 => Val::I16(*n as i16),
            Type::I32 => Val::I32(*n as i32),
            Type::I64 => Val::Int(*n as i64),
            Type::U8 => Val::U8(*n as u8),
            Type::U16 => Val::U16(*n as u16),
            Type::U32 => Val::U32(*n as u32),
            Type::U64 => Val::U64(*n as u64),
            Type::F32 => Val::F32(*n as f32),
            Type::F64 => Val::F64(*n as f64),
            _ => Val::Int(*n as i64),
        }),
        MirJsonDefault::Float(x) => Ok(if *ty == Type::F32 {
            Val::F32(*x as f32)
        } else {
            Val::F64(*x)
        }),
        MirJsonDefault::Bool(b) => Ok(Val::Bool(*b)),
        MirJsonDefault::Str(s) => {
            rt.charge_heap(s.len())?;
            Ok(Val::Str(s.as_str().into()))
        }
        MirJsonDefault::Enum(ei, vi) => {
            let fields = rt.fields(Vec::new())?;
            Ok(Val::Enum(*ei, *vi, fields))
        }
        MirJsonDefault::None => Ok(Val::None),
        MirJsonDefault::Some(inner_def) => {
            let inner_ty = match ty {
                Type::Option(t) => t.as_ref(),
                _ => ty,
            };
            let v = materialize_default(inner_def, inner_ty, rt)?;
            Ok(Val::Some(Box::new(v)))
        }
        MirJsonDefault::List(items) => {
            let inner_ty = match ty {
                Type::List(t) => t.as_ref(),
                _ => ty,
            };
            let mut vals = Vec::with_capacity(items.len());
            for item in items {
                let v = materialize_default(item, inner_ty, rt)?;
                rt.charge_heap(size_of::<Val>())?;
                vals.push(v);
            }
            Ok(Val::List(Arc::new(Mutex::new(vals))))
        }
        MirJsonDefault::Map(entries) => {
            let vty = match ty {
                Type::Map(_, v) => v.as_ref(),
                _ => ty,
            };
            let mut map = VmMap::new();
            for (k, v_def) in entries {
                let v = materialize_default(v_def, vty, rt)?;
                rt.charge_heap(k.len() + size_of::<Val>())?;
                map.insert(MapKey::Str(k.as_str().into()), v);
            }
            Ok(Val::Map(Arc::new(Mutex::new(map))))
        }
    }
}

fn parse_u64_token(s: &[u8]) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    if s[0] == b'0' && s.len() > 1 {
        return None;
    }
    let mut acc: u64 = 0;
    for &b in s {
        if !b.is_ascii_digit() {
            return None;
        }
        let d = (b - b'0') as u64;
        if acc > u64::MAX / 10 || (acc == u64::MAX / 10 && d > u64::MAX % 10) {
            return None;
        }
        acc = acc * 10 + d;
    }
    Some(acc)
}

fn decode_value(
    s: &[u8],
    pos: &mut usize,
    ty: &Type,
    m: &Arc<BytecodeModule>,
    allow_io: bool,
    rt: &mut RuntimeCtx,
    path: &mut String,
    depth: usize,
) -> Result<Result<Val, String>, RuntimeTrap> {
    if depth > MAX_DEPTH {
        return Ok(Err(fmt_path_err(path, "json depth limit exceeded")));
    }
    skip_ws(s, pos);
    if *pos >= s.len() {
        return Ok(Err(fmt_path_err(path, "invalid json")));
    }
    match ty {
        Type::Option(inner) => {
            if s[*pos..].starts_with(b"null") {
                *pos += 4;
                return Ok(Ok(Val::None));
            }
            match decode_value(s, pos, inner, m, allow_io, rt, path, depth + 1)? {
                Ok(v) => Ok(Ok(Val::Some(Box::new(v)))),
                Err(e) => Ok(Err(e)),
            }
        }
        Type::Bool => {
            if s[*pos..].starts_with(b"true") {
                *pos += 4;
                Ok(Ok(Val::Bool(true)))
            } else if s[*pos..].starts_with(b"false") {
                *pos += 5;
                Ok(Ok(Val::Bool(false)))
            } else {
                let mut probe = *pos;
                if scan_value(s, &mut probe, depth) {
                    Ok(Err(fmt_path_err(path, "expected bool")))
                } else {
                    Ok(Err(fmt_path_err(path, "invalid json")))
                }
            }
        }
        Type::Str => {
            if s[*pos] != b'"' {
                let mut probe = *pos;
                if scan_value(s, &mut probe, depth) {
                    return Ok(Err(fmt_path_err(path, "expected string")));
                }
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            let mut out = String::new();
            if !scan_string(s, pos, Some(&mut out)) {
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            rt.charge_heap(out.len())?;
            Ok(Ok(Val::Str(out.into())))
        }
        Type::Enum(name) => {
            let Some((ei, variants)) = m.json_enums.get(name.as_str()) else {
                return Ok(Err(fmt_path_err(path, "unknown enum")));
            };
            if s[*pos] != b'"' {
                let mut probe = *pos;
                if scan_value(s, &mut probe, depth) {
                    return Ok(Err(fmt_path_err(path, "expected string")));
                }
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            let mut out = String::new();
            if !scan_string(s, pos, Some(&mut out)) {
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            if let Some(vi) = variants.iter().position(|v| v == &out) {
                let fields = rt.fields(Vec::new())?;
                Ok(Ok(Val::Enum(*ei, vi, fields)))
            } else {
                Ok(Err(fmt_path_err(path, &format!("unknown enum variant '{out}'"))))
            }
        }
        Type::I8 | Type::I16 | Type::I32 | Type::I64 => {
            let start = *pos;
            if !scan_number(s, pos) {
                let mut probe = start;
                if scan_value(s, &mut probe, depth) {
                    return Ok(Err(fmt_path_err(path, "expected integer")));
                }
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            let Some(n) = parse_i64_token(&s[start..*pos]) else {
                return Ok(Err(fmt_path_err(path, "expected integer")));
            };
            let v = match ty {
                Type::I8 => {
                    if n < i8::MIN as i64 || n > i8::MAX as i64 {
                        return Ok(Err(fmt_path_err(path, "integer out of range")));
                    }
                    Val::I8(n as i8)
                }
                Type::I16 => {
                    if n < i16::MIN as i64 || n > i16::MAX as i64 {
                        return Ok(Err(fmt_path_err(path, "integer out of range")));
                    }
                    Val::I16(n as i16)
                }
                Type::I32 => {
                    if n < i32::MIN as i64 || n > i32::MAX as i64 {
                        return Ok(Err(fmt_path_err(path, "integer out of range")));
                    }
                    Val::I32(n as i32)
                }
                _ => Val::Int(n),
            };
            Ok(Ok(v))
        }
        Type::U8 | Type::U16 | Type::U32 | Type::U64 => {
            let start = *pos;
            if !scan_number(s, pos) {
                let mut probe = start;
                if scan_value(s, &mut probe, depth) {
                    return Ok(Err(fmt_path_err(path, "expected unsigned integer")));
                }
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            let Some(n) = parse_u64_token(&s[start..*pos]) else {
                return Ok(Err(fmt_path_err(path, "expected unsigned integer")));
            };
            let v = match ty {
                Type::U8 => {
                    if n > u8::MAX as u64 {
                        return Ok(Err(fmt_path_err(path, "integer out of range")));
                    }
                    Val::U8(n as u8)
                }
                Type::U16 => {
                    if n > u16::MAX as u64 {
                        return Ok(Err(fmt_path_err(path, "integer out of range")));
                    }
                    Val::U16(n as u16)
                }
                Type::U32 => {
                    if n > u32::MAX as u64 {
                        return Ok(Err(fmt_path_err(path, "integer out of range")));
                    }
                    Val::U32(n as u32)
                }
                _ => Val::U64(n),
            };
            Ok(Ok(v))
        }
        Type::F32 | Type::F64 => {
            let start = *pos;
            if !scan_number(s, pos) {
                let mut probe = start;
                if scan_value(s, &mut probe, depth) {
                    return Ok(Err(fmt_path_err(path, "expected number")));
                }
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            let Ok(tok) = std::str::from_utf8(&s[start..*pos]) else {
                return Ok(Err(fmt_path_err(path, "invalid json")));
            };
            let Ok(x) = tok.parse::<f64>() else {
                return Ok(Err(fmt_path_err(path, "expected number")));
            };
            if !x.is_finite() {
                return Ok(Err(fmt_path_err(path, "number out of range")));
            }
            if *ty == Type::F32 {
                let f = x as f32;
                if !f.is_finite() {
                    return Ok(Err(fmt_path_err(path, "number out of range")));
                }
                Ok(Ok(Val::F32(f)))
            } else {
                Ok(Ok(Val::F64(x)))
            }
        }
        Type::List(inner) => {
            if s[*pos] != b'[' {
                let mut probe = *pos;
                if scan_value(s, &mut probe, depth) {
                    return Ok(Err(fmt_path_err(path, "expected json array")));
                }
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            *pos += 1;
            skip_ws(s, pos);
            let mut items: Vec<Val> = Vec::new();
            if *pos < s.len() && s[*pos] == b']' {
                *pos += 1;
            } else {
                loop {
                    let idx = items.len();
                    let mark = path.len();
                    let _ = std::fmt::Write::write_fmt(path, format_args!("[{idx}]"));
                    let res = decode_value(s, pos, inner, m, allow_io, rt, path, depth + 1)?;
                    path.truncate(mark);
                    let elem = match res {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    rt.charge_heap(size_of::<Val>())?;
                    items.push(elem);
                    skip_ws(s, pos);
                    if *pos >= s.len() {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                    if s[*pos] == b',' {
                        *pos += 1;
                    } else if s[*pos] == b']' {
                        *pos += 1;
                        break;
                    } else {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                }
            }
            Ok(Ok(Val::List(Arc::new(Mutex::new(items)))))
        }
        Type::Map(_, vty) => {
            if s[*pos] != b'{' {
                let mut probe = *pos;
                if scan_value(s, &mut probe, depth) {
                    return Ok(Err(fmt_path_err(path, "expected json object")));
                }
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            *pos += 1;
            skip_ws(s, pos);
            let mut map: VmMap = VmMap::new();
            if *pos < s.len() && s[*pos] == b'}' {
                *pos += 1;
            } else {
                let mut kbuf = String::new();
                loop {
                    skip_ws(s, pos);
                    kbuf.clear();
                    if !scan_string(s, pos, Some(&mut kbuf)) {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                    skip_ws(s, pos);
                    if *pos >= s.len() || s[*pos] != b':' {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                    *pos += 1;
                    let mark = path.len();
                    if mark > 0 {
                        path.push('.');
                    }
                    path.push_str(&kbuf);
                    let res = decode_value(s, pos, vty, m, allow_io, rt, path, depth + 1)?;
                    path.truncate(mark);
                    let val = match res {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    rt.charge_heap(kbuf.len() + size_of::<Val>())?;
                    map.insert(MapKey::Str(kbuf.as_str().into()), val);
                    skip_ws(s, pos);
                    if *pos >= s.len() {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                    if s[*pos] == b',' {
                        *pos += 1;
                    } else if s[*pos] == b'}' {
                        *pos += 1;
                        break;
                    } else {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                }
            }
            Ok(Ok(Val::Map(Arc::new(Mutex::new(map)))))
        }
        Type::Struct(name) => {
            let Some(defs) = m.json_structs.get(name.as_str()) else {
                return Ok(Err(fmt_path_err(path, "unknown struct")));
            };
            if s[*pos] != b'{' {
                let mut probe = *pos;
                if scan_value(s, &mut probe, depth) {
                    return Ok(Err(fmt_path_err(path, "expected json object")));
                }
                return Ok(Err(fmt_path_err(path, "invalid json")));
            }
            *pos += 1;
            skip_ws(s, pos);
            let mut slots: Vec<Option<Val>> = vec![None; defs.len()];
            if *pos < s.len() && s[*pos] == b'}' {
                *pos += 1;
            } else {
                let mut kbuf = String::new();
                loop {
                    skip_ws(s, pos);
                    kbuf.clear();
                    if !scan_string(s, pos, Some(&mut kbuf)) {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                    skip_ws(s, pos);
                    if *pos >= s.len() || s[*pos] != b':' {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                    *pos += 1;
                    if let Some(idx) = defs.iter().position(|f| f.wire_name == kbuf) {
                        let mark = path.len();
                        if mark > 0 {
                            path.push('.');
                        }
                        path.push_str(&defs[idx].wire_name);
                        let res = decode_value(s, pos, &defs[idx].ty, m, allow_io, rt, path, depth + 1)?;
                        path.truncate(mark);
                        let val = match res {
                            Ok(v) => v,
                            Err(e) => return Ok(Err(e)),
                        };
                        slots[idx] = Some(val);
                    } else if !scan_value(s, pos, depth + 1) {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                    skip_ws(s, pos);
                    if *pos >= s.len() {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                    if s[*pos] == b',' {
                        *pos += 1;
                    } else if s[*pos] == b'}' {
                        *pos += 1;
                        break;
                    } else {
                        return Ok(Err(fmt_path_err(path, "invalid json")));
                    }
                }
            }
            let mut values = Vec::with_capacity(defs.len());
            for (idx, fdef) in defs.iter().enumerate() {
                if let Some(v) = slots[idx].take() {
                    values.push(v);
                } else if let Some(ref def_val) = fdef.default {
                    values.push(materialize_default(def_val, &fdef.ty, rt)?);
                } else if matches!(fdef.ty, Type::Option(_)) {
                    values.push(Val::None);
                } else {
                    let mark = path.len();
                    if mark > 0 {
                        path.push('.');
                    }
                    path.push_str(&fdef.wire_name);
                    let msg = fmt_path_err(path, "missing required field");
                    path.truncate(mark);
                    return Ok(Err(msg));
                }
            }
            let fields = rt.fields(values)?;
            let val = Val::Struct(fields);
            if let Some(&fi) = m.json_struct_invs.get(name.as_str()) {
                let ok = super::exec_func_ctx(m, fi, &[val.clone()], allow_io, rt);
                if let Some(trap) = rt.trap.take() {
                    return Err(trap);
                }
                if !matches!(ok, Val::Bool(true)) {
                    return Ok(Err(fmt_path_err(path, &format!("invariant violated for {name}"))));
                }
            }
            Ok(Ok(val))
        }
        _ => Ok(Err(fmt_path_err(path, "unsupported type for json_decode"))),
    }
}

pub(super) fn decode(
    input: &str,
    ty: &Type,
    m: &Arc<BytecodeModule>,
    allow_io: bool,
    rt: &mut RuntimeCtx,
) -> Result<Val, RuntimeTrap> {
    let s = input.as_bytes();
    let mut pos = 0;
    let mut path = String::new();
    match decode_value(s, &mut pos, ty, m, allow_io, rt, &mut path, 0)? {
        Ok(v) => {
            skip_ws(s, &mut pos);
            if pos != s.len() {
                Ok(Val::Err(Box::new(Val::Str("invalid json".into()))))
            } else {
                Ok(Val::Ok(Box::new(v)))
            }
        }
        Err(msg) => {
            rt.charge_heap(msg.len())?;
            Ok(Val::Err(Box::new(Val::Str(msg.into()))))
        }
    }
}
