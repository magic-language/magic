use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Command {
    Args,
    ReadStdin,
    StdinReadLine,
    Eprint,
    Exit,
    ReadText,
    WriteText,
    WriteTextSync,
    AppendText,
    Rename,
    HardLink,
    Exists,
    MtimeMs,
}

impl Command {
    pub fn lookup(name: &str) -> Option<Self> {
        Some(match name {
            "args" => Self::Args,
            "read_stdin" => Self::ReadStdin,
            "stdin_read_line" => Self::StdinReadLine,
            "eprint" => Self::Eprint,
            "exit" => Self::Exit,
            "fs_read_text" => Self::ReadText,
            "fs_write_text" => Self::WriteText,
            "fs_write_text_sync" => Self::WriteTextSync,
            "fs_append_text" => Self::AppendText,
            "fs_rename" => Self::Rename,
            "fs_hard_link" => Self::HardLink,
            "fs_exists" => Self::Exists,
            "fs_mtime_ms" => Self::MtimeMs,
            _ => return None,
        })
    }

    pub fn capability(self) -> &'static str {
        match self {
            Self::Args | Self::ReadStdin | Self::StdinReadLine | Self::Eprint | Self::Exit => "io",
            _ => "fs",
        }
    }

    pub fn result(self) -> Type {
        let ok = match self {
            Self::Args => Type::List(Box::new(Type::Str)),
            Self::ReadStdin | Self::ReadText => Type::Str,
            Self::StdinReadLine => Type::Option(Box::new(Type::Str)),
            Self::Eprint | Self::WriteText | Self::WriteTextSync | Self::AppendText | Self::MtimeMs => Type::I64,
            Self::Rename | Self::HardLink | Self::Exists => Type::Bool,
            Self::Exit => return Type::Void,
        };
        Type::Result(Box::new(ok), Box::new(Type::Str))
    }

    pub(super) fn signature(self, name: &str) -> FuncDef {
        let args: &[(&str, Type)] = match self {
            Self::Args | Self::ReadStdin | Self::StdinReadLine => &[],
            Self::Exit => &[("status", Type::U8)],
            Self::Eprint => &[("message", Type::Str)],
            Self::ReadText | Self::Exists | Self::MtimeMs => &[("path", Type::Str)],
            Self::WriteText | Self::WriteTextSync | Self::AppendText => &[("path", Type::Str), ("text", Type::Str)],
            Self::Rename => &[("from", Type::Str), ("to", Type::Str)],
            Self::HardLink => &[("src", Type::Str), ("dst", Type::Str)],
        };
        let params = args.iter().map(|(name, ty)| Param { access: ParamAccess::Legacy,
            name: (*name).into(), ty: ty.clone(), is_move: false, is_mut: false,
        }).collect();
        FuncDef {
            drop_target: None,
            name: name.into(), is_priv: false, extern_c: None, params, ret: self.result(), line: 0, module: None, source_file: None,
            type_params: vec![], type_bounds: vec![], needs: vec![self.capability().into()],
            requires: vec![], ensures: vec![], body: vec![],
        }
    }
}
