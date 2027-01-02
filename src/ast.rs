#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimdKind {
    U8x16,
    U8x32,
    I64x4,
    F32x4,
    F32x8,
    F64x2,
}

#[allow(dead_code)]
impl SimdKind {
    pub fn lanes(self) -> usize {
        match self {
            SimdKind::U8x16 => 16,
            SimdKind::U8x32 => 32,
            SimdKind::I64x4 => 4,
            SimdKind::F32x4 => 4,
            SimdKind::F32x8 => 8,
            SimdKind::F64x2 => 2,
        }
    }

    pub fn lane(self) -> Type {
        match self {
            SimdKind::U8x16 | SimdKind::U8x32 => Type::U8,
            SimdKind::I64x4 => Type::I64,
            SimdKind::F32x4 | SimdKind::F32x8 => Type::F32,
            SimdKind::F64x2 => Type::F64,
        }
    }

    pub fn is_byte(self) -> bool {
        matches!(self.lane(), Type::U8)
    }

    pub fn byte_size(self) -> usize {
        self.lanes() * self.lane().elem_byte_size()
    }

    pub fn name(self) -> &'static str {
        match self {
            SimdKind::U8x16 => "u8x16",
            SimdKind::U8x32 => "u8x32",
            SimdKind::I64x4 => "i64x4",
            SimdKind::F32x4 => "f32x4",
            SimdKind::F32x8 => "f32x8",
            SimdKind::F64x2 => "f64x2",
        }
    }

    pub fn from_name(name: &str) -> Option<SimdKind> {
        match name {
            "u8x16" => Some(SimdKind::U8x16),
            "u8x32" => Some(SimdKind::U8x32),
            "i64x4" => Some(SimdKind::I64x4),
            "f32x4" => Some(SimdKind::F32x4),
            "f32x8" => Some(SimdKind::F32x8),
            "f64x2" => Some(SimdKind::F64x2),
            _ => None,
        }
    }

    pub fn from_lane(lane: &Type, count: u8) -> Option<SimdKind> {
        match (lane, count) {
            (Type::U8, 16) => Some(SimdKind::U8x16),
            (Type::U8, 32) => Some(SimdKind::U8x32),
            (Type::I64, 4) => Some(SimdKind::I64x4),
            (Type::F32, 4) => Some(SimdKind::F32x4),
            (Type::F32, 8) => Some(SimdKind::F32x8),
            (Type::F64, 2) => Some(SimdKind::F64x2),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum Type {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Bool,
    Str,
    StrBuf,
    File,
    Context,
    Bytes,
    Void,
    Unknown,
    Error,
    Struct(String),
    Enum(String),
    List(Box<Type>),
    Array(Box<Type>, usize),
    BytesView,
    StrView,
    Map(Box<Type>, Box<Type>),
    Set(Box<Type>),
    Chan(Box<Type>),
    Mutex(Box<Type>),
    Result(Box<Type>, Box<Type>),
    Option(Box<Type>),
    Pool(Box<Type>),
    Id(Box<Type>),
    Table(Box<Type>),
    Idx(Box<Type>),
    Tuple(Vec<Type>),
    Generic(String, Vec<Type>),
    Simd(SimdKind),
    Mask(u8),
    ArenaRef(Box<Type>),
}

#[allow(dead_code)]
impl Type {
    pub fn display(&self) -> String {
        self.display_with(&str::to_owned)
    }

    pub fn display_with(&self, name: &impl Fn(&str) -> String) -> String {
        match self {
            Type::I8 => "i8".into(),
            Type::I16 => "i16".into(),
            Type::I32 => "i32".into(),
            Type::I64 => "i64".into(),
            Type::U8 => "u8".into(),
            Type::U16 => "u16".into(),
            Type::U32 => "u32".into(),
            Type::U64 => "u64".into(),
            Type::F32 => "f32".into(),
            Type::F64 => "f64".into(),
            Type::Bool => "bool".into(),
            Type::Str => "str".into(),
            Type::StrBuf => "StrBuf".into(),
            Type::File => "File".into(),
            Type::Context => "Context".into(),
            Type::Bytes => "bytes".into(),
            Type::Void => "void".into(),
            Type::Unknown => "_".into(),
            Type::Error => "!".into(),
            Type::Struct(s) | Type::Enum(s) => name(s),
            Type::Array(inner, n) => format!("[{}; {n}]", inner.display_with(name)),
            Type::BytesView => "BytesView".into(),
            Type::StrView => "StrView".into(),
            Type::List(inner) => format!("[{}]", inner.display_with(name)),
            Type::Map(k, v) => format!("Map<{}, {}>", k.display_with(name), v.display_with(name)),
            Type::Set(inner) => format!("Set<{}>", inner.display_with(name)),
            Type::Chan(inner) => format!("chan<{}>", inner.display_with(name)),
            Type::Mutex(inner) => format!("Mutex<{}>", inner.display_with(name)),
            Type::Result(ok, err) => format!("Result<{}, {}>", ok.display_with(name), err.display_with(name)),
            Type::Option(inner) => format!("Option<{}>", inner.display_with(name)),
            Type::Pool(inner) => format!("Pool<{}>", inner.display_with(name)),
            Type::Id(inner) => format!("Id<{}>", inner.display_with(name)),
            Type::Table(inner) => format!("Table<{}>", inner.display_with(name)),
            Type::Idx(inner) => format!("Idx<{}>", inner.display_with(name)),
            Type::Tuple(elems) => {
                let ps: Vec<String> = elems.iter().map(|ty| ty.display_with(name)).collect();
                format!("({})", ps.join(", "))
            }
            Type::Generic(base, args) => {
                let ps: Vec<String> = args.iter().map(|ty| ty.display_with(name)).collect();
                format!("{}<{}>", name(base), ps.join(", "))
            }
            Type::Simd(kind) => kind.name().into(),
            Type::Mask(lanes) => format!("mask{lanes}"),
            Type::ArenaRef(inner) => format!("ArenaRef<{}>", inner.display_with(name)),
        }
    }

    pub fn matches(&self, other: &Type) -> bool {
        match (self, other) {
            (Type::Unknown, _) | (_, Type::Unknown) => true,
            (Type::Error, _) | (_, Type::Error) => true,
            (Type::Array(a, n), Type::Array(b, m)) => n == m && a.matches(b),
            (Type::List(a), Type::List(b)) => a.matches(b),
            (Type::Map(k1, v1), Type::Map(k2, v2)) => k1.matches(k2) && v1.matches(v2),
            (Type::Set(a), Type::Set(b)) => a.matches(b),
            (Type::Chan(a), Type::Chan(b)) => a.matches(b),
            (Type::Mutex(a), Type::Mutex(b)) => a.matches(b),
            (Type::Result(a1, e1), Type::Result(a2, e2)) => a1.matches(a2) && e1.matches(e2),
            (Type::Option(a), Type::Option(b)) => a.matches(b),
            (Type::Pool(a), Type::Pool(b)) => a.matches(b),
            (Type::Id(a), Type::Id(b)) => a.matches(b),
            (Type::Table(a), Type::Table(b)) => a.matches(b),
            (Type::Idx(a), Type::Idx(b)) => a.matches(b),
            (Type::Tuple(a), Type::Tuple(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.matches(y))
            }
            (Type::Generic(n1, a1), Type::Generic(n2, a2)) => {
                n1 == n2 && a1.len() == a2.len() && a1.iter().zip(a2).all(|(x, y)| x.matches(y))
            }
            (Type::Mask(a), Type::Mask(b)) => a == b,
            (Type::ArenaRef(a), Type::ArenaRef(b)) => a.matches(b),
            _ => self == other,
        }
    }

    pub fn is_int(&self) -> bool {
        matches!(
            self,
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::U8 | Type::U16 | Type::U32 | Type::U64
        )
    }

    pub fn is_signed_int(&self) -> bool {
        matches!(self, Type::I8 | Type::I16 | Type::I32 | Type::I64)
    }

    pub fn int_bounds(&self) -> Option<(i128, i128)> {
        match self {
            Type::I8 => Some((i8::MIN as i128, i8::MAX as i128)),
            Type::I16 => Some((i16::MIN as i128, i16::MAX as i128)),
            Type::I32 => Some((i32::MIN as i128, i32::MAX as i128)),
            Type::I64 => Some((i64::MIN as i128, i64::MAX as i128)),
            Type::U8 => Some((0, u8::MAX as i128)),
            Type::U16 => Some((0, u16::MAX as i128)),
            Type::U32 => Some((0, u32::MAX as i128)),
            Type::U64 => Some((0, u64::MAX as i128)),
            _ => None,
        }
    }

    pub fn int_bit_width(&self) -> Option<u32> {
        match self {
            Type::I8 | Type::U8 => Some(8),
            Type::I16 | Type::U16 => Some(16),
            Type::I32 | Type::U32 => Some(32),
            Type::I64 | Type::U64 => Some(64),
            _ => None,
        }
    }

    pub fn elem_byte_size(&self) -> usize {
        match self {
            Type::I8 | Type::U8 | Type::Bool | Type::Void => 1,
            Type::I16 | Type::U16 => 2,
            Type::I32 | Type::U32 | Type::F32 | Type::Idx(_) => 4,
            Type::Simd(kind) => kind.byte_size(),
            Type::Mask(lanes) => (*lanes as usize).div_ceil(8),
            _ => 8,
        }
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Type::F32 | Type::F64)
    }

    pub fn is_numeric(&self) -> bool {
        self.is_int() || self.is_float()
    }

    pub fn is_view(&self) -> bool {
        matches!(self, Type::BytesView | Type::StrView)
    }

    pub fn is_scalar(&self) -> bool {
        self.is_numeric() || matches!(self, Type::Bool | Type::Void | Type::Str | Type::StrBuf | Type::File | Type::Id(_) | Type::Idx(_))
    }

    pub fn is_simd(&self) -> bool {
        matches!(self, Type::Simd(_))
    }

    pub fn is_mask(&self) -> bool {
        matches!(self, Type::Mask(_))
    }

    pub fn is_handle(&self) -> bool {
        match self {
            Type::ArenaRef(_) => true,
            Type::Struct(_) | Type::Enum(_) | Type::Tuple(_) => false,
            Type::Array(inner, _) | Type::List(inner) | Type::Option(inner) | Type::Idx(inner) => inner.is_handle(),
            _ => false,
        }
    }

    pub fn is_map_key(&self) -> bool {
        self.is_int() || matches!(self, Type::Str | Type::Bool | Type::Unknown | Type::Idx(_))
    }
}

pub fn fmt_float(x: f64) -> String {
    let s = x.to_string();
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

pub fn demangle_module_name(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix("__mgm") {
        if let Some(idx) = rest.find("__") {
            if idx > 0 && rest[..idx].bytes().all(|b| b.is_ascii_digit()) {
                return &rest[idx + 2..];
            }
        }
    }
    name
}

#[derive(Debug, Clone)]
pub struct ImportDef {
    pub path: String,
    pub alias: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnumJsonCase {
    Exact,
    Lowercase,
    Uppercase,
    SnakeCase,
}

pub fn to_snake_case(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                let prev = chars[i - 1];
                let next_is_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
                if prev.is_ascii_lowercase()
                    || prev.is_ascii_digit()
                    || (prev.is_ascii_uppercase() && next_is_lower)
                {
                    out.push('_');
                }
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

impl EnumJsonCase {
    pub fn format_variant(self, name: &str) -> String {
        match self {
            EnumJsonCase::Exact => name.to_string(),
            EnumJsonCase::Lowercase => name.to_ascii_lowercase(),
            EnumJsonCase::Uppercase => name.to_ascii_uppercase(),
            EnumJsonCase::SnakeCase => to_snake_case(name),
        }
    }

    pub fn attr_name(self) -> Option<&'static str> {
        match self {
            EnumJsonCase::Exact => None,
            EnumJsonCase::Lowercase => Some("lowercase"),
            EnumJsonCase::Uppercase => Some("UPPERCASE"),
            EnumJsonCase::SnakeCase => Some("snake_case"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FieldJsonAttr {
    pub rename: Option<String>,
    pub default: Option<Expr>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct FieldDef {
    pub name: String,
    pub ty: Type,
    pub json: Option<FieldJsonAttr>,
    pub line: usize,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct StructDef {
    pub source_file: Option<String>,
    pub name: String,
    pub type_params: Vec<String>,
    pub linear: bool,
    pub value: bool,
    pub opaque: bool,
    pub fields: Vec<FieldDef>,
    pub invariants: Vec<Expr>,
    pub module: Option<String>,
    pub line: usize,
}

impl StructDef {
    pub fn has_default_zero_field(&self, field_name: &str) -> bool {
        if field_name != "workers" {
            return false;
        }
        if self.name != "ServerConfig" && !self.name.ends_with("__ServerConfig") {
            return false;
        }
        let expected = [
            "max_body_bytes",
            "read_timeout_ms",
            "write_timeout_ms",
            "idle_timeout_ms",
            "max_connections",
            "workers",
        ];
        self.fields.len() == expected.len()
            && self.fields.iter().zip(expected.iter()).all(|(f, n)| f.name == *n && f.ty == Type::I64)
    }
}

#[derive(Debug, Clone)]
pub struct VariantDef {
    pub name: String,
    pub fields: Vec<Type>,
    pub line: usize,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<VariantDef>,
    pub json_case: Option<EnumJsonCase>,
    pub json_attr_line: Option<usize>,
    pub module: Option<String>,
    pub line: usize,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct TraitDef {
    pub is_effect: bool,
    pub name: String,
    pub methods: Vec<FuncDef>,
    pub module: Option<String>,
    pub line: usize,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ImplDef {
    pub trait_name: Option<String>,
    pub struct_name: String,
    pub type_params: Vec<String>,
    pub methods: Vec<FuncDef>,
    pub module: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ParamAccess {
    #[default]
    Legacy,
    Readonly,
    NoaliasReadonly,
    NoaliasMut,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub access: ParamAccess,
    pub name: String,
    pub is_move: bool,
    pub is_mut: bool,
    pub ty: Type,
}

#[derive(Debug, Clone)]
pub struct FuncDef {
    pub drop_target: Option<Type>,
    pub name: String,
    pub is_priv: bool,
    pub extern_c: Option<String>,
    pub type_params: Vec<String>,
    pub type_bounds: Vec<(String, Vec<String>)>,
    pub params: Vec<Param>,
    pub ret: Type,
    pub needs: Vec<String>,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub body: Vec<Stmt>,
    pub module: Option<String>,
    pub source_file: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct TestProvider {
    pub name: String,
    pub args: Vec<Expr>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct TestDef {
    pub name: String,
    pub providers: Vec<TestProvider>,
    pub body: Vec<Stmt>,
    pub module: Option<String>,
    pub source_file: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct FuzzParam {
    pub name: String,
    pub ty: Type,
    pub range: Option<(i128, i128)>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct FuzzDef {
    pub name: String,
    pub params: Vec<FuzzParam>,
    pub body: Vec<Stmt>,
    pub module: Option<String>,
    pub source_file: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub enum TopItem {
    Import(ImportDef),
    Module(String, Vec<TopItem>, usize),
    Struct(StructDef),
    Enum(EnumDef),
    Trait(TraitDef),
    Impl(ImplDef),
    Func(FuncDef),
    Test(TestDef),
    Fuzz(FuzzDef),
}

#[derive(Debug, Clone)]
pub struct Program {
    pub imports: Vec<ImportDef>,
    pub items: Vec<TopItem>,
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    pub traits: Vec<TraitDef>,
    pub impls: Vec<ImplDef>,
    pub funcs: Vec<FuncDef>,
    pub tests: Vec<TestDef>,
    pub fuzzes: Vec<FuzzDef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Implies,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone)]
pub struct CallArg {
    pub is_move: bool,
    pub is_mut: bool,
    pub expr: Expr,
}

#[derive(Debug, Clone)]
pub enum InterpPart {
    Text(String),
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub id: usize,
    pub kind: ExprKind,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
    RawStr(String, usize),
    Interp(Vec<InterpPart>),
    Var(String),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>),
    MethodCall(Box<Expr>, String, Vec<CallArg>),
    ListLit(Vec<Expr>, Option<usize>),
    TupleLit(Vec<Expr>),
    MapLit(Vec<(Expr, Expr)>),
    Lambda(Vec<String>, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    StructLit(String, Vec<Type>, Vec<(String, Expr)>),
    Call(String, Vec<Type>, Vec<CallArg>),
    TypeRef(String, Vec<Type>),
    Try(Box<Expr>),
    Old(Box<Expr>),
    Quantifier {
        is_forall: bool,
        var: String,
        start: Box<Expr>,
        end: Box<Expr>,
        inclusive: bool,
        body: Box<Expr>,
    },
    If(Box<Expr>, Box<Expr>, Option<Box<Expr>>),
    Match(Box<Expr>, Vec<MatchExprArm>),
    Lock {
        mutex: Box<Expr>,
        binding: String,
        is_mut: bool,
        stmts: Vec<Stmt>,
        value: Option<Box<Expr>>,
    },
    Pipe(Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone)]
pub struct MatchExprArm {
    pub pattern: Pattern,
    pub stmts: Vec<Stmt>,
    pub value: Option<Box<Expr>>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Wildcard,
    Int(i128),
    Bool(bool),
    Variant(Option<String>, String, Vec<String>),
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Vec<Stmt>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub enum CompoundTarget {
    Var(String),
    Field(Expr, String),
    Index(Expr, Expr),
}

#[derive(Debug, Clone)]
pub struct TupleBind {
    pub name: String,
    pub is_mut: bool,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Let(String, bool, Option<Type>, Expr),
    ScopedLet(String, bool, Option<Type>, Expr),
    Handle(String, Expr, Vec<Stmt>),
    Block(Vec<Stmt>),
    LetTuple(Vec<TupleBind>, Option<Type>, Expr),
    Assign(String, Expr),
    FieldAssign(Expr, String, Expr),
    IndexAssign(Expr, Expr, Expr),
    CompoundAssign(CompoundTarget, BinOp, Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Expr>, Vec<Stmt>),
    WhileLet {
        pat: Pattern,
        expr: Expr,
        body: Vec<Stmt>,
    },
    For(String, Expr, Vec<Expr>, Vec<Stmt>),
    ForRange(String, Expr, Expr, bool, Vec<Expr>, Vec<Stmt>),
    Break,
    Continue,
    Match(Expr, Vec<MatchArm>),
    Arena(Vec<Stmt>),
    Scope(Vec<Stmt>),
    Lock {
        mutex: Expr,
        binding: String,
        is_mut: bool,
        body: Vec<Stmt>,
    },
    Spawn(String, Vec<CallArg>),
    Defer(Vec<Stmt>),
    Assert(Expr),
    Return(Option<Expr>),
    Expr(Expr),
}

pub fn escape_str_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            other => out.push(other),
        }
    }
    out
}

pub fn escape_fstr_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            other => out.push(other),
        }
    }
    out
}

impl Expr {
    pub fn fmt_clean(&self) -> String {
        self.fmt_clean_with(&str::to_owned)
    }

    pub fn fmt_clean_with(&self, display_name: &impl Fn(&str) -> String) -> String {
        match &self.kind {
            ExprKind::Int(n) => n.to_string(),
            ExprKind::Float(x) => fmt_float(*x),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::Str(s) => format!("\"{}\"", escape_str_text(s)),
            ExprKind::RawStr(s, hashes) => {
                let h = "#".repeat(*hashes);
                format!("r{h}\"{s}\"{h}")
            }
            ExprKind::Interp(parts) => {
                let mut out = String::from("f\"");
                for p in parts {
                    match p {
                        InterpPart::Text(t) => out.push_str(&escape_fstr_text(t)),
                        InterpPart::Expr(e) => {
                            out.push('{');
                            out.push_str(&e.fmt_clean_with(display_name));
                            out.push('}');
                        }
                    }
                }
                out.push('"');
                out
            }
            ExprKind::Var(v) => display_name(v),
            ExprKind::Field(base, f) => format!("{}.{f}", base.fmt_clean_with(display_name)),
            ExprKind::Index(base, idx) => format!("{}[{}]", base.fmt_clean_with(display_name), idx.fmt_clean_with(display_name)),
            ExprKind::Slice(base, start, end) => {
                let s = start.as_ref().map(|e| e.fmt_clean_with(display_name)).unwrap_or_default();
                let e = end.as_ref().map(|e| e.fmt_clean_with(display_name)).unwrap_or_default();
                format!("{}[{s}..{e}]", base.fmt_clean_with(display_name))
            }
            ExprKind::MethodCall(base, m, args) => {
                let parts: Vec<String> = args
                    .iter()
                    .map(|a| {
                        if a.is_move {
                            format!("move {}", a.expr.fmt_clean_with(display_name))
                        } else if a.is_mut {
                            format!("mut {}", a.expr.fmt_clean_with(display_name))
                        } else {
                            a.expr.fmt_clean_with(display_name)
                        }
                    })
                    .collect();
                format!("{}.{m}({})", base.fmt_clean_with(display_name), parts.join(", "))
            }
            ExprKind::ListLit(items, _) => {
                let parts: Vec<String> = items.iter().map(|e| e.fmt_clean_with(display_name)).collect();
                format!("[{}]", parts.join(", "))
            }
            ExprKind::TupleLit(items) => {
                let parts: Vec<String> = items.iter().map(|e| e.fmt_clean_with(display_name)).collect();
                format!("({})", parts.join(", "))
            }
            ExprKind::MapLit(entries) => {
                let parts: Vec<String> = entries
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k.fmt_clean_with(display_name), v.fmt_clean_with(display_name)))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            ExprKind::Lambda(params, body) => {
                format!("|{}| {}", params.join(", "), body.fmt_clean_with(display_name))
            }
            ExprKind::Unary(UnOp::Neg, e) => format!("-{}", e.fmt_clean_with(display_name)),
            ExprKind::Unary(UnOp::Not, e) => format!("not {}", e.fmt_clean_with(display_name)),
            ExprKind::Binary(op, l, r) => {
                let sym = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div => "/",
                    BinOp::Mod => "%",
                    BinOp::BitAnd => "&",
                    BinOp::BitOr => "|",
                    BinOp::BitXor => "^",
                    BinOp::Shl => "<<",
                    BinOp::Shr => ">>",
                    BinOp::Eq => "==",
                    BinOp::Ne => "!=",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                    BinOp::And => "and",
                    BinOp::Or => "or",
                    BinOp::Implies => "=>",
                };
                format!("({} {sym} {})", l.fmt_clean_with(display_name), r.fmt_clean_with(display_name))
            }
            ExprKind::StructLit(name, targs, fields) => {
                let ts = if targs.is_empty() {
                    String::new()
                } else {
                    let ps: Vec<String> = targs.iter().map(|t| t.display_with(display_name)).collect();
                    format!("<{}>", ps.join(", "))
                };
                let parts: Vec<String> = fields.iter().map(|(k, v)| format!("{k}: {}", v.fmt_clean_with(display_name))).collect();
                format!("{}{ts}({})", display_name(name), parts.join(", "))
            }
            ExprKind::Call(name, targs, args) => {
                let ts = if targs.is_empty() {
                    String::new()
                } else {
                    let ps: Vec<String> = targs.iter().map(|t| t.display_with(display_name)).collect();
                    format!("<{}>", ps.join(", "))
                };
                let parts: Vec<String> = args
                    .iter()
                    .map(|a| {
                        if a.is_move {
                            format!("move {}", a.expr.fmt_clean_with(display_name))
                        } else if a.is_mut {
                            format!("mut {}", a.expr.fmt_clean_with(display_name))
                        } else {
                            a.expr.fmt_clean_with(display_name)
                        }
                    })
                    .collect();
                format!("{}{ts}({})", display_name(name), parts.join(", "))
            }
            ExprKind::TypeRef(name, targs) => {
                if targs.is_empty() {
                    display_name(name)
                } else {
                    let ps: Vec<String> = targs.iter().map(|t| t.display_with(display_name)).collect();
                    format!("{}<{}>", display_name(name), ps.join(", "))
                }
            }
            ExprKind::Try(inner) => format!("{}?", inner.fmt_clean_with(display_name)),
            ExprKind::Old(inner) => format!("old({})", inner.fmt_clean_with(display_name)),
            ExprKind::Quantifier { is_forall, var, start, end, inclusive, body } => {
                let kw = if *is_forall { "forall" } else { "exists" };
                let op = if *inclusive { "..=" } else { ".." };
                format!("{kw} {var} in {}{op}{} {{ {} }}", start.fmt_clean_with(display_name), end.fmt_clean_with(display_name), body.fmt_clean_with(display_name))
            }
            ExprKind::If(cond, then_e, else_e) => match else_e {
                Some(e) => format!("if {} {{ {} }} else {{ {} }}", cond.fmt_clean_with(display_name), then_e.fmt_clean_with(display_name), e.fmt_clean_with(display_name)),
                None => format!("if {} {{ {} }}", cond.fmt_clean_with(display_name), then_e.fmt_clean_with(display_name)),
            },
            ExprKind::Match(scrut, _) => format!("match {} {{ ... }}", scrut.fmt_clean_with(display_name)),
            ExprKind::Lock { mutex, binding, is_mut, .. } => {
                let m = if *is_mut { "mut " } else { "" };
                format!("lock {} as {m}{binding} {{ ... }}", mutex.fmt_clean_with(display_name))
            }
            ExprKind::Pipe(lhs, rhs) => format!("({} |> {})", lhs.fmt_clean_with(display_name), rhs.fmt_clean_with(display_name)),
        }
    }
}

pub(crate) trait AstVisitorMut: Sized {
    fn expr(&mut self, expr: &mut Expr) {
        walk_expr(self, expr);
    }

    fn stmts(&mut self, stmts: &mut Vec<Stmt>) {
        for stmt in stmts {
            self.stmt(stmt);
        }
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        walk_stmt(self, stmt);
    }

    fn func(&mut self, f: &mut FuncDef) {
        for expr in f.requires.iter_mut().chain(&mut f.ensures) {
            self.expr(expr);
        }
        self.stmts(&mut f.body);
    }
}

pub(crate) fn walk_expr(visitor: &mut impl AstVisitorMut, expr: &mut Expr) {
    match &mut expr.kind {
        ExprKind::Field(b, _) | ExprKind::Unary(_, b) | ExprKind::Try(b) | ExprKind::Old(b) => {
            visitor.expr(b)
        }
        ExprKind::Quantifier { start, end, body, .. } => {
            visitor.expr(start);
            visitor.expr(end);
            visitor.expr(body);
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::Pipe(a, b) => {
            visitor.expr(a);
            visitor.expr(b);
        }
        ExprKind::Slice(base, start, end) => {
            visitor.expr(base);
            if let Some(s) = start {
                visitor.expr(s);
            }
            if let Some(e) = end {
                visitor.expr(e);
            }
        }
        ExprKind::If(c, t, e) => {
            visitor.expr(c);
            visitor.expr(t);
            if let Some(el) = e {
                visitor.expr(el);
            }
        }
        ExprKind::Match(scrut, arms) => {
            visitor.expr(scrut);
            for arm in arms {
                visitor.stmts(&mut arm.stmts);
                if let Some(v) = &mut arm.value {
                    visitor.expr(v);
                }
            }
        }
        ExprKind::Lock { mutex, stmts, value, .. } => {
            visitor.expr(mutex);
            visitor.stmts(stmts);
            if let Some(v) = value {
                visitor.expr(v);
            }
        }
        ExprKind::MethodCall(b, _, args) => {
            visitor.expr(b);
            for a in args {
                visitor.expr(&mut a.expr);
            }
        }
        ExprKind::ListLit(items, _) | ExprKind::TupleLit(items) => {
            for it in items {
                visitor.expr(it);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                visitor.expr(k);
                visitor.expr(v);
            }
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    visitor.expr(e);
                }
            }
        }
        ExprKind::Lambda(_, body) => visitor.expr(body),
        ExprKind::StructLit(_, _, fs) => {
            for (_, v) in fs {
                visitor.expr(v);
            }
        }
        ExprKind::Call(_, _, args) => {
            for a in args {
                visitor.expr(&mut a.expr);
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

pub(crate) fn walk_stmt(visitor: &mut impl AstVisitorMut, s: &mut Stmt) {
    match &mut s.kind {
        StmtKind::Let(_, _, _, e)
        | StmtKind::ScopedLet(_, _, _, e)
        | StmtKind::LetTuple(_, _, e)
        | StmtKind::Assign(_, e)
        | StmtKind::Assert(e)
        | StmtKind::Expr(e) => {
            visitor.expr(e);
        }
        StmtKind::FieldAssign(base, _, val) => {
            visitor.expr(base);
            visitor.expr(val);
        }
        StmtKind::IndexAssign(base, idx, val) => {
            visitor.expr(base);
            visitor.expr(idx);
            visitor.expr(val);
        }
        StmtKind::CompoundAssign(target, _, val) => {
            match target {
                CompoundTarget::Var(_) => {}
                CompoundTarget::Field(base, _) => visitor.expr(base),
                CompoundTarget::Index(base, idx) => {
                    visitor.expr(base);
                    visitor.expr(idx);
                }
            }
            visitor.expr(val);
        }
        StmtKind::If(c, t, e) => {
            visitor.expr(c);
            visitor.stmts(t);
            visitor.stmts(e);
        }
        StmtKind::While(c, invs, b) => {
            visitor.expr(c);
            for inv in invs {
                visitor.expr(inv);
            }
            visitor.stmts(b);
        }
        StmtKind::WhileLet { expr, body, .. } => {
            visitor.expr(expr);
            visitor.stmts(body);
        }
        StmtKind::For(_, iter, invs, b) => {
            visitor.expr(iter);
            for inv in invs {
                visitor.expr(inv);
            }
            visitor.stmts(b);
        }
        StmtKind::ForRange(_, start, end, _, invs, b) => {
            visitor.expr(start);
            visitor.expr(end);
            for inv in invs {
                visitor.expr(inv);
            }
            visitor.stmts(b);
        }
        StmtKind::Match(scrut, arms) => {
            visitor.expr(scrut);
            for arm in arms {
                visitor.stmts(&mut arm.body);
            }
        }
        StmtKind::Arena(b) | StmtKind::Scope(b) | StmtKind::Defer(b) | StmtKind::Block(b) => visitor.stmts(b),
        StmtKind::Handle(_, provider, body) => {
            visitor.expr(provider);
            visitor.stmts(body);
        }
        StmtKind::Lock { mutex, body, .. } => {
            visitor.expr(mutex);
            visitor.stmts(body);
        }
        StmtKind::Spawn(_, args) => {
            for a in args {
                visitor.expr(&mut a.expr);
            }
        }
        StmtKind::Return(Some(e)) => visitor.expr(e),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
    }
}

pub(crate) struct AssignExprIds<'a>(pub &'a mut usize);

impl AstVisitorMut for AssignExprIds<'_> {
    fn expr(&mut self, expr: &mut Expr) {
        expr.id = *self.0;
        *self.0 += 1;
        walk_expr(self, expr);
    }
}

pub fn assign_expr_ids(prog: &mut Program) -> usize {
    let mut next = 0usize;
    let mut visitor = AssignExprIds(&mut next);
    for s in &mut prog.structs {
        for f in &mut s.fields {
            if let Some(ref mut ja) = f.json {
                if let Some(ref mut def_expr) = ja.default {
                    visitor.expr(def_expr);
                }
            }
        }
        for inv in &mut s.invariants {
            visitor.expr(inv);
        }
    }
    for f in &mut prog.funcs {
        for r in &mut f.requires {
            visitor.expr(r);
        }
        for e in &mut f.ensures {
            visitor.expr(e);
        }
        visitor.stmts(&mut f.body);
    }
    for imp in &mut prog.impls {
        for m in &mut imp.methods {
            for r in &mut m.requires {
                visitor.expr(r);
            }
            for e in &mut m.ensures {
                visitor.expr(e);
            }
            visitor.stmts(&mut m.body);
        }
    }
    for t in &mut prog.tests {
        for p in &mut t.providers {
            for a in &mut p.args {
                visitor.expr(a);
            }
        }
        visitor.stmts(&mut t.body);
    }
    for fz in &mut prog.fuzzes {
        visitor.stmts(&mut fz.body);
    }
    next
}
