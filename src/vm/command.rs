use super::*;
use std::fs::{self, File, OpenOptions};
use std::io::BufRead;
use std::path::Path;

fn failure(message: &str) -> Val {
    Val::Err(Box::new(Val::Str(message.into())))
}

fn success(value: Val) -> Val {
    Val::Ok(Box::new(value))
}

fn read_text(mut input: impl Read, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                rt.charge_heap(n)?;
                if bytes.try_reserve(n).is_err() {
                    return Ok(failure("cannot read text"));
                }
                bytes.extend_from_slice(&buf[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(failure("cannot read text")),
        }
    }
    Ok(match String::from_utf8(bytes) {
        Ok(s) => success(Val::Str(s.into())),
        Err(_) => failure("invalid UTF-8"),
    })
}

pub(super) fn execute(op: Command, stack: &mut Vec<Val>, rt: &mut RuntimeCtx, program_stdio: bool) -> Result<Val, RuntimeTrap> {
    let value = match op {
        Command::Args => {
            let Some(args) = &rt.program_args else { return Ok(failure("arguments unavailable")) };
            let mut items = reserve_values(args.len())?;
            for arg in args {
                let Some(s) = arg.to_str() else { return Ok(failure("invalid UTF-8")) };
                items.push(Val::Str(s.into()));
            }
            success(Val::List(Arc::new(Mutex::new(items))))
        }
        Command::ReadStdin => {
            if rt.program_args.is_none() { return Ok(failure("stdin unavailable")) }
            return read_text(std::io::stdin().lock(), rt);
        }
        Command::StdinReadLine => {
            if rt.program_args.is_none() { return Ok(failure("stdin unavailable")) }
            let mut input = std::io::stdin().lock();
            let mut bytes = Vec::new();
            loop {
                match input.read_until(b'\n', &mut bytes) {
                    Ok(0) => break,
                    Ok(n) => {
                        rt.charge_heap(n)?;
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => return Ok(failure("cannot read text")),
                }
            }
            if bytes.is_empty() {
                return Ok(success(Val::None));
            }
            if bytes.last() == Some(&b'\n') {
                bytes.pop();
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
            }
            return Ok(match String::from_utf8(bytes) {
                Ok(s) => success(Val::Some(Box::new(Val::Str(s.into())))),
                Err(_) => failure("invalid UTF-8"),
            });
        }
        Command::Eprint => {
            let text = pop(stack)?;
            if !program_stdio { return Ok(failure("stderr unavailable")) }
            let mut out = std::io::stderr().lock();
            let text = text.as_str()?;
            if writeln!(out, "{text}").and_then(|_| out.flush()).is_err() {
                return Ok(failure("cannot write stderr"));
            }
            success(Val::Int(text.len() as i64 + 1))
        }
        Command::Exit => {
            let Val::U8(status) = pop(stack)? else { return Err(RuntimeTrap::error("expected u8 status")) };
            return Err(RuntimeTrap::Exit(status));
        }
        Command::ReadText => {
            let path = pop(stack)?;
            let Ok(file) = File::open(path.as_str()?) else { return Ok(failure("cannot open file")) };
            return read_text(file, rt);
        }
        Command::WriteText | Command::WriteTextSync | Command::AppendText => {
            let text = pop(stack)?;
            let path = pop(stack)?;
            let append = op == Command::AppendText;
            let sync = op == Command::AppendText || op == Command::WriteTextSync;
            let file = OpenOptions::new().write(true).create(true).append(append).truncate(!append).open(path.as_str()?);
            let Ok(mut file) = file else { return Ok(failure("cannot open file")) };
            let bytes = text.as_str()?.as_bytes();
            if file.write_all(bytes).is_err() || (sync && file.sync_all().is_err()) {
                return Ok(failure("cannot write file"));
            }
            success(Val::Int(bytes.len() as i64))
        }
        Command::Rename => {
            let to = pop(stack)?;
            let from = pop(stack)?;
            if fs::rename(from.as_str()?, to.as_str()?).is_err() {
                return Ok(failure("cannot rename file"));
            }
            success(Val::Bool(true))
        }
        Command::HardLink => {
            let dst = pop(stack)?;
            let src = pop(stack)?;
            if fs::hard_link(src.as_str()?, dst.as_str()?).is_err() {
                return Ok(failure("cannot create hard link"));
            }
            success(Val::Bool(true))
        }
        Command::MtimeMs => {
            let path = pop(stack)?;
            let stamp = fs::metadata(path.as_str()?).and_then(|metadata| metadata.modified());
            let ms = stamp.ok().and_then(|stamp| {
                let nanos = match stamp.duration_since(std::time::UNIX_EPOCH) {
                    Ok(duration) => duration.as_nanos() as i128,
                    Err(error) => -(error.duration().as_nanos() as i128),
                };
                i64::try_from(nanos.div_euclid(1_000_000)).ok()
            });
            match ms {
                Some(ms) => success(Val::Int(ms)),
                None => failure("cannot read modification time"),
            }
        }
        Command::Exists => {
            let path = pop(stack)?;
            match Path::new(path.as_str()?).try_exists() {
                Ok(exists) => success(Val::Bool(exists)),
                Err(_) => failure("cannot check file"),
            }
        }
    };
    Ok(value)
}
