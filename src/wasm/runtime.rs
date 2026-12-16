use super::*;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Helper {
    Integer(Type, BinOp),
    Library(String),
    Display(Type),
    TableEq(Type),
    JsonEncode(Type),
    JsonDecode(Type),
}

#[derive(Default)]
pub(super) struct Runtime {
    pub base: u32,
    pub helpers: Vec<Helper>,
    pub growing: Vec<Type>,
    pub data: Vec<u8>,
    literals: HashMap<String, i64>,
}

impl Runtime {
    pub fn new(base: u32, growing: Vec<Type>) -> Self {
        Self {
            base,
            growing,
            ..Self::default()
        }
    }

    pub fn shared_list(&self, ty: &Type) -> bool {
        matches!(ty, Type::List(elem) if self.growing.contains(elem))
    }

    pub fn request(&mut self, helper: Helper) -> u32 {
        let index = self.helpers.iter().position(|h| *h == helper).unwrap_or_else(|| {
            self.helpers.push(helper);
            self.helpers.len() - 1
        });
        self.base + index as u32
    }

    pub fn call(&mut self, c: &mut Vec<u8>, name: &str) {
        emit_call(c, self.request(Helper::Library(name.into())));
    }

    pub fn literal(&mut self, c: &mut Vec<u8>, s: &str) {
        let packed = *self.literals.entry(s.into()).or_insert_with(|| {
            let start = STACK_TOP as i64 + self.data.len() as i64;
            self.data.extend_from_slice(s.as_bytes());
            (s.len() as i64) << 32 | start
        });
        emit_i64_const(c, packed);
    }
}

pub(super) fn library(commands: bool) -> Result<MirProgram, String> {
    use crate::ast::Type::*;
    let source = concat!(
        include_str!("runtime.mg"),
        "\n",
        include_str!("decimal.mg"),
        "\n",
        include_str!("json.mg"),
        "\n",
        include_str!("crypto.mg")
    );
    let with_commands;
    let source = if commands {
        with_commands = format!("{source}\n{}", include_str!("command.mg"));
        &with_commands
    } else { source };
    #[cfg(test)]
    let source = &format!("{source}\n{}", include_str!("test_providers.mg"));
    let tokens = crate::lexer::lex(source)?;
    let mut program = crate::parser::Parser::new(tokens).parse_program()?;
    let count = crate::ast::assign_expr_ids(&mut program);
    let (diagnostics, types, concrete) = crate::check::check_with_intrinsics(
        &program,
        count,
        &[
            ("heap", &[I64], I64),
            ("load_byte", &[I64], I64),
            ("load_word", &[I64], I64),
            ("store_byte", &[I64, I64], Void),
            ("store_word", &[I64, I64], Void),
            ("wrap_add", &[I64, I64], I64),
            ("wrap_mul", &[I64, I64], I64),
            ("bits32", &[F32], I64),
            ("bits64", &[F64], I64),
            ("from_bits64", &[I64], F64),
            ("raw_text", &[Str], I64),
            ("input_stdin", &[I64], I64),
            ("input_args", &[I64], I64),
            ("output_stderr", &[I64], I64),
        ],
    );
    if let Some(d) = diagnostics.first() {
        return Err(format!("Wasm runtime line {}: {}", d.line, d.message));
    }
    Ok(crate::mir::lower_program(&concrete, &types))
}

impl FuncEmitter<'_> {
    pub(super) fn emit_command(&mut self, op: Command, args: &[MirExpr]) {
        let helper = match op {
            Command::Exit => {
                let status = self.frame_pointer(&Type::U8);
                self.emit_field_init(&args[0], status, 0);
                if let Some(&index) = self.command_fns.get(&op) {
                    emit_local_get(&mut self.code, status);
                    self.code.push(0xad);
                    emit_i64_const(&mut self.code, 1 << 32);
                    self.code.push(0x84);
                    emit_i64_const(&mut self.code, 0);
                    emit_call(&mut self.code, index);
                }
                self.code.push(0x00);
                return;
            }
            Command::ReadStdin => "command_stdin",
            Command::StdinReadLine => "command_stdin_read_line",
            Command::Args => {
                emit_i32_const(&mut self.code, i32::from(self.runtime.growing.contains(&Type::Str)));
                "command_args"
            }
            Command::Eprint => {
                self.emit_expr(&args[0]);
                "command_eprint"
            }
            _ => unreachable!(),
        };
        let dst = self.frame_pointer(&op.result());
        emit_local_get(&mut self.code, dst);
        self.library_call(helper);
        emit_local_get(&mut self.code, dst);
    }

    pub(super) fn emit_primitive(&mut self, name: &str, args: &[MirExpr]) {
        let command = match name {
            "input_stdin" => Some(Command::ReadStdin),
            "input_args" => Some(Command::Args),
            "output_stderr" => Some(Command::Eprint),
            _ => None,
        };
        if let Some(op) = command {
            if let Some(&index) = self.command_fns.get(&op) {
                let input = op != Command::Eprint;
                if input { emit_i64_const(&mut self.code, 0); }
                self.emit_expr(&args[0]);
                if !input { emit_i64_const(&mut self.code, 0); }
                emit_call(&mut self.code, index);
                self.code.push(0xac);
            } else {
                emit_i64_const(&mut self.code, -2);
            }
            return;
        }
        self.emit_expr(&args[0]);
        match name {
            "heap" => self.emit_heap_alloc(),
            "load_byte" | "load_word" => {
                self.code.push(0xa7);
                emit_load_op(&mut self.code, if name == "load_byte" { 0x31 } else { 0x29 }, 0, 0);
            }
            "store_byte" | "store_word" => {
                self.code.push(0xa7);
                self.emit_expr(&args[1]);
                emit_store_op(&mut self.code, if name == "store_byte" { 0x3c } else { 0x37 }, 0, 0);
            }
            "wrap_add" | "wrap_mul" => {
                self.emit_expr(&args[1]);
                self.code.push(if name == "wrap_add" { 0x7c } else { 0x7e });
            }
            "bits32" => self.code.extend_from_slice(&[0xbc, 0xad]),
            "bits64" => self.code.push(0xbd),
            "from_bits64" => self.code.push(0xbf),
            "raw_text" => {}
            _ => unreachable!(),
        }
    }

    pub(super) fn emit_heap_alloc(&mut self) {
        let size = self.alloc_wasm_local(ValType::I64);
        emit_local_tee(&mut self.code, size);
        emit_i64_const(&mut self.code, self.max_pages as i64 * 65536);
        self.code.push(0x56);
        emit_oom_if(&mut self.code);
        emit_local_get(&mut self.code, size);
        self.code.push(0xa7);
        emit_i32_const(&mut self.code, 8);
        emit_call(&mut self.code, self.pool_alloc_fn.unwrap());
        self.code.push(0xad);
    }

    pub(super) fn library_call(&mut self, name: &str) {
        self.runtime.call(&mut self.code, name);
    }
}
