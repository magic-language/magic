use std::collections::HashSet;

use crate::ast::*;
use crate::lexer::{self, LexInterpPart, TokKind, Token};

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    shr_splits: Vec<usize>,
    block_spans: Vec<(usize, usize)>,
    block_stack: Vec<usize>,
    in_lock_target: bool,
    in_match_arrow_stmt: bool,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            shr_splits: Vec::new(),
            block_spans: Vec::new(),
            block_stack: Vec::new(),
            in_lock_target: false,
            in_match_arrow_stmt: false,
        }
    }

    pub fn into_block_spans(self) -> Vec<(usize, usize)> {
        self.block_spans
    }

    fn peek(&self) -> &TokKind {
        &self.tokens[self.pos].kind
    }

    fn peek_after_newlines(&self) -> &TokKind {
        let mut i = self.pos;
        while self.tokens.get(i).is_some_and(|t| t.kind == TokKind::Newline) {
            i += 1;
        }
        self.tokens.get(i).map(|t| &t.kind).unwrap_or(&TokKind::Eof)
    }

    fn is_gt(&self) -> bool {
        matches!(self.peek(), TokKind::Gt | TokKind::Shr)
    }

    fn expect_gt(&mut self) -> Result<(), String> {
        match self.peek() {
            TokKind::Gt => {
                self.bump();
                Ok(())
            }
            TokKind::Shr => {
                self.tokens[self.pos].kind = TokKind::Gt;
                self.shr_splits.push(self.pos);
                Ok(())
            }
            _ => Err(format!("line {}: expected {:?}, found {:?}", self.line(), TokKind::Gt, self.peek())),
        }
    }

    fn restore_splits(&mut self, saved_pos: usize, saved_splits: usize) {
        while self.shr_splits.len() > saved_splits {
            let idx = self.shr_splits.pop().unwrap();
            self.tokens[idx].kind = TokKind::Shr;
        }
        self.pos = saved_pos;
    }

    fn line(&self) -> usize {
        self.tokens[self.pos].line
    }

    fn bump(&mut self) -> Token {
        let t = self.tokens[self.pos].clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn expect(&mut self, want: TokKind) -> Result<(), String> {
        if *self.peek() == want {
            self.bump();
            Ok(())
        } else {
            Err(format!("line {}: expected {:?}, found {:?}", self.line(), want, self.peek()))
        }
    }

    fn skip_newlines(&mut self) {
        while *self.peek() == TokKind::Newline {
            self.bump();
        }
    }

    fn open_block_impl(&mut self, track: bool) -> Result<(), String> {
        self.skip_newlines();
        match self.peek() {
            TokKind::LBrace => {
                let open_line = self.line();
                self.bump();
                self.skip_newlines();
                if track {
                    let idx = self.block_spans.len();
                    self.block_spans.push((open_line, open_line));
                    self.block_stack.push(idx);
                }
                Ok(())
            }
            _ => Err(format!("line {}: expected `{{` to start a block", self.line())),
        }
    }

    fn open_block(&mut self) -> Result<(), String> {
        self.open_block_impl(true)
    }

    fn open_untracked_block(&mut self) -> Result<(), String> {
        self.open_block_impl(false)
    }

    fn block_end(&self) -> bool {
        matches!(self.peek(), TokKind::RBrace | TokKind::Eof)
    }

    fn close_block_impl(&mut self, track: bool) -> Result<(), String> {
        if *self.peek() == TokKind::Eof {
            return Err(format!("line {}: expected `}}` to close the block", self.line()));
        }
        let close_line = self.line();
        self.expect(TokKind::RBrace)?;
        if track {
            if let Some(idx) = self.block_stack.pop() {
                self.block_spans[idx].1 = close_line;
            }
        }
        Ok(())
    }

    fn close_block(&mut self) -> Result<(), String> {
        self.close_block_impl(true)
    }

    fn close_untracked_block(&mut self) -> Result<(), String> {
        self.close_block_impl(false)
    }

    fn end_stmt(&mut self) -> Result<(), String> {
        match self.peek() {
            TokKind::Newline => {
                self.bump();
                Ok(())
            }
            TokKind::RBrace => Ok(()),
            TokKind::Comma if self.in_match_arrow_stmt => Ok(()),
            _ => Err(format!("line {}: expected a newline or `}}` after the statement", self.line())),
        }
    }

    fn end_member(&mut self) -> Result<(), String> {
        if *self.peek() == TokKind::Comma {
            self.bump();
        } else {
            self.end_stmt()?;
        }
        self.skip_newlines();
        Ok(())
    }

    fn ident(&mut self) -> Result<String, String> {
        match self.bump() {
            Token { kind: TokKind::Ident(s), .. } => Ok(s),
            other => Err(format!("line {}: expected identifier, found {:?}", other.line, other.kind)),
        }
    }

    fn qualified_ident(&mut self) -> Result<String, String> {
        let mut name = self.ident()?;
        if *self.peek() == TokKind::Dot {
            self.bump();
            name.push('.');
            name.push_str(&self.ident()?);
        }
        Ok(name)
    }

    fn member_ident(&mut self) -> Result<String, String> {
        match self.bump() {
            Token { kind: TokKind::Ident(s), .. } => Ok(s),
            Token { kind: TokKind::Spawn, .. } => Ok("spawn".into()),
            other => Err(format!("line {}: expected identifier, found {:?}", other.line, other.kind)),
        }
    }

    fn string_lit(&mut self) -> Result<String, String> {
        match self.bump() {
            Token { kind: TokKind::Str(s) | TokKind::RawStr(s, _), .. } => Ok(s),
            other => Err(format!("line {}: expected string literal, found {:?}", other.line, other.kind)),
        }
    }

    fn check_pub_modifier(&self) -> Result<(), String> {
        if matches!(self.peek(), TokKind::Ident(s) if s == "pub") {
            let next = self.tokens.get(self.pos + 1).map(|t| &t.kind);
            let is_decl = matches!(
                next,
                Some(TokKind::Fn | TokKind::Struct | TokKind::Enum | TokKind::Trait | TokKind::Linear | TokKind::Module)
            ) || matches!(next, Some(TokKind::Ident(s)) if s == "extern");
            if is_decl {
                return Err(format!(
                    "line {}: declarations are public by default in Magic; remove `pub` (or use `priv` to make it module-private)",
                    self.line()
                ));
            }
        }
        Ok(())
    }

    fn parse_type_params_with_bounds(&mut self) -> Result<(Vec<String>, Vec<(String, Vec<String>)>), String> {
        if *self.peek() != TokKind::Lt {
            return Ok((Vec::new(), Vec::new()));
        }
        self.bump();
        let mut params = Vec::new();
        let mut bounds = Vec::new();
        if !self.is_gt() {
            loop {
                let tp = self.ident()?;
                if *self.peek() == TokKind::Colon {
                    self.bump();
                    let mut trs = vec![self.ident()?];
                    while *self.peek() == TokKind::Plus {
                        self.bump();
                        trs.push(self.ident()?);
                    }
                    bounds.push((tp.clone(), trs));
                }
                params.push(tp);
                if *self.peek() == TokKind::Comma {
                    self.bump();
                    if self.is_gt() {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect_gt()?;
        Ok((params, bounds))
    }

    fn parse_type_params(&mut self) -> Result<Vec<String>, String> {
        if *self.peek() != TokKind::Lt {
            return Ok(Vec::new());
        }
        self.bump();
        let mut params = Vec::new();
        if !self.is_gt() {
            loop {
                params.push(self.ident()?);
                if *self.peek() == TokKind::Comma {
                    self.bump();
                    if self.is_gt() {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect_gt()?;
        Ok(params)
    }

    fn parse_type_args(&mut self) -> Result<Vec<Type>, String> {
        self.expect(TokKind::Lt)?;
        let mut args = Vec::new();
        if !self.is_gt() {
            loop {
                args.push(self.parse_type()?);
                if *self.peek() == TokKind::Comma {
                    self.bump();
                    if self.is_gt() {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect_gt()?;
        Ok(args)
    }

    fn looks_like_type_start(&self) -> bool {
        match self.peek() {
            TokKind::LBracket | TokKind::LParen => true,
            TokKind::Ident(s) => {
                matches!(
                    s.as_str(),
                    "i8" | "i16"
                        | "i32"
                        | "i64"
                        | "u8"
                        | "u16"
                        | "u32"
                        | "u64"
                        | "f32"
                        | "f64"
                        | "bool"
                        | "str"
                        | "bytes"
                        | "void"
                        | "chan"
                ) || s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    || (self.tokens.get(self.pos + 1).is_some_and(|t| t.kind == TokKind::Dot)
                        && self.tokens.get(self.pos + 2).is_some_and(|t| {
                            matches!(&t.kind, TokKind::Ident(m) if m.chars().next().is_some_and(|c| c.is_ascii_uppercase()))
                        }))
            }
            _ => false,
        }
    }

    fn try_parse_expr_type_args(&mut self) -> Vec<Type> {
        if *self.peek() != TokKind::Lt {
            return Vec::new();
        }
        let saved = self.pos;
        let saved_splits = self.shr_splits.len();
        self.bump();
        if !self.looks_like_type_start() {
            self.restore_splits(saved, saved_splits);
            return Vec::new();
        }
        let mut args = Vec::new();
        loop {
            if !self.looks_like_type_start() {
                self.restore_splits(saved, saved_splits);
                return Vec::new();
            }
            match self.parse_type() {
                Ok(t) => args.push(t),
                Err(_) => {
                    self.restore_splits(saved, saved_splits);
                    return Vec::new();
                }
            }
            if *self.peek() == TokKind::Comma {
                self.bump();
            } else {
                break;
            }
        }
        if !self.is_gt() {
            self.restore_splits(saved, saved_splits);
            return Vec::new();
        }
        let _ = self.expect_gt();
        if matches!(self.peek(), TokKind::LParen | TokKind::Dot) && !args.is_empty() {
            args
        } else {
            self.restore_splits(saved, saved_splits);
            Vec::new()
        }
    }

    fn array_length(&mut self) -> Result<usize, String> {
        self.expect(TokKind::ArraySep)?;
        let length = match (self.peek(), self.tokens.get(self.pos + 1).map(|t| &t.kind)) {
            (TokKind::Int(n), Some(TokKind::RBracket)) => usize::try_from(*n).unwrap_or(0),
            _ => 0,
        };
        let mut depth = 0;
        loop {
            match self.peek() {
                TokKind::RBracket if depth == 0 => break,
                TokKind::LBracket => depth += 1,
                TokKind::RBracket => depth -= 1,
                TokKind::Eof => break,
                _ => {}
            }
            self.bump();
        }
        self.expect(TokKind::RBracket)?;
        Ok(length)
    }

    fn at_value_struct(&self) -> bool {
        matches!(self.peek(), TokKind::Ident(name) if name == "value")
            && self.tokens.get(self.pos + 1).is_some_and(|t| t.kind == TokKind::Struct)
    }

    fn parse_type(&mut self) -> Result<Type, String> {
        if *self.peek() == TokKind::LParen {
            let line = self.line();
            self.bump();
            if *self.peek() == TokKind::RParen {
                return Err(format!("line {line}: `()` is not a type in Magic; use `void` instead of `()`"));
            }
            let mut elems = vec![self.parse_type()?];
            if *self.peek() != TokKind::Comma {
                return Err(format!("line {line}: tuple types require at least 2 elements"));
            }
            while *self.peek() == TokKind::Comma {
                self.bump();
                if *self.peek() == TokKind::RParen {
                    break;
                }
                elems.push(self.parse_type()?);
            }
            self.expect(TokKind::RParen)?;
            if elems.len() < 2 {
                return Err(format!("line {line}: tuple types require at least 2 elements"));
            }
            return Ok(Type::Tuple(elems));
        }
        if *self.peek() == TokKind::LBracket {
            self.bump();
            let inner = self.parse_type()?;
            if *self.peek() == TokKind::ArraySep {
                return Ok(Type::Array(Box::new(inner), self.array_length()?));
            }
            self.expect(TokKind::RBracket)?;
            return Ok(Type::List(Box::new(inner)));
        }
        let mut name = self.ident()?;
        if *self.peek() == TokKind::Dot {
            self.bump();
            let member = self.ident()?;
            name = format!("{name}.{member}");
        }
        match name.as_str() {
            "i8" => Ok(Type::I8),
            "i16" => Ok(Type::I16),
            "i32" => Ok(Type::I32),
            "i64" => Ok(Type::I64),
            "u8" => Ok(Type::U8),
            "u16" => Ok(Type::U16),
            "u32" => Ok(Type::U32),
            "u64" => Ok(Type::U64),
            "f32" => Ok(Type::F32),
            "f64" => Ok(Type::F64),
            "bool" => Ok(Type::Bool),
            "str" => Ok(Type::Str),
            "BytesView" => Ok(Type::BytesView),
            "StrView" => Ok(Type::StrView),
            "StrBuf" => Ok(Type::StrBuf),
            "u8x16" => Ok(Type::Simd(SimdKind::U8x16)),
            "u8x32" => Ok(Type::Simd(SimdKind::U8x32)),
            "i64x4" => Ok(Type::Simd(SimdKind::I64x4)),
            "f32x4" => Ok(Type::Simd(SimdKind::F32x4)),
            "f32x8" => Ok(Type::Simd(SimdKind::F32x8)),
            "f64x2" => Ok(Type::Simd(SimdKind::F64x2)),
            "ArenaRef" => {
                self.expect(TokKind::Lt)?;
                let inner = self.parse_type()?;
                self.expect_gt()?;
                Ok(Type::ArenaRef(Box::new(inner)))
            }
            "File" => Ok(Type::File),
            "Context" => Ok(Type::Context),
            "bytes" => Ok(Type::Bytes),
            "void" => Ok(Type::Void),
            "List" => {
                self.expect(TokKind::Lt)?;
                let inner = self.parse_type()?;
                self.expect_gt()?;
                Ok(Type::List(Box::new(inner)))
            }
            "Map" => {
                self.expect(TokKind::Lt)?;
                let key_ty = self.parse_type()?;
                self.expect(TokKind::Comma)?;
                let val_ty = self.parse_type()?;
                self.expect_gt()?;
                Ok(Type::Map(Box::new(key_ty), Box::new(val_ty)))
            }
            "Set" => {
                self.expect(TokKind::Lt)?;
                let elem_ty = self.parse_type()?;
                self.expect_gt()?;
                Ok(Type::Set(Box::new(elem_ty)))
            }
            "Result" => {
                self.expect(TokKind::Lt)?;
                let ok_ty = self.parse_type()?;
                self.expect(TokKind::Comma)?;
                let err_ty = self.parse_type()?;
                self.expect_gt()?;
                Ok(Type::Result(Box::new(ok_ty), Box::new(err_ty)))
            }
            "Option" => {
                self.expect(TokKind::Lt)?;
                let inner = self.parse_type()?;
                self.expect_gt()?;
                Ok(Type::Option(Box::new(inner)))
            }
            "Pool" => {
                self.expect(TokKind::Lt)?;
                let inner = self.parse_type()?;
                self.expect_gt()?;
                Ok(Type::Pool(Box::new(inner)))
            }
            "Id" => {
                self.expect(TokKind::Lt)?;
                let inner = self.parse_type()?;
                self.expect_gt()?;
                Ok(Type::Id(Box::new(inner)))
            }
            "Table" => {
                if *self.peek() == TokKind::Lt {
                    self.bump();
                    let inner = self.parse_type()?;
                    self.expect_gt()?;
                    Ok(Type::Table(Box::new(inner)))
                } else {
                    Ok(Type::Struct(name))
                }
            }
            "Idx" => {
                if *self.peek() == TokKind::Lt {
                    self.bump();
                    let inner = self.parse_type()?;
                    self.expect_gt()?;
                    Ok(Type::Idx(Box::new(inner)))
                } else {
                    Ok(Type::Struct(name))
                }
            }
            "chan" | "Chan" | "Channel" => {
                if *self.peek() == TokKind::Lt {
                    self.bump();
                    let inner = self.parse_type()?;
                    self.expect_gt()?;
                    Ok(Type::Chan(Box::new(inner)))
                } else {
                    Ok(Type::Chan(Box::new(Type::I64)))
                }
            }
            "Mutex" => {
                self.expect(TokKind::Lt)?;
                let inner = self.parse_type()?;
                self.expect_gt()?;
                Ok(Type::Mutex(Box::new(inner)))
            }
            _ => {
                if *self.peek() == TokKind::Lt {
                    let args = self.parse_type_args()?;
                    Ok(Type::Generic(name, args))
                } else {
                    Ok(Type::Struct(name))
                }
            }
        }
    }

    pub fn parse_program(&mut self) -> Result<Program, String> {
        let mut imports = Vec::new();
        let mut items = Vec::new();
        let mut structs = Vec::new();
        let mut enums = Vec::new();
        let mut traits = Vec::new();
        let mut impls = Vec::new();
        let mut funcs = Vec::new();
        let mut tests = Vec::new();
        let mut fuzzes = Vec::new();
        self.skip_newlines();
        while *self.peek() != TokKind::Eof {
            self.check_pub_modifier()?;
            match self.peek() {
                TokKind::Import => {
                    let imp = self.parse_import()?;
                    imports.push(imp.clone());
                    items.push(TopItem::Import(imp));
                }
                TokKind::Module => {
                    let mod_line = self.line();
                    let (mname, mod_items) = self.parse_module(
                        &mut structs,
                        &mut enums,
                        &mut traits,
                        &mut impls,
                        &mut funcs,
                        &mut tests,
                        &mut fuzzes,
                    )?;
                    items.push(TopItem::Module(mname, mod_items, mod_line));
                }
                TokKind::Linear => {
                    self.bump();
                    let s = self.parse_struct(true, None)?;
                    structs.push(s.clone());
                    items.push(TopItem::Struct(s));
                }
                _ if self.at_value_struct() => {
                    self.bump();
                    let mut s = self.parse_struct(false, None)?;
                    s.value = true;
                    structs.push(s.clone());
                    items.push(TopItem::Struct(s));
                }
                TokKind::Struct => {
                    let s = self.parse_struct(false, None)?;
                    structs.push(s.clone());
                    items.push(TopItem::Struct(s));
                }
                TokKind::At => {
                    let (attr_line, json_case) = self.parse_enum_json_attr()?;
                    self.skip_newlines();
                    if *self.peek() != TokKind::Enum {
                        return Err(format!(
                            "line {attr_line}: `@json(...)` at item level is only supported on `enum`"
                        ));
                    }
                    let e = self.parse_enum(None, Some(json_case), Some(attr_line))?;
                    enums.push(e.clone());
                    items.push(TopItem::Enum(e));
                }
                TokKind::Enum => {
                    let e = self.parse_enum(None, None, None)?;
                    enums.push(e.clone());
                    items.push(TopItem::Enum(e));
                }
                TokKind::Ident(s) if s == "drop" => {
                    let f = self.parse_drop(None)?;
                    funcs.push(f.clone());
                    items.push(TopItem::Func(f));
                }
                TokKind::Ident(s) if s == "effect" => {
                    let tr = self.parse_trait(None, true)?;
                    traits.push(tr.clone());
                    items.push(TopItem::Trait(tr));
                }
                TokKind::Trait => {
                    let tr = self.parse_trait(None, false)?;
                    traits.push(tr.clone());
                    items.push(TopItem::Trait(tr));
                }
                TokKind::Impl => {
                    let imp = self.parse_impl(None)?;
                    impls.push(imp.clone());
                    items.push(TopItem::Impl(imp));
                }
                TokKind::Priv => {
                    self.bump();
                    let f = if matches!(self.peek(), TokKind::Ident(s) if s == "extern") {
                        self.parse_extern_func(true, None)?
                    } else {
                        self.parse_func(true, None, None)?
                    };
                    funcs.push(f.clone());
                    items.push(TopItem::Func(f));
                }
                TokKind::Ident(s) if s == "extern" => {
                    let f = self.parse_extern_func(false, None)?;
                    funcs.push(f.clone());
                    items.push(TopItem::Func(f));
                }
                TokKind::Fn => {
                    let f = self.parse_func(false, None, None)?;
                    funcs.push(f.clone());
                    items.push(TopItem::Func(f));
                }
                TokKind::Test => {
                    let t = self.parse_test(None)?;
                    tests.push(t.clone());
                    items.push(TopItem::Test(t));
                }
                TokKind::Fuzz => {
                    let fz = self.parse_fuzz(None)?;
                    fuzzes.push(fz.clone());
                    items.push(TopItem::Fuzz(fz));
                }
                _ => {
                    return Err(format!(
                        "line {}: expected import, module, struct, enum, trait, impl, fn, test, or fuzz, found {:?}",
                        self.line(),
                        self.peek()
                    ));
                }
            }
            self.skip_newlines();
        }
        let mut prog = Program {
            imports,
            items,
            structs,
            enums,
            traits,
            impls,
            funcs,
            tests,
            fuzzes,
        };
        resolve_program_enums(&mut prog);
        Ok(prog)
    }

    fn parse_import(&mut self) -> Result<ImportDef, String> {
        let line = self.line();
        self.expect(TokKind::Import)?;
        let path = if let TokKind::Str(s) | TokKind::RawStr(s, _) = self.peek().clone() {
            self.bump();
            s
        } else {
            let mut buf = String::new();
            loop {
                match self.peek().clone() {
                    TokKind::Dot => {
                        self.bump();
                        buf.push('.');
                    }
                    TokKind::DotDot => {
                        self.bump();
                        buf.push_str("..");
                    }
                    TokKind::Slash => {
                        self.bump();
                        buf.push('/');
                    }
                    TokKind::Minus => {
                        self.bump();
                        buf.push('-');
                    }
                    TokKind::Ident(s) => {
                        if s == "as" && !buf.is_empty() {
                            break;
                        }
                        self.bump();
                        buf.push_str(&s);
                    }
                    _ => break,
                }
            }
            if buf.is_empty() {
                return Err(format!("line {line}: expected path after `import`"));
            }
            buf
        };
        let alias = if matches!(self.peek(), TokKind::Ident(s) if s == "as") {
            self.bump();
            Some(self.ident()?)
        } else {
            None
        };
        self.expect(TokKind::Newline)?;
        Ok(ImportDef { path, alias, line })
    }

    fn parse_module(
        &mut self,
        structs: &mut Vec<StructDef>,
        enums: &mut Vec<EnumDef>,
        traits: &mut Vec<TraitDef>,
        impls: &mut Vec<ImplDef>,
        funcs: &mut Vec<FuncDef>,
        tests: &mut Vec<TestDef>,
        fuzzes: &mut Vec<FuzzDef>,
    ) -> Result<(String, Vec<TopItem>), String> {
        self.expect(TokKind::Module)?;
        let mod_name = self.ident()?;
        self.open_block()?;
        let mut mod_items = Vec::new();
        while !self.block_end() {
            self.check_pub_modifier()?;
            match self.peek() {
                TokKind::Linear => {
                    self.bump();
                    let s = self.parse_struct(true, Some(mod_name.clone()))?;
                    structs.push(s.clone());
                    mod_items.push(TopItem::Struct(s));
                }
                _ if self.at_value_struct() => {
                    self.bump();
                    let mut s = self.parse_struct(false, Some(mod_name.clone()))?;
                    s.value = true;
                    structs.push(s.clone());
                    mod_items.push(TopItem::Struct(s));
                }
                TokKind::Struct => {
                    let s = self.parse_struct(false, Some(mod_name.clone()))?;
                    structs.push(s.clone());
                    mod_items.push(TopItem::Struct(s));
                }
                TokKind::At => {
                    let (attr_line, json_case) = self.parse_enum_json_attr()?;
                    self.skip_newlines();
                    if *self.peek() != TokKind::Enum {
                        return Err(format!(
                            "line {attr_line}: `@json(...)` at item level is only supported on `enum`"
                        ));
                    }
                    let e = self.parse_enum(Some(mod_name.clone()), Some(json_case), Some(attr_line))?;
                    enums.push(e.clone());
                    mod_items.push(TopItem::Enum(e));
                }
                TokKind::Enum => {
                    let e = self.parse_enum(Some(mod_name.clone()), None, None)?;
                    enums.push(e.clone());
                    mod_items.push(TopItem::Enum(e));
                }
                TokKind::Ident(s) if s == "drop" => {
                    let f = self.parse_drop(Some(mod_name.clone()))?;
                    funcs.push(f.clone());
                    mod_items.push(TopItem::Func(f));
                }
                TokKind::Ident(s) if s == "effect" => {
                    let tr = self.parse_trait(Some(mod_name.clone()), true)?;
                    traits.push(tr.clone());
                    mod_items.push(TopItem::Trait(tr));
                }
                TokKind::Trait => {
                    let tr = self.parse_trait(Some(mod_name.clone()), false)?;
                    traits.push(tr.clone());
                    mod_items.push(TopItem::Trait(tr));
                }
                TokKind::Impl => {
                    let imp = self.parse_impl(Some(mod_name.clone()))?;
                    impls.push(imp.clone());
                    mod_items.push(TopItem::Impl(imp));
                }
                TokKind::Priv => {
                    self.bump();
                    let f = if matches!(self.peek(), TokKind::Ident(s) if s == "extern") {
                        self.parse_extern_func(true, Some(mod_name.clone()))?
                    } else {
                        self.parse_func(true, Some(mod_name.clone()), None)?
                    };
                    funcs.push(f.clone());
                    mod_items.push(TopItem::Func(f));
                }
                TokKind::Ident(s) if s == "extern" => {
                    let f = self.parse_extern_func(false, Some(mod_name.clone()))?;
                    funcs.push(f.clone());
                    mod_items.push(TopItem::Func(f));
                }
                TokKind::Fn => {
                    let f = self.parse_func(false, Some(mod_name.clone()), None)?;
                    funcs.push(f.clone());
                    mod_items.push(TopItem::Func(f));
                }
                TokKind::Test => {
                    let t = self.parse_test(Some(mod_name.clone()))?;
                    tests.push(t.clone());
                    mod_items.push(TopItem::Test(t));
                }
                TokKind::Fuzz => {
                    let fz = self.parse_fuzz(Some(mod_name.clone()))?;
                    fuzzes.push(fz.clone());
                    mod_items.push(TopItem::Fuzz(fz));
                }
                _ => {
                    return Err(format!(
                        "line {}: expected struct, enum, trait, impl, fn, test, or fuzz inside module `{mod_name}`, found {:?}",
                        self.line(),
                        self.peek()
                    ));
                }
            }
            self.skip_newlines();
        }
        self.close_block()?;
        Ok((mod_name, mod_items))
    }

    fn parse_trait(&mut self, module: Option<String>, is_effect: bool) -> Result<TraitDef, String> {
        let line = self.line();
        if is_effect {
            self.bump();
        } else {
            self.expect(TokKind::Trait)?;
        }
        let name = self.ident()?;
        self.open_block()?;
        let self_ty = Type::Struct("Self".into());
        let mut methods = Vec::new();
        while !self.block_end() {
            self.check_pub_modifier()?;
            if *self.peek() != TokKind::Fn {
                return Err(format!(
                    "line {}: expected `fn` signature inside `trait {name}`, found {:?}",
                    self.line(),
                    self.peek()
                ));
            }
            methods.push(self.parse_func_sig(module.clone(), &self_ty)?);
            self.skip_newlines();
        }
        self.close_block()?;
        Ok(TraitDef { is_effect, name, methods, module, line })
    }

    fn parse_param_access(&mut self) -> ParamAccess {
        match (self.peek(), self.tokens.get(self.pos + 1).map(|t| &t.kind), self.tokens.get(self.pos + 2).map(|t| &t.kind)) {
            (TokKind::Ident(a), Some(TokKind::Ident(b)), Some(TokKind::Ident(_))) if a == "noalias" && b == "readonly" => {
                self.bump();
                self.bump();
                ParamAccess::NoaliasReadonly
            }
            (TokKind::Ident(a), Some(TokKind::Mut), _) if a == "noalias" => {
                self.bump();
                self.bump();
                ParamAccess::NoaliasMut
            }
            (TokKind::Ident(a), Some(TokKind::Ident(_)), _) if a == "readonly" => {
                self.bump();
                ParamAccess::Readonly
            }
            _ => ParamAccess::Legacy,
        }
    }

    fn parse_func_sig(&mut self, module: Option<String>, self_ty: &Type) -> Result<FuncDef, String> {
        let line = self.line();
        self.expect(TokKind::Fn)?;
        let name = self.ident()?;
        let (type_params, type_bounds) = self.parse_type_params_with_bounds()?;
        self.expect(TokKind::LParen)?;
        let mut params = Vec::new();
        if *self.peek() != TokKind::RParen {
            loop {
                let mut is_move = false;
                let mut is_mut = false;
                loop {
                    match self.peek() {
                        TokKind::Move => {
                            self.bump();
                            is_move = true;
                        }
                        TokKind::Mut => {
                            self.bump();
                            is_mut = true;
                        }
                        _ => break,
                    }
                }
                let access = self.parse_param_access();
                if access == ParamAccess::NoaliasMut {
                    is_mut = true;
                }
                let pname = self.ident()?;
                let ty = if pname == "self" && *self.peek() != TokKind::Colon {
                    self_ty.clone()
                } else {
                    self.expect(TokKind::Colon)?;
                    self.parse_type()?
                };
                params.push(Param { access, name: pname, is_move, is_mut, ty });
                if *self.peek() == TokKind::Comma {
                    self.bump();
                    if *self.peek() == TokKind::RParen {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect(TokKind::RParen)?;
        let mut ret = None;
        let mut needs = Vec::new();
        let mut saw_needs = false;
        loop {
            if *self.peek() == TokKind::Arrow && ret.is_none() {
                self.bump();
                ret = Some(self.parse_type()?);
            } else if matches!(self.peek(), TokKind::Ident(s) if s == "needs") && !saw_needs {
                saw_needs = true;
                self.bump();
                self.expect(TokKind::LBrace)?;
                self.skip_newlines();
                while *self.peek() != TokKind::RBrace {
                    needs.push(self.qualified_ident()?);
                    self.skip_newlines();
                    if *self.peek() != TokKind::Comma {
                        break;
                    }
                    self.bump();
                    self.skip_newlines();
                }
                self.expect(TokKind::RBrace)?;
            } else {
                break;
            }
        }
        self.end_stmt()?;
        Ok(FuncDef {
            drop_target: None,
            name,
            is_priv: false,
            extern_c: None,
            type_params,
            type_bounds,
            params,
            ret: ret.unwrap_or(Type::Void),
            needs,
            requires: Vec::new(),
            ensures: Vec::new(),
            body: Vec::new(),
            module,
            source_file: None,
            line,
        })
    }

    fn parse_extern_func(&mut self, is_priv: bool, module: Option<String>) -> Result<FuncDef, String> {
        let line = self.line();
        self.bump();
        let abi = self.string_lit()?;
        if abi != "C" {
            return Err(format!("line {line}: unsupported extern ABI \"{abi}\" (only \"C\" is supported)"));
        }
        self.expect(TokKind::Fn)?;
        let name = self.ident()?;
        if *self.peek() == TokKind::Lt {
            return Err(format!("line {line}: extern \"C\" function `{name}` cannot have generic type parameters"));
        }
        self.expect(TokKind::LParen)?;
        let mut params = Vec::new();
        if *self.peek() != TokKind::RParen {
            loop {
                let mut is_move = false;
                let mut is_mut = false;
                loop {
                    match self.peek() {
                        TokKind::Move => {
                            self.bump();
                            is_move = true;
                        }
                        TokKind::Mut => {
                            self.bump();
                            is_mut = true;
                        }
                        _ => break,
                    }
                }
                let pname = self.ident()?;
                self.expect(TokKind::Colon)?;
                let ty = self.parse_type()?;
                params.push(Param { access: ParamAccess::Legacy, name: pname, is_move, is_mut, ty });
                if *self.peek() == TokKind::Comma {
                    self.bump();
                    if *self.peek() == TokKind::RParen {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect(TokKind::RParen)?;
        let mut ret = None;
        let mut needs = Vec::new();
        let mut saw_needs = false;
        loop {
            if *self.peek() == TokKind::Arrow && ret.is_none() {
                self.bump();
                ret = Some(self.parse_type()?);
            } else if matches!(self.peek(), TokKind::Ident(s) if s == "needs") && !saw_needs {
                saw_needs = true;
                self.bump();
                self.expect(TokKind::LBrace)?;
                self.skip_newlines();
                while *self.peek() != TokKind::RBrace {
                    needs.push(self.qualified_ident()?);
                    self.skip_newlines();
                    if *self.peek() != TokKind::Comma {
                        break;
                    }
                    self.bump();
                    self.skip_newlines();
                }
                self.expect(TokKind::RBrace)?;
            } else {
                break;
            }
        }
        if !needs.iter().any(|c| c == "ffi") {
            needs.push("ffi".to_string());
        }
        self.end_stmt()?;
        Ok(FuncDef {
            drop_target: None,
            name: name.clone(),
            is_priv,
            extern_c: Some(name),
            type_params: Vec::new(),
            type_bounds: Vec::new(),
            params,
            ret: ret.unwrap_or(Type::Void),
            needs,
            requires: Vec::new(),
            ensures: Vec::new(),
            body: Vec::new(),
            module,
            source_file: None,
            line,
        })
    }

    fn parse_impl(&mut self, module: Option<String>) -> Result<ImplDef, String> {
        let line = self.line();
        self.expect(TokKind::Impl)?;
        let leading_tp = self.parse_type_params()?;
        let first_name = self.qualified_ident()?;
        let (trait_name, struct_name, trailing_tp) = if *self.peek() == TokKind::For {
            self.bump();
            let sname = self.qualified_ident()?;
            let ttp = self.parse_type_params()?;
            (Some(first_name), sname, ttp)
        } else {
            let ttp = self.parse_type_params()?;
            (None, first_name, ttp)
        };
        if !leading_tp.is_empty() && !trailing_tp.is_empty() && leading_tp != trailing_tp {
            return Err(format!(
                "line {line}: mismatched generic parameters on `impl` for `{struct_name}`"
            ));
        }
        let type_params = if !leading_tp.is_empty() { leading_tp } else { trailing_tp };
        self.open_block()?;
        let self_ty = if type_params.is_empty() {
            Type::Struct(struct_name.clone())
        } else {
            Type::Generic(
                struct_name.clone(),
                type_params.iter().map(|t| Type::Struct(t.clone())).collect(),
            )
        };
        let mut methods = Vec::new();
        while !self.block_end() {
            self.check_pub_modifier()?;
            let is_priv = if *self.peek() == TokKind::Priv {
                self.bump();
                true
            } else {
                false
            };
            if *self.peek() != TokKind::Fn {
                return Err(format!(
                    "line {}: expected `fn` inside `impl {struct_name}`, found {:?}",
                    self.line(),
                    self.peek()
                ));
            }
            methods.push(self.parse_func(is_priv, module.clone(), Some(&self_ty))?);
            self.skip_newlines();
        }
        self.close_block()?;
        Ok(ImplDef { trait_name, struct_name, type_params, methods, module, line })
    }

    fn parse_field_json_attr(&mut self) -> Result<FieldJsonAttr, String> {
        let line = self.line();
        self.expect(TokKind::At)?;
        let attr_name = self.ident()?;
        if attr_name != "json" {
            return Err(format!("line {line}: unknown attribute `@{attr_name}` (supported: `@json(...)`)"));
        }
        self.expect(TokKind::LParen)?;
        let mut rename: Option<String> = None;
        let mut default: Option<Expr> = None;
        if *self.peek() == TokKind::RParen {
            return Err(format!("line {line}: empty `@json()` attribute"));
        }
        loop {
            match self.peek().clone() {
                TokKind::Str(s) | TokKind::RawStr(s, _) => {
                    self.bump();
                    if rename.is_some() {
                        return Err(format!("line {line}: duplicate JSON field rename in `@json(...)`"));
                    }
                    rename = Some(s);
                }
                TokKind::Ident(k) if k == "default" => {
                    self.bump();
                    self.expect(TokKind::Colon)?;
                    if default.is_some() {
                        return Err(format!("line {line}: duplicate `default` in `@json(...)`"));
                    }
                    default = Some(self.parse_expr()?);
                }
                other => {
                    return Err(format!(
                        "line {}: expected string rename or `default: <expr>` in `@json(...)`, found {other:?}",
                        self.line()
                    ));
                }
            }
            if *self.peek() == TokKind::Comma {
                self.bump();
                if *self.peek() == TokKind::RParen {
                    break;
                }
            } else {
                break;
            }
        }
        self.expect(TokKind::RParen)?;
        Ok(FieldJsonAttr { rename, default, line })
    }

    fn parse_enum_json_attr(&mut self) -> Result<(usize, EnumJsonCase), String> {
        let line = self.line();
        self.expect(TokKind::At)?;
        let attr_name = self.ident()?;
        if attr_name != "json" {
            return Err(format!("line {line}: unknown attribute `@{attr_name}` (supported: `@json(...)`)"));
        }
        self.expect(TokKind::LParen)?;
        let mode = self.ident()?;
        let case = match mode.as_str() {
            "lowercase" => EnumJsonCase::Lowercase,
            "UPPERCASE" => EnumJsonCase::Uppercase,
            "snake_case" => EnumJsonCase::SnakeCase,
            _ => {
                return Err(format!(
                    "line {line}: unknown enum `@json` casing `{mode}` (supported: `lowercase`, `UPPERCASE`, `snake_case`)"
                ));
            }
        };
        self.expect(TokKind::RParen)?;
        Ok((line, case))
    }

    fn parse_struct(&mut self, linear: bool, module: Option<String>) -> Result<StructDef, String> {
        let line = self.line();
        self.expect(TokKind::Struct)?;
        let name = self.ident()?;
        let type_params = self.parse_type_params()?;
        self.open_block()?;
        let mut fields = Vec::new();
        let mut invariants = Vec::new();
        while !self.block_end() {
            if *self.peek() == TokKind::Invariant {
                self.bump();
                let inv = self.parse_expr()?;
                self.end_member()?;
                invariants.push(inv);
                continue;
            }
            let json = if *self.peek() == TokKind::At {
                let attr = self.parse_field_json_attr()?;
                self.skip_newlines();
                if self.block_end() || *self.peek() == TokKind::Invariant {
                    return Err(format!(
                        "line {}: `@json(...)` must precede a struct field",
                        attr.line
                    ));
                }
                Some(attr)
            } else {
                None
            };
            let fline = self.line();
            let fname = self.ident()?;
            self.expect(TokKind::Colon)?;
            let ty = self.parse_type()?;
            fields.push(FieldDef { name: fname, ty, json, line: fline });
            self.end_member()?;
        }
        self.close_block()?;
        Ok(StructDef { source_file: None, name, type_params, linear, value: false, opaque: false, fields, invariants, module, line })
    }

    fn parse_variant(&mut self) -> Result<VariantDef, String> {
        let vline = self.line();
        let vname = self.ident()?;
        let mut fields = Vec::new();
        if *self.peek() == TokKind::LParen {
            self.bump();
            if *self.peek() != TokKind::RParen {
                loop {
                    fields.push(self.parse_type()?);
                    if *self.peek() == TokKind::Comma {
                        self.bump();
                        if *self.peek() == TokKind::RParen {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
            self.expect(TokKind::RParen)?;
        }
        Ok(VariantDef { name: vname, fields, line: vline })
    }

    fn parse_enum(
        &mut self,
        module: Option<String>,
        json_case: Option<EnumJsonCase>,
        json_attr_line: Option<usize>,
    ) -> Result<EnumDef, String> {
        let line = self.line();
        self.expect(TokKind::Enum)?;
        let name = self.ident()?;
        self.open_block()?;
        let mut variants = Vec::new();
        while !self.block_end() {
            variants.push(self.parse_variant()?);
            self.end_member()?;
        }
        self.close_block()?;
        Ok(EnumDef { name, variants, json_case, json_attr_line, module, line })
    }

    fn parse_func(&mut self, is_priv: bool, module: Option<String>, impl_target: Option<&Type>) -> Result<FuncDef, String> {
        let line = self.line();
        self.expect(TokKind::Fn)?;
        let name = self.member_ident()?;
        let (type_params, type_bounds) = self.parse_type_params_with_bounds()?;
        self.expect(TokKind::LParen)?;
        let mut params = Vec::new();
        if *self.peek() != TokKind::RParen {
            loop {
                let mut is_move = false;
                let mut is_mut = false;
                loop {
                    match self.peek() {
                        TokKind::Move => {
                            self.bump();
                            is_move = true;
                        }
                        TokKind::Mut => {
                            self.bump();
                            is_mut = true;
                        }
                        _ => break,
                    }
                }
                let access = self.parse_param_access();
                if access == ParamAccess::NoaliasMut {
                    is_mut = true;
                }
                let pname = self.ident()?;
                let ty = if pname == "self" && *self.peek() != TokKind::Colon {
                    let Some(target) = impl_target else {
                        return Err(format!("line {}: `self` parameter is only valid inside `impl`", self.line()));
                    };
                    target.clone()
                } else {
                    self.expect(TokKind::Colon)?;
                    self.parse_type()?
                };
                params.push(Param { access, name: pname, is_move, is_mut, ty });
                if *self.peek() == TokKind::Comma {
                    self.bump();
                    if *self.peek() == TokKind::RParen {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect(TokKind::RParen)?;
        self.parse_func_body(line, name, is_priv, module, type_params, type_bounds, params, None)
    }

    fn parse_drop(&mut self, module: Option<String>) -> Result<FuncDef, String> {
        let line = self.line();
        self.bump();
        let target = self.qualified_ident()?;
        let ty = Type::Struct(target.clone());
        self.expect(TokKind::LParen)?;
        let mut params = Vec::new();
        while *self.peek() != TokKind::RParen {
            let mut is_move = false;
            let mut is_mut = false;
            loop {
                match self.peek() {
                    TokKind::Move => { self.bump(); is_move = true; }
                    TokKind::Mut => { self.bump(); is_mut = true; }
                    _ => break,
                }
            }
            let name = self.ident()?;
            let param_ty = if *self.peek() == TokKind::Colon {
                self.bump();
                self.parse_type()?
            } else {
                ty.clone()
            };
            params.push(Param { name, is_move, is_mut, ty: param_ty, access: ParamAccess::Legacy });
            if *self.peek() != TokKind::Comma {
                break;
            }
            self.bump();
        }
        self.expect(TokKind::RParen)?;
        let name = format!("__mg_drop_{}_{line}", target.replace('.', "_"));
        self.parse_func_body(line, name, true, module, Vec::new(), Vec::new(), params, Some(ty))
    }

    fn parse_func_body(
        &mut self,
        line: usize,
        name: String,
        is_priv: bool,
        module: Option<String>,
        type_params: Vec<String>,
        type_bounds: Vec<(String, Vec<String>)>,
        params: Vec<Param>,
        drop_target: Option<Type>,
    ) -> Result<FuncDef, String> {
        let mut ret = None;
        let mut needs = Vec::new();
        let mut saw_needs = false;
        loop {
            if *self.peek() == TokKind::Arrow && ret.is_none() {
                self.bump();
                ret = Some(self.parse_type()?);
            } else if matches!(self.peek(), TokKind::Ident(s) if s == "needs") && !saw_needs {
                saw_needs = true;
                self.bump();
                self.expect(TokKind::LBrace)?;
                self.skip_newlines();
                while *self.peek() != TokKind::RBrace {
                    needs.push(self.qualified_ident()?);
                    self.skip_newlines();
                    if *self.peek() != TokKind::Comma {
                        break;
                    }
                    self.bump();
                    self.skip_newlines();
                }
                self.expect(TokKind::RBrace)?;
            } else {
                break;
            }
        }
        let ret = ret.unwrap_or(Type::Void);
        self.open_block()?;

        let mut requires = Vec::new();
        let mut ensures = Vec::new();
        loop {
            match self.peek() {
                TokKind::Requires => {
                    self.bump();
                    let e = self.parse_expr()?;
                    self.end_stmt()?;
                    requires.push(e);
                }
                TokKind::Ensures => {
                    self.bump();
                    let e = self.parse_expr()?;
                    self.end_stmt()?;
                    ensures.push(e);
                }
                _ => break,
            }
            self.skip_newlines();
        }

        let body = self.parse_body()?;
        Ok(FuncDef {
            drop_target,
            name,
            is_priv,
            extern_c: None,
            type_params,
            type_bounds,
            params,
            ret,
            needs,
            requires,
            ensures,
            body,
            module,
            source_file: None,
            line,
        })
    }

    fn parse_test(&mut self, module: Option<String>) -> Result<TestDef, String> {
        let line = self.line();
        self.expect(TokKind::Test)?;
        let name = self.string_lit()?;
        let mut providers = Vec::new();
        if *self.peek() == TokKind::With {
            self.bump();
            loop {
                let pline = self.line();
                let pname = self.ident()?;
                let mut pargs = Vec::new();
                if *self.peek() == TokKind::LParen {
                    self.bump();
                    if *self.peek() != TokKind::RParen {
                        loop {
                            pargs.push(self.parse_expr()?);
                            if *self.peek() == TokKind::Comma {
                                self.bump();
                                if *self.peek() == TokKind::RParen {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(TokKind::RParen)?;
                }
                providers.push(TestProvider { name: pname, args: pargs, line: pline });
                if *self.peek() == TokKind::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        let body = self.parse_block()?;
        Ok(TestDef { name, providers, body, module, source_file: None, line })
    }

    fn parse_signed_int(&mut self) -> Result<i128, String> {
        match self.bump() {
            Token { kind: TokKind::Int(n), .. } => Ok(n),
            Token { kind: TokKind::Minus, line } => match self.bump() {
                Token { kind: TokKind::Int(n), .. } => Ok(-n),
                other => Err(format!("line {line}: expected integer after `-`, found {:?}", other.kind)),
            },
            other => Err(format!("line {}: expected integer literal, found {:?}", other.line, other.kind)),
        }
    }

    fn parse_fuzz(&mut self, module: Option<String>) -> Result<FuzzDef, String> {
        let line = self.line();
        self.expect(TokKind::Fuzz)?;
        let name = self.string_lit()?;
        let mut params = Vec::new();
        if *self.peek() == TokKind::LParen {
            self.bump();
            if *self.peek() != TokKind::RParen {
                loop {
                    let pline = self.line();
                    let pname = self.ident()?;
                    self.expect(TokKind::Colon)?;
                    let ty = self.parse_type()?;
                    let range = if *self.peek() == TokKind::In {
                        self.bump();
                        let lo = self.parse_signed_int()?;
                        self.expect(TokKind::DotDot)?;
                        let hi = self.parse_signed_int()?;
                        Some((lo, hi))
                    } else {
                        None
                    };
                    params.push(FuzzParam { name: pname, ty, range, line: pline });
                    if *self.peek() == TokKind::Comma {
                        self.bump();
                        if *self.peek() == TokKind::RParen {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
            self.expect(TokKind::RParen)?;
        }
        let body = self.parse_block()?;
        Ok(FuzzDef { name, params, body, module, source_file: None, line })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.open_block()?;
        let prev = self.in_match_arrow_stmt;
        self.in_match_arrow_stmt = false;
        let res = self.parse_body();
        self.in_match_arrow_stmt = prev;
        res
    }

    fn parse_untracked_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.open_untracked_block()?;
        let prev = self.in_match_arrow_stmt;
        self.in_match_arrow_stmt = false;
        let mut stmts = Vec::new();
        while !self.block_end() {
            match self.parse_stmt() {
                Ok(s) => stmts.push(s),
                Err(e) => {
                    self.in_match_arrow_stmt = prev;
                    return Err(e);
                }
            }
            self.skip_newlines();
        }
        self.in_match_arrow_stmt = prev;
        self.close_untracked_block()?;
        Ok(stmts)
    }

    fn parse_body(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        while !self.block_end() {
            stmts.push(self.parse_stmt()?);
            self.skip_newlines();
        }
        self.close_block()?;
        Ok(stmts)
    }

    fn parse_pattern(&mut self) -> Result<Pattern, String> {
        match self.bump() {
            Token { kind: TokKind::True, .. } => Ok(Pattern::Bool(true)),
            Token { kind: TokKind::False, .. } => Ok(Pattern::Bool(false)),
            Token { kind: TokKind::Int(n), .. } => Ok(Pattern::Int(n)),
            Token { kind: TokKind::Minus, line } => match self.bump() {
                Token { kind: TokKind::Int(n), .. } => Ok(Pattern::Int(-n)),
                other => Err(format!("line {line}: expected int after `-` in pattern, found {:?}", other.kind)),
            },
            Token { kind: TokKind::Ident(name), .. } => {
                if name == "_" {
                    return Ok(Pattern::Wildcard);
                }
                let (ename, vname) = if matches!(self.peek(), TokKind::Dot | TokKind::ColonColon) {
                    let sep = self.bump().kind;
                    let second = self.ident()?;
                    if sep == TokKind::Dot && matches!(self.peek(), TokKind::Dot | TokKind::ColonColon) {
                        self.bump();
                        let third = self.ident()?;
                        (Some(format!("{name}.{second}")), third)
                    } else {
                        (Some(name), second)
                    }
                } else {
                    (None, name)
                };
                let mut binds = Vec::new();
                if *self.peek() == TokKind::LParen {
                    self.bump();
                    if *self.peek() != TokKind::RParen {
                        loop {
                            binds.push(self.ident()?);
                            if *self.peek() == TokKind::Comma {
                                self.bump();
                                if *self.peek() == TokKind::RParen {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(TokKind::RParen)?;
                }
                Ok(Pattern::Variant(ename, vname, binds))
            }
            other => Err(format!("line {}: unexpected token in match pattern: {:?}", other.line, other.kind)),
        }
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        let scoped = matches!(self.peek(), TokKind::Ident(s) if s == "scoped")
            && matches!(self.tokens.get(self.pos + 1).map(|t| &t.kind), Some(TokKind::Let));
        if scoped {
            self.bump();
        }
        match self.peek().clone() {
            TokKind::Ident(s) if s == "handle"
                && matches!(self.tokens.get(self.pos + 1).map(|t| &t.kind), Some(TokKind::Ident(_))) =>
            {
                self.bump();
                let effect = self.qualified_ident()?;
                self.expect(TokKind::With)?;
                let provider = self.parse_expr()?;
                let body = self.parse_block()?;
                Ok(Stmt { kind: StmtKind::Handle(effect, provider, body), line })
            }
            TokKind::Let => {
                self.bump();
                if !scoped && *self.peek() == TokKind::LParen {
                    self.bump();
                    let mut binds = Vec::new();
                    if *self.peek() != TokKind::RParen {
                        loop {
                            let is_mut = if *self.peek() == TokKind::Mut {
                                self.bump();
                                true
                            } else {
                                false
                            };
                            let name = self.ident()?;
                            if is_mut && name == "_" {
                                return Err(format!("line {line}: cannot mark discarded `_` binding as `mut`"));
                            }
                            binds.push(TupleBind { name, is_mut });
                            if *self.peek() == TokKind::Comma {
                                self.bump();
                                if *self.peek() == TokKind::RParen {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(TokKind::RParen)?;
                    if binds.len() < 2 {
                        return Err(format!("line {line}: tuple destructuring requires at least 2 bindings"));
                    }
                    let ty_ann = if *self.peek() == TokKind::Colon {
                        self.bump();
                        Some(self.parse_type()?)
                    } else {
                        None
                    };
                    self.expect(TokKind::Eq)?;
                    let e = self.parse_expr()?;
                    self.end_stmt()?;
                    return Ok(Stmt { kind: StmtKind::LetTuple(binds, ty_ann, e), line });
                }
                let is_mut = if *self.peek() == TokKind::Mut {
                    self.bump();
                    true
                } else {
                    false
                };
                let name = self.ident()?;
                let ty_ann = if *self.peek() == TokKind::Colon {
                    self.bump();
                    Some(self.parse_type()?)
                } else {
                    None
                };
                self.expect(TokKind::Eq)?;
                let e = self.parse_expr()?;
                self.end_stmt()?;
                let kind = if scoped {
                    StmtKind::ScopedLet(name, is_mut, ty_ann, e)
                } else {
                    StmtKind::Let(name, is_mut, ty_ann, e)
                };
                Ok(Stmt { kind, line })
            }
            TokKind::Assert => {
                self.bump();
                let e = self.parse_expr()?;
                self.end_stmt()?;
                Ok(Stmt { kind: StmtKind::Assert(e), line })
            }
            TokKind::If => {
                self.bump();
                let cond = self.parse_expr()?;
                let then_b = self.parse_block()?;
                self.skip_newlines();
                let else_b = if *self.peek() == TokKind::Else {
                    self.bump();
                    if *self.peek() == TokKind::If {
                        vec![self.parse_stmt()?]
                    } else {
                        self.parse_block()?
                    }
                } else {
                    Vec::new()
                };
                Ok(Stmt { kind: StmtKind::If(cond, then_b, else_b), line })
            }
            TokKind::While => {
                self.bump();
                if *self.peek() == TokKind::Let {
                    self.bump();
                    let pat = self.parse_pattern()?;
                    self.expect(TokKind::Eq)?;
                    let expr = self.parse_expr()?;
                    let body = self.parse_block()?;
                    return Ok(Stmt { kind: StmtKind::WhileLet { pat, expr, body }, line });
                }
                let cond = self.parse_expr()?;
                self.open_block()?;
                let mut invariants = Vec::new();
                while *self.peek() == TokKind::Invariant {
                    self.bump();
                    let inv = self.parse_expr()?;
                    self.end_stmt()?;
                    invariants.push(inv);
                    self.skip_newlines();
                }
                let body = self.parse_body()?;
                Ok(Stmt { kind: StmtKind::While(cond, invariants, body), line })
            }
            TokKind::For => {
                self.bump();
                let var = self.ident()?;
                self.expect(TokKind::In)?;
                let iter = self.parse_expr()?;
                if matches!(self.peek(), TokKind::DotDot | TokKind::DotDotEq) {
                    let inclusive = *self.peek() == TokKind::DotDotEq;
                    self.bump();
                    let end = self.parse_expr()?;
                    self.open_block()?;
                    let mut invariants = Vec::new();
                    while *self.peek() == TokKind::Invariant {
                        self.bump();
                        let inv = self.parse_expr()?;
                        self.end_stmt()?;
                        invariants.push(inv);
                        self.skip_newlines();
                    }
                    let body = self.parse_body()?;
                    Ok(Stmt { kind: StmtKind::ForRange(var, iter, end, inclusive, invariants, body), line })
                } else {
                    self.open_block()?;
                    let mut invariants = Vec::new();
                    while *self.peek() == TokKind::Invariant {
                        self.bump();
                        let inv = self.parse_expr()?;
                        self.end_stmt()?;
                        invariants.push(inv);
                        self.skip_newlines();
                    }
                    let body = self.parse_body()?;
                    Ok(Stmt { kind: StmtKind::For(var, iter, invariants, body), line })
                }
            }
            TokKind::Match => {
                self.bump();
                let scrutinee = self.parse_expr()?;
                self.open_block()?;
                let mut arms = Vec::new();
                while !self.block_end() {
                    let arm_line = self.line();
                    let pattern = self.parse_pattern()?;
                    let body = if *self.peek() == TokKind::FatArrow {
                        self.bump();
                        self.skip_newlines();
                        if *self.peek() == TokKind::LBrace {
                            self.parse_untracked_block()?
                        } else {
                            let prev = self.in_match_arrow_stmt;
                            self.in_match_arrow_stmt = true;
                            let stmt_res = self.parse_stmt();
                            self.in_match_arrow_stmt = prev;
                            vec![stmt_res?]
                        }
                    } else {
                        self.parse_untracked_block()?
                    };
                    arms.push(MatchArm { pattern, body, line: arm_line });
                    if *self.peek() == TokKind::Comma {
                        self.bump();
                    }
                    self.skip_newlines();
                }
                self.close_block()?;
                Ok(Stmt { kind: StmtKind::Match(scrutinee, arms), line })
            }
            TokKind::Break => {
                self.bump();
                self.end_stmt()?;
                Ok(Stmt { kind: StmtKind::Break, line })
            }
            TokKind::Continue => {
                self.bump();
                self.end_stmt()?;
                Ok(Stmt { kind: StmtKind::Continue, line })
            }
            TokKind::Arena if self.tokens.get(self.pos + 1).is_some_and(|t| {
                matches!(t.kind, TokKind::LBrace | TokKind::Newline | TokKind::Colon)
            }) => {
                self.bump();
                let body = self.parse_block()?;
                Ok(Stmt { kind: StmtKind::Arena(body), line })
            }
            TokKind::Scope => {
                self.bump();
                let body = self.parse_block()?;
                Ok(Stmt { kind: StmtKind::Scope(body), line })
            }
            TokKind::Ident(s) if s == "lock" && self.starts_lock_expr() => {
                let (mutex, binding, is_mut) = self.parse_lock_header()?;
                let body = self.parse_block()?;
                Ok(Stmt { kind: StmtKind::Lock { mutex, binding, is_mut, body }, line })
            }
            TokKind::Spawn
                if !matches!(self.tokens.get(self.pos + 1).map(|t| &t.kind), Some(TokKind::LParen)) =>
            {
                self.bump();
                let mut fname = self.ident()?;
                if *self.peek() == TokKind::Dot {
                    self.bump();
                    let member = self.member_ident()?;
                    fname = format!("{fname}.{member}");
                }
                self.expect(TokKind::LParen)?;
                let args = self.parse_call_args()?;
                self.end_stmt()?;
                Ok(Stmt { kind: StmtKind::Spawn(fname, args), line })
            }
            TokKind::Defer => {
                self.bump();
                let body = if *self.peek() == TokKind::LBrace {
                    self.parse_untracked_block()?
                } else {
                    vec![self.parse_stmt()?]
                };
                Ok(Stmt { kind: StmtKind::Defer(body), line })
            }
            TokKind::Return => {
                self.bump();
                if matches!(self.peek(), TokKind::Newline | TokKind::RBrace)
                    || (self.in_match_arrow_stmt && *self.peek() == TokKind::Comma)
                {
                    self.end_stmt()?;
                    Ok(Stmt { kind: StmtKind::Return(None), line })
                } else {
                    let e = self.parse_expr()?;
                    self.end_stmt()?;
                    Ok(Stmt { kind: StmtKind::Return(Some(e)), line })
                }
            }
            _ => {
                let lhs = self.parse_expr()?;
                if *self.peek() == TokKind::Eq {
                    self.bump();
                    let rhs = self.parse_expr()?;
                    self.end_stmt()?;
                    match lhs.kind {
                        ExprKind::Var(name) => Ok(Stmt { kind: StmtKind::Assign(name, rhs), line }),
                        ExprKind::Field(base, field) => {
                            Ok(Stmt { kind: StmtKind::FieldAssign(*base, field, rhs), line })
                        }
                        ExprKind::Index(base, idx) => {
                            Ok(Stmt { kind: StmtKind::IndexAssign(*base, *idx, rhs), line })
                        }
                        _ => Err(format!("line {line}: invalid assignment target")),
                    }
                } else if let Some(op) = match self.peek() {
                    TokKind::PlusEq => Some(BinOp::Add),
                    TokKind::MinusEq => Some(BinOp::Sub),
                    TokKind::StarEq => Some(BinOp::Mul),
                    TokKind::SlashEq => Some(BinOp::Div),
                    _ => None,
                } {
                    self.bump();
                    let rhs = self.parse_expr()?;
                    self.end_stmt()?;
                    let target = match lhs.kind {
                        ExprKind::Var(name) => CompoundTarget::Var(name),
                        ExprKind::Field(base, field) => CompoundTarget::Field(*base, field),
                        ExprKind::Index(base, idx) => CompoundTarget::Index(*base, *idx),
                        _ => return Err(format!("line {line}: invalid assignment target")),
                    };
                    Ok(Stmt { kind: StmtKind::CompoundAssign(target, op, rhs), line })
                } else {
                    self.end_stmt()?;
                    Ok(Stmt { kind: StmtKind::Expr(lhs), line })
                }
            }
        }
    }

    fn parse_call_args(&mut self) -> Result<Vec<CallArg>, String> {
        let mut args = Vec::new();
        if *self.peek() != TokKind::RParen {
            loop {
                let mut is_move = false;
                let mut is_mut = false;
                loop {
                    match self.peek() {
                        TokKind::Move => {
                            self.bump();
                            is_move = true;
                        }
                        TokKind::Mut => {
                            self.bump();
                            is_mut = true;
                        }
                        _ => break,
                    }
                }
                let e = self.parse_expr()?;
                args.push(CallArg { is_move, is_mut, expr: e });
                if *self.peek() == TokKind::Comma {
                    self.bump();
                    if *self.peek() == TokKind::RParen {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect(TokKind::RParen)?;
        Ok(args)
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_implies()
    }

    fn parse_implies(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_or()?;
        while *self.peek() == TokKind::FatArrow {
            let line = self.line();
            self.bump();
            let right = self.parse_or()?;
            left = Expr { id: 0, kind: ExprKind::Binary(BinOp::Implies, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_and()?;
        while *self.peek() == TokKind::Or {
            let line = self.line();
            self.bump();
            let right = self.parse_and()?;
            left = Expr { id: 0, kind: ExprKind::Binary(BinOp::Or, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_cmp()?;
        while *self.peek() == TokKind::And {
            let line = self.line();
            self.bump();
            let right = self.parse_cmp()?;
            left = Expr { id: 0, kind: ExprKind::Binary(BinOp::And, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_pipe()?;
        loop {
            let op = match self.peek() {
                TokKind::EqEq => BinOp::Eq,
                TokKind::Ne => BinOp::Ne,
                TokKind::Lt => BinOp::Lt,
                TokKind::Le => BinOp::Le,
                TokKind::Gt => BinOp::Gt,
                TokKind::Ge => BinOp::Ge,
                _ => break,
            };
            let line = self.line();
            self.bump();
            let right = self.parse_pipe()?;
            left = Expr { id: 0, kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_pipe(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_bitor()?;
        while *self.peek() == TokKind::PipeGt {
            let line = self.line();
            self.bump();
            let right = self.parse_bitor()?;
            let valid_rhs = matches!(right.kind, ExprKind::Call(..) | ExprKind::Var(_))
                || matches!(&right.kind, ExprKind::MethodCall(b, _, _) | ExprKind::Field(b, _) if matches!(b.kind, ExprKind::Var(_)));
            if !valid_rhs {
                return Err(format!("line {line}: expected a function name or call on the right side of `|>`"));
            }
            left = Expr { id: 0, kind: ExprKind::Pipe(Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_bitor(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_bitxor()?;
        while *self.peek() == TokKind::Pipe {
            let line = self.line();
            self.bump();
            let right = self.parse_bitxor()?;
            left = Expr { id: 0, kind: ExprKind::Binary(BinOp::BitOr, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_bitxor(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_bitand()?;
        while *self.peek() == TokKind::Caret {
            let line = self.line();
            self.bump();
            let right = self.parse_bitand()?;
            left = Expr { id: 0, kind: ExprKind::Binary(BinOp::BitXor, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_bitand(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_shift()?;
        while *self.peek() == TokKind::Amp {
            let line = self.line();
            self.bump();
            let right = self.parse_shift()?;
            left = Expr { id: 0, kind: ExprKind::Binary(BinOp::BitAnd, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_shift(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_add()?;
        loop {
            let op = match self.peek() {
                TokKind::Shl => BinOp::Shl,
                TokKind::Shr => BinOp::Shr,
                _ => break,
            };
            let line = self.line();
            self.bump();
            let right = self.parse_add()?;
            left = Expr { id: 0, kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_if_expr(&mut self, line: usize) -> Result<Expr, String> {
        let cond = self.parse_expr()?;
        self.open_untracked_block()?;
        let then_e = self.parse_expr()?;
        self.skip_newlines();
        self.close_untracked_block()?;
        let else_e = if *self.peek_after_newlines() == TokKind::Else {
            self.skip_newlines();
            self.bump();
            if *self.peek() == TokKind::If {
                let elif_line = self.line();
                self.bump();
                Some(Box::new(self.parse_if_expr(elif_line)?))
            } else {
                self.open_untracked_block()?;
                let e = self.parse_expr()?;
                self.skip_newlines();
                self.close_untracked_block()?;
                Some(Box::new(e))
            }
        } else {
            None
        };
        Ok(Expr { id: 0, kind: ExprKind::If(Box::new(cond), Box::new(then_e), else_e), line })
    }

    fn parse_match_expr_jump(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        match self.bump().kind {
            TokKind::Return => {
                if matches!(self.peek(), TokKind::Newline | TokKind::RBrace | TokKind::Comma) {
                    Ok(Stmt { kind: StmtKind::Return(None), line })
                } else {
                    let e = self.parse_expr()?;
                    Ok(Stmt { kind: StmtKind::Return(Some(e)), line })
                }
            }
            TokKind::Break => Ok(Stmt { kind: StmtKind::Break, line }),
            TokKind::Continue => Ok(Stmt { kind: StmtKind::Continue, line }),
            other => Err(format!("line {line}: unexpected token {:?}", other)),
        }
    }

    fn looks_like_map_lit(&mut self) -> bool {
        if *self.peek() != TokKind::LBrace {
            return false;
        }
        let saved_pos = self.pos;
        let saved_splits = self.shr_splits.len();
        let saved_spans = self.block_spans.len();
        let saved_stack = self.block_stack.len();
        self.bump();
        self.skip_newlines();
        let is_map = if *self.peek() == TokKind::RBrace {
            true
        } else if matches!(
            self.peek(),
            TokKind::Let
                | TokKind::Assert
                | TokKind::While
                | TokKind::For
                | TokKind::Break
                | TokKind::Continue
                | TokKind::Scope
                | TokKind::Defer
                | TokKind::Return
        ) || self.starts_lock_expr()
        {
            false
        } else if self.parse_expr().is_ok() {
            self.skip_newlines();
            *self.peek() == TokKind::Colon
        } else {
            false
        };
        self.restore_splits(saved_pos, saved_splits);
        self.block_spans.truncate(saved_spans);
        self.block_stack.truncate(saved_stack);
        is_map
    }

    fn parse_match_expr(&mut self, line: usize) -> Result<Expr, String> {
        let scrutinee = self.parse_expr()?;
        self.open_untracked_block()?;
        let mut arms = Vec::new();
        while !self.block_end() {
            let arm_line = self.line();
            let pattern = self.parse_pattern()?;
            let (stmts, value) = if *self.peek() == TokKind::FatArrow {
                self.bump();
                self.skip_newlines();
                match self.peek() {
                    TokKind::LBrace => {
                        if self.looks_like_map_lit() {
                            let expr = self.parse_expr()?;
                            (Vec::new(), Some(Box::new(expr)))
                        } else {
                            let mut body = self.parse_untracked_block()?;
                            if matches!(body.last(), Some(Stmt { kind: StmtKind::Expr(_), .. })) {
                                let Some(Stmt { kind: StmtKind::Expr(e), .. }) = body.pop() else { unreachable!() };
                                (body, Some(Box::new(e)))
                            } else {
                                (body, None)
                            }
                        }
                    }
                    TokKind::Return | TokKind::Break | TokKind::Continue => {
                        let stmt = self.parse_match_expr_jump()?;
                        (vec![stmt], None)
                    }
                    _ => {
                        let expr = self.parse_expr()?;
                        (Vec::new(), Some(Box::new(expr)))
                    }
                }
            } else {
                let mut body = self.parse_untracked_block()?;
                if matches!(body.last(), Some(Stmt { kind: StmtKind::Expr(_), .. })) {
                    let Some(Stmt { kind: StmtKind::Expr(e), .. }) = body.pop() else { unreachable!() };
                    (body, Some(Box::new(e)))
                } else {
                    (body, None)
                }
            };
            arms.push(MatchExprArm { pattern, stmts, value, line: arm_line });
            if *self.peek() == TokKind::Comma {
                self.bump();
            }
            self.skip_newlines();
        }
        self.close_untracked_block()?;
        Ok(Expr { id: 0, kind: ExprKind::Match(Box::new(scrutinee), arms), line })
    }

    fn starts_lock_expr(&self) -> bool {
        if !matches!(self.peek(), TokKind::Ident(s) if s == "lock") {
            return false;
        }
        let Some(next) = self.tokens.get(self.pos + 1) else {
            return false;
        };
        if matches!(
            next.kind,
            TokKind::Eq
                | TokKind::PlusEq
                | TokKind::MinusEq
                | TokKind::StarEq
                | TokKind::SlashEq
                | TokKind::Comma
                | TokKind::RParen
                | TokKind::RBracket
                | TokKind::RBrace
                | TokKind::Newline
                | TokKind::Eof
        ) {
            return false;
        }
        let mut depth = 0usize;
        let mut i = self.pos + 1;
        while let Some(tok) = self.tokens.get(i) {
            match &tok.kind {
                TokKind::LParen | TokKind::LBracket => depth += 1,
                TokKind::RParen | TokKind::RBracket => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                }
                TokKind::Ident(s) if depth == 0 && s == "as" && i > self.pos + 1 => return true,
                TokKind::LBrace | TokKind::RBrace | TokKind::Newline | TokKind::Eof if depth == 0 => {
                    return false;
                }
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_lock_header(&mut self) -> Result<(Expr, String, bool), String> {
        let line = self.line();
        self.bump();
        let prev = self.in_lock_target;
        self.in_lock_target = true;
        let mutex_res = self.parse_expr();
        self.in_lock_target = prev;
        let mutex = mutex_res?;
        match self.peek() {
            TokKind::Ident(s) if s == "as" => {
                self.bump();
            }
            other => return Err(format!("line {line}: expected `as` after `lock` expression, found {other:?}")),
        }
        let is_mut = if *self.peek() == TokKind::Mut {
            self.bump();
            true
        } else {
            false
        };
        let binding = self.ident()?;
        Ok((mutex, binding, is_mut))
    }

    fn parse_lock_expr(&mut self, line: usize) -> Result<Expr, String> {
        let (mutex, binding, is_mut) = self.parse_lock_header()?;
        let mut body = self.parse_untracked_block()?;
        let value = if matches!(body.last(), Some(Stmt { kind: StmtKind::Expr(_), .. })) {
            let Some(Stmt { kind: StmtKind::Expr(e), .. }) = body.pop() else { unreachable!() };
            Some(Box::new(e))
        } else {
            None
        };
        Ok(Expr {
            id: 0,
            kind: ExprKind::Lock {
                mutex: Box::new(mutex),
                binding,
                is_mut,
                stmts: body,
                value,
            },
            line,
        })
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                TokKind::Plus => BinOp::Add,
                TokKind::Minus => BinOp::Sub,
                _ => break,
            };
            let line = self.line();
            self.bump();
            let right = self.parse_mul()?;
            left = Expr { id: 0, kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                TokKind::Star => BinOp::Mul,
                TokKind::Slash => BinOp::Div,
                TokKind::Percent => BinOp::Mod,
                _ => break,
            };
            let line = self.line();
            self.bump();
            let right = self.parse_unary()?;
            left = Expr { id: 0, kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), line };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        let line = self.line();
        match self.peek() {
            TokKind::Minus => {
                self.bump();
                let e = self.parse_unary()?;
                Ok(Expr { id: 0, kind: ExprKind::Unary(UnOp::Neg, Box::new(e)), line })
            }
            TokKind::Not => {
                self.bump();
                let e = self.parse_unary()?;
                Ok(Expr { id: 0, kind: ExprKind::Unary(UnOp::Not, Box::new(e)), line })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek() {
                TokKind::Dot => {
                    let line = self.line();
                    self.bump();
                    match self.peek().clone() {
                        TokKind::Int(n) if n >= 0 => {
                            self.bump();
                            expr = Expr { id: 0, kind: ExprKind::Field(Box::new(expr), n.to_string()), line };
                        }
                        TokKind::Float(s) if !s.contains('e') && !s.contains('E') => {
                            let parts: Vec<&str> = s.split('.').collect();
                            if parts.len() == 2
                                && !parts[0].is_empty()
                                && !parts[1].is_empty()
                                && parts[0].bytes().all(|b| b.is_ascii_digit())
                                && parts[1].bytes().all(|b| b.is_ascii_digit())
                            {
                                self.bump();
                                let first = Expr { id: 0, kind: ExprKind::Field(Box::new(expr), parts[0].into()), line };
                                expr = Expr { id: 0, kind: ExprKind::Field(Box::new(first), parts[1].into()), line };
                            } else {
                                return Err(format!("line {line}: invalid tuple index `.{s}`"));
                            }
                        }
                        _ => {
                            let field = self.member_ident()?;
                            let base_var = match &expr.kind {
                                ExprKind::Var(v) => Some(v.clone()),
                                _ => None,
                            };
                            let targs = if base_var.is_some() {
                                self.try_parse_expr_type_args()
                            } else {
                                Vec::new()
                            };
                            if *self.peek() == TokKind::LParen {
                                self.bump();
                                let is_struct_lit = base_var.is_some()
                                    && matches!(self.peek(), TokKind::Ident(_))
                                    && self.tokens.get(self.pos + 1).is_some_and(|t| t.kind == TokKind::Colon);
                                if is_struct_lit {
                                    let mut fields = Vec::new();
                                    if *self.peek() != TokKind::RParen {
                                        loop {
                                            let fname = self.ident()?;
                                            self.expect(TokKind::Colon)?;
                                            let val = self.parse_expr()?;
                                            fields.push((fname, val));
                                            if *self.peek() == TokKind::Comma {
                                                self.bump();
                                                if *self.peek() == TokKind::RParen {
                                                    break;
                                                }
                                            } else {
                                                break;
                                            }
                                        }
                                    }
                                    self.expect(TokKind::RParen)?;
                                    let qname = format!("{}.{field}", base_var.unwrap());
                                    expr = Expr { id: 0, kind: ExprKind::StructLit(qname, targs, fields), line };
                                } else if !targs.is_empty() {
                                    let args = self.parse_call_args()?;
                                    let qname = format!("{}.{field}", base_var.unwrap());
                                    expr = Expr { id: 0, kind: ExprKind::Call(qname, targs, args), line };
                                } else {
                                    let args = self.parse_call_args()?;
                                    expr = Expr { id: 0, kind: ExprKind::MethodCall(Box::new(expr), field, args), line };
                                }
                            } else if !targs.is_empty() {
                                let qname = format!("{}.{field}", base_var.unwrap());
                                expr = Expr { id: 0, kind: ExprKind::TypeRef(qname, targs), line };
                            } else {
                                expr = Expr { id: 0, kind: ExprKind::Field(Box::new(expr), field), line };
                            }
                        }
                    }
                }
                TokKind::ColonColon => {
                    let line = self.line();
                    self.bump();
                    let variant = self.ident()?;
                    if *self.peek() == TokKind::LParen {
                        self.bump();
                        let args = self.parse_call_args()?;
                        expr = Expr { id: 0, kind: ExprKind::MethodCall(Box::new(expr), variant, args), line };
                    } else {
                        expr = Expr { id: 0, kind: ExprKind::Field(Box::new(expr), variant), line };
                    }
                }
                TokKind::LBracket => {
                    let line = self.line();
                    self.bump();
                    if *self.peek() == TokKind::DotDot {
                        self.bump();
                        let end = if *self.peek() == TokKind::RBracket {
                            None
                        } else {
                            Some(Box::new(self.parse_expr()?))
                        };
                        self.expect(TokKind::RBracket)?;
                        expr = Expr { id: 0, kind: ExprKind::Slice(Box::new(expr), None, end), line };
                    } else {
                        let first = self.parse_expr()?;
                        if *self.peek() == TokKind::DotDot {
                            self.bump();
                            let end = if *self.peek() == TokKind::RBracket {
                                None
                            } else {
                                Some(Box::new(self.parse_expr()?))
                            };
                            self.expect(TokKind::RBracket)?;
                            expr = Expr {
                                id: 0,
                                kind: ExprKind::Slice(Box::new(expr), Some(Box::new(first)), end),
                                line,
                            };
                        } else {
                            self.expect(TokKind::RBracket)?;
                            expr = Expr { id: 0, kind: ExprKind::Index(Box::new(expr), Box::new(first)), line };
                        }
                    }
                }
                TokKind::Question => {
                    let line = self.line();
                    self.bump();
                    expr = Expr { id: 0, kind: ExprKind::Try(Box::new(expr)), line };
                }
                TokKind::Ident(s)
                    if !self.in_lock_target
                        && s == "as"
                        && self
                            .tokens
                            .get(self.pos + 1)
                            .is_some_and(|t| matches!(t.kind, TokKind::Ident(_) | TokKind::LBracket)) =>
                {
                    return Err(format!(
                        "line {}: unexpected `as`; Magic uses cast calls like `u64(x)` instead of `x as u64`",
                        self.line()
                    ));
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        let line = self.line();
        if self.starts_lock_expr() {
            return self.parse_lock_expr(line);
        }
        match self.bump() {
            Token { kind: TokKind::Int(n), .. } => Ok(Expr { id: 0, kind: ExprKind::Int(n), line }),
            Token { kind: TokKind::Float(s), .. } => {
                let x = s.parse::<f64>().map_err(|_| format!("line {line}: invalid float {s}"))?;
                Ok(Expr { id: 0, kind: ExprKind::Float(x), line })
            }
            Token { kind: TokKind::True, .. } => Ok(Expr { id: 0, kind: ExprKind::Bool(true), line }),
            Token { kind: TokKind::False, .. } => Ok(Expr { id: 0, kind: ExprKind::Bool(false), line }),
            Token { kind: TokKind::Str(s), .. } => Ok(Expr { id: 0, kind: ExprKind::Str(s), line }),
            Token { kind: TokKind::RawStr(s, h), .. } => Ok(Expr { id: 0, kind: ExprKind::RawStr(s, h), line }),
            Token { kind: TokKind::If, .. } => self.parse_if_expr(line),
            Token { kind: TokKind::Match, .. } => self.parse_match_expr(line),
            Token { kind: TokKind::Arena, .. } => Ok(Expr { id: 0, kind: ExprKind::Var("arena".into()), line }),
            Token { kind: TokKind::InterpStr(parts), .. } => {
                let mut ast_parts = Vec::with_capacity(parts.len());
                for p in parts {
                    match p {
                        LexInterpPart::Text(t) => ast_parts.push(InterpPart::Text(t)),
                        LexInterpPart::Expr(src) => {
                            let toks = lexer::lex(&src).map_err(|e| format!("line {line}: invalid interpolation `{src}`: {e}"))?;
                            let mut sub = Parser::new(toks);
                            let mut expr = sub.parse_expr().map_err(|e| format!("line {line}: invalid interpolation `{src}`: {e}"))?;
                            if !matches!(sub.peek(), TokKind::Newline | TokKind::Eof) {
                                return Err(format!("line {line}: unexpected token in interpolation `{src}`: {:?}", sub.peek()));
                            }
                            set_expr_line(&mut expr, line);
                            ast_parts.push(InterpPart::Expr(expr));
                        }
                    }
                }
                Ok(Expr { id: 0, kind: ExprKind::Interp(ast_parts), line })
            }
            Token { kind: TokKind::LParen, .. } => {
                if *self.peek() == TokKind::RParen {
                    return Err(format!(
                        "line {line}: `()` is not a value in Magic; use `Ok()` for `Result<void, E>`"
                    ));
                }
                let first = self.parse_expr()?;
                if *self.peek() == TokKind::Comma {
                    let mut items = vec![first];
                    while *self.peek() == TokKind::Comma {
                        self.bump();
                        if *self.peek() == TokKind::RParen {
                            break;
                        }
                        items.push(self.parse_expr()?);
                    }
                    self.expect(TokKind::RParen)?;
                    if items.len() < 2 {
                        return Err(format!("line {line}: tuple literals require at least 2 elements"));
                    }
                    Ok(Expr { id: 0, kind: ExprKind::TupleLit(items), line })
                } else {
                    self.expect(TokKind::RParen)?;
                    Ok(first)
                }
            }
            Token { kind: TokKind::LBracket, .. } => {
                let mut items = Vec::new();
                if *self.peek() != TokKind::RBracket {
                    loop {
                        items.push(self.parse_expr()?);
                        if items.len() == 1 && *self.peek() == TokKind::ArraySep {
                            let length = self.array_length()?;
                            return Ok(Expr { id: 0, kind: ExprKind::ListLit(items, Some(length)), line });
                        }
                        if *self.peek() == TokKind::Comma {
                            self.bump();
                            if *self.peek() == TokKind::RBracket {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                self.expect(TokKind::RBracket)?;
                Ok(Expr { id: 0, kind: ExprKind::ListLit(items, None), line })
            }
            Token { kind: TokKind::LBrace, .. } => {
                let mut entries = Vec::new();
                self.skip_newlines();
                while *self.peek() != TokKind::RBrace {
                    let k = self.parse_expr()?;
                    self.skip_newlines();
                    self.expect(TokKind::Colon)?;
                    self.skip_newlines();
                    let v = self.parse_expr()?;
                    entries.push((k, v));
                    self.skip_newlines();
                    if *self.peek() != TokKind::Comma {
                        break;
                    }
                    self.bump();
                    self.skip_newlines();
                }
                self.expect(TokKind::RBrace)?;
                Ok(Expr { id: 0, kind: ExprKind::MapLit(entries), line })
            }
            Token { kind: TokKind::Pipe, .. } => {
                let mut params = Vec::new();
                if *self.peek() != TokKind::Pipe {
                    loop {
                        params.push(self.ident()?);
                        if *self.peek() == TokKind::Comma {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                }
                self.expect(TokKind::Pipe)?;
                let body = self.parse_expr()?;
                Ok(Expr { id: 0, kind: ExprKind::Lambda(params, Box::new(body)), line })
            }
            Token { kind: TokKind::Spawn, .. } if *self.peek() == TokKind::LParen => {
                self.bump();
                let args = self.parse_call_args()?;
                Ok(Expr { id: 0, kind: ExprKind::Call("spawn".into(), Vec::new(), args), line })
            }
            Token { kind: TokKind::Ident(name), .. } => {
                if (name == "forall" || name == "exists")
                    && matches!(self.peek(), TokKind::Ident(_))
                    && self.tokens.get(self.pos + 1).is_some_and(|t| t.kind == TokKind::In)
                {
                    let is_forall = name == "forall";
                    let var = self.ident()?;
                    self.expect(TokKind::In)?;
                    let start = self.parse_expr()?;
                    let inclusive = match self.peek() {
                        TokKind::DotDot => false,
                        TokKind::DotDotEq => true,
                        other => {
                            return Err(format!(
                                "line {}: expected `..` or `..=` in `{name}` range, found {:?}",
                                self.line(),
                                other
                            ));
                        }
                    };
                    self.bump();
                    let end = self.parse_expr()?;
                    self.open_untracked_block()?;
                    let body = self.parse_expr()?;
                    self.skip_newlines();
                    self.close_untracked_block()?;
                    return Ok(Expr {
                        id: 0,
                        kind: ExprKind::Quantifier {
                            is_forall,
                            var,
                            start: Box::new(start),
                            end: Box::new(end),
                            inclusive,
                            body: Box::new(body),
                        },
                        line,
                    });
                }
                let targs = self.try_parse_expr_type_args();
                if *self.peek() == TokKind::LParen {
                    self.bump();
                    let is_struct_lit = matches!(self.peek(), TokKind::Ident(_))
                        && self.tokens.get(self.pos + 1).is_some_and(|t| t.kind == TokKind::Colon);
                    if is_struct_lit {
                        let mut fields = Vec::new();
                        if *self.peek() != TokKind::RParen {
                            loop {
                                let fname = self.ident()?;
                                self.expect(TokKind::Colon)?;
                                let val = self.parse_expr()?;
                                fields.push((fname, val));
                                if *self.peek() == TokKind::Comma {
                                    self.bump();
                                    if *self.peek() == TokKind::RParen {
                                        break;
                                    }
                                } else {
                                    break;
                                }
                            }
                        }
                        self.expect(TokKind::RParen)?;
                        Ok(Expr { id: 0, kind: ExprKind::StructLit(name, targs, fields), line })
                    } else {
                        let args = self.parse_call_args()?;
                        if name == "old" && targs.is_empty() {
                            if args.len() != 1 || args[0].is_move || args[0].is_mut {
                                return Err(format!("line {line}: `old(...)` takes exactly 1 expression argument"));
                            }
                            let inner = args.into_iter().next().unwrap().expr;
                            Ok(Expr { id: 0, kind: ExprKind::Old(Box::new(inner)), line })
                        } else {
                            Ok(Expr { id: 0, kind: ExprKind::Call(name, targs, args), line })
                        }
                    }
                } else if !targs.is_empty() {
                    Ok(Expr { id: 0, kind: ExprKind::TypeRef(name, targs), line })
                } else {
                    Ok(Expr { id: 0, kind: ExprKind::Var(name), line })
                }
            }
            other => Err(format!("line {}: unexpected token {:?}", other.line, other.kind)),
        }
    }
}

fn set_expr_line(expr: &mut Expr, line: usize) {
    expr.line = line;
    match &mut expr.kind {
        ExprKind::Field(b, _) | ExprKind::Unary(_, b) | ExprKind::Try(b) | ExprKind::Old(b) => {
            set_expr_line(b, line)
        }
        ExprKind::Quantifier { start, end, body, .. } => {
            set_expr_line(start, line);
            set_expr_line(end, line);
            set_expr_line(body, line);
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::Pipe(a, b) => {
            set_expr_line(a, line);
            set_expr_line(b, line);
        }
        ExprKind::Slice(base, start, end) => {
            set_expr_line(base, line);
            if let Some(s) = start {
                set_expr_line(s, line);
            }
            if let Some(e) = end {
                set_expr_line(e, line);
            }
        }
        ExprKind::If(c, t, e) => {
            set_expr_line(c, line);
            set_expr_line(t, line);
            if let Some(el) = e {
                set_expr_line(el, line);
            }
        }
        ExprKind::Match(scrut, arms) => {
            set_expr_line(scrut, line);
            for arm in arms {
                if let Some(v) = &mut arm.value {
                    set_expr_line(v, line);
                }
            }
        }
        ExprKind::Lock { mutex, value, .. } => {
            set_expr_line(mutex, line);
            if let Some(v) = value {
                set_expr_line(v, line);
            }
        }
        ExprKind::MethodCall(b, _, args) => {
            set_expr_line(b, line);
            for a in args {
                set_expr_line(&mut a.expr, line);
            }
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for it in items {
                set_expr_line(it, line);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                set_expr_line(k, line);
                set_expr_line(v, line);
            }
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    set_expr_line(e, line);
                }
            }
        }
        ExprKind::Lambda(_, body) => set_expr_line(body, line),
        ExprKind::StructLit(_, _, fs) => {
            for (_, v) in fs {
                set_expr_line(v, line);
            }
        }
        ExprKind::Call(_, _, args) => {
            for a in args {
                set_expr_line(&mut a.expr, line);
            }
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::RawStr(_, _)
        | ExprKind::Var(_)
        | ExprKind::TypeRef(_, _) => {}
    }
}

pub fn resolve_program_enums(prog: &mut Program) {
    let enum_names: HashSet<String> = prog.enums.iter().map(|e| e.name.clone()).collect();
    for s in &mut prog.structs {
        for f in &mut s.fields {
            resolve_enum_type(&mut f.ty, &enum_names);
            if let Some(ref mut ja) = f.json {
                if let Some(ref mut def_expr) = ja.default {
                    resolve_expr_enums(def_expr, &enum_names);
                }
            }
        }
        for inv in &mut s.invariants {
            resolve_expr_enums(inv, &enum_names);
        }
    }
    for e in &mut prog.enums {
        for v in &mut e.variants {
            for ft in &mut v.fields {
                resolve_enum_type(ft, &enum_names);
            }
        }
    }
    for tr in &mut prog.traits {
        for m in &mut tr.methods {
            resolve_func_enums(m, &enum_names);
        }
    }
    for imp in &mut prog.impls {
        for m in &mut imp.methods {
            resolve_func_enums(m, &enum_names);
        }
    }
    for f in &mut prog.funcs {
        resolve_func_enums(f, &enum_names);
    }
    for t in &mut prog.tests {
        resolve_stmt_enums(&mut t.body, &enum_names);
    }
    for fz in &mut prog.fuzzes {
        resolve_stmt_enums(&mut fz.body, &enum_names);
    }
}

fn resolve_func_enums(f: &mut FuncDef, enums: &HashSet<String>) {
    for p in &mut f.params {
        resolve_enum_type(&mut p.ty, enums);
    }
    resolve_enum_type(&mut f.ret, enums);
    for req in &mut f.requires {
        resolve_expr_enums(req, enums);
    }
    for ens in &mut f.ensures {
        resolve_expr_enums(ens, enums);
    }
    resolve_stmt_enums(&mut f.body, enums);
}

fn resolve_stmt_enums(stmts: &mut [Stmt], enums: &HashSet<String>) {
    for s in stmts {
        match &mut s.kind {
            StmtKind::Let(_, _, Some(ty), e) | StmtKind::LetTuple(_, Some(ty), e) => {
                resolve_enum_type(ty, enums);
                resolve_expr_enums(e, enums);
            }
            StmtKind::Let(_, _, None, e)
            | StmtKind::LetTuple(_, None, e)
            | StmtKind::Assign(_, e)
            | StmtKind::Assert(e)
            | StmtKind::Expr(e) => {
                resolve_expr_enums(e, enums);
            }
            StmtKind::FieldAssign(b, _, v) => {
                resolve_expr_enums(b, enums);
                resolve_expr_enums(v, enums);
            }
            StmtKind::IndexAssign(b, i, v) => {
                resolve_expr_enums(b, enums);
                resolve_expr_enums(i, enums);
                resolve_expr_enums(v, enums);
            }
            StmtKind::CompoundAssign(target, _, v) => {
                match target {
                    CompoundTarget::Var(_) => {}
                    CompoundTarget::Field(b, _) => resolve_expr_enums(b, enums),
                    CompoundTarget::Index(b, i) => {
                        resolve_expr_enums(b, enums);
                        resolve_expr_enums(i, enums);
                    }
                }
                resolve_expr_enums(v, enums);
            }
            StmtKind::If(c, t, e) => {
                resolve_expr_enums(c, enums);
                resolve_stmt_enums(t, enums);
                resolve_stmt_enums(e, enums);
            }
            StmtKind::While(c, invs, b) => {
                resolve_expr_enums(c, enums);
                for inv in invs {
                    resolve_expr_enums(inv, enums);
                }
                resolve_stmt_enums(b, enums);
            }
            StmtKind::WhileLet { expr, body, .. } => {
                resolve_expr_enums(expr, enums);
                resolve_stmt_enums(body, enums);
            }
            StmtKind::For(_, iter, invs, b) => {
                resolve_expr_enums(iter, enums);
                for inv in invs {
                    resolve_expr_enums(inv, enums);
                }
                resolve_stmt_enums(b, enums);
            }
            StmtKind::ForRange(_, start, end, _, invs, b) => {
                resolve_expr_enums(start, enums);
                resolve_expr_enums(end, enums);
                for inv in invs {
                    resolve_expr_enums(inv, enums);
                }
                resolve_stmt_enums(b, enums);
            }
            StmtKind::Arena(b) | StmtKind::Scope(b) | StmtKind::Defer(b) | StmtKind::Handle(_, _, b) | StmtKind::Block(b) => {
                resolve_stmt_enums(b, enums);
            }
            StmtKind::Lock { mutex, body, .. } => {
                resolve_expr_enums(mutex, enums);
                resolve_stmt_enums(body, enums);
            }
            StmtKind::Match(scrut, arms) => {
                resolve_expr_enums(scrut, enums);
                for arm in arms {
                    resolve_stmt_enums(&mut arm.body, enums);
                }
            }
            StmtKind::Spawn(_, args) => {
                for a in args {
                    resolve_expr_enums(&mut a.expr, enums);
                }
            }
            StmtKind::Return(Some(e)) => resolve_expr_enums(e, enums),
            _ => {}
        }
    }
}

fn resolve_expr_enums(expr: &mut Expr, enums: &HashSet<String>) {
    match &mut expr.kind {
        ExprKind::Field(b, _) | ExprKind::Unary(_, b) | ExprKind::Try(b) | ExprKind::Old(b) => {
            resolve_expr_enums(b, enums)
        }
        ExprKind::Quantifier { start, end, body, .. } => {
            resolve_expr_enums(start, enums);
            resolve_expr_enums(end, enums);
            resolve_expr_enums(body, enums);
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::Pipe(a, b) => {
            resolve_expr_enums(a, enums);
            resolve_expr_enums(b, enums);
        }
        ExprKind::Slice(base, start, end) => {
            resolve_expr_enums(base, enums);
            if let Some(s) = start {
                resolve_expr_enums(s, enums);
            }
            if let Some(e) = end {
                resolve_expr_enums(e, enums);
            }
        }
        ExprKind::If(c, t, e) => {
            resolve_expr_enums(c, enums);
            resolve_expr_enums(t, enums);
            if let Some(el) = e {
                resolve_expr_enums(el, enums);
            }
        }
        ExprKind::Match(scrut, arms) => {
            resolve_expr_enums(scrut, enums);
            for arm in arms {
                resolve_stmt_enums(&mut arm.stmts, enums);
                if let Some(v) = &mut arm.value {
                    resolve_expr_enums(v, enums);
                }
            }
        }
        ExprKind::Lock { mutex, stmts, value, .. } => {
            resolve_expr_enums(mutex, enums);
            resolve_stmt_enums(stmts, enums);
            if let Some(v) = value {
                resolve_expr_enums(v, enums);
            }
        }
        ExprKind::MethodCall(b, _, args) => {
            resolve_expr_enums(b, enums);
            for a in args {
                resolve_expr_enums(&mut a.expr, enums);
            }
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for it in items {
                resolve_expr_enums(it, enums);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                resolve_expr_enums(k, enums);
                resolve_expr_enums(v, enums);
            }
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    resolve_expr_enums(e, enums);
                }
            }
        }
        ExprKind::Lambda(_, body) => resolve_expr_enums(body, enums),
        ExprKind::StructLit(_, targs, fs) => {
            for t in targs {
                resolve_enum_type(t, enums);
            }
            for (_, v) in fs {
                resolve_expr_enums(v, enums);
            }
        }
        ExprKind::Call(_, targs, args) => {
            for t in targs {
                resolve_enum_type(t, enums);
            }
            for a in args {
                resolve_expr_enums(&mut a.expr, enums);
            }
        }
        ExprKind::TypeRef(_, targs) => {
            for t in targs {
                resolve_enum_type(t, enums);
            }
        }
        _ => {}
    }
}

fn resolve_enum_type(ty: &mut Type, enums: &HashSet<String>) {
    match ty {
        Type::Struct(name) if enums.contains(name) => {
            *ty = Type::Enum(name.clone());
        }
        Type::List(inner)
        | Type::Set(inner)
        | Type::Chan(inner)
        | Type::Mutex(inner)
        | Type::Option(inner)
        | Type::Pool(inner)
        | Type::Id(inner)
        | Type::Table(inner)
        | Type::Idx(inner) => {
            resolve_enum_type(inner, enums)
        }
        Type::Map(k, v) => {
            resolve_enum_type(k, enums);
            resolve_enum_type(v, enums);
        }
        Type::Result(ok, err) => {
            resolve_enum_type(ok, enums);
            resolve_enum_type(err, enums);
        }
        Type::Tuple(elems) => {
            for e in elems {
                resolve_enum_type(e, enums);
            }
        }
        Type::Generic(_, args) => {
            for a in args {
                resolve_enum_type(a, enums);
            }
        }
        _ => {}
    }
}
