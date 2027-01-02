use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(not(unix))]
use std::io::Write;

use crate::pkg::Sha256;
use crate::sched::Context;

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";
const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";
const B64_STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn sha256_raw(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize()
}

pub fn sha512_raw(data: &[u8]) -> [u8; 64] {
    let mut hash = Sha512::new();
    hash.update(data);
    hash.finalize()
}

pub fn hmac_sha256_raw(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256_raw(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0u8; 64];
    let mut opad = [0u8; 64];
    for i in 0..64 {
        ipad[i] = key_block[i] ^ 0x36;
        opad[i] = key_block[i] ^ 0x5c;
    }
    let mut inner = Sha256::new();
    inner.update(&ipad);
    inner.update(msg);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(&opad);
    outer.update(&inner_digest);
    outer.finalize()
}

pub fn const_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff: u8 = if a.len() == b.len() { 0 } else { 1 };
    let n = a.len().min(b.len());
    for i in 0..n {
        diff |= std::hint::black_box(a[i] ^ b[i]);
    }
    std::hint::black_box(diff) == 0
}

pub fn hex_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 2);
    for &b in data {
        out.push(HEX_LOWER[(b >> 4) as usize] as char);
        out.push(HEX_LOWER[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn hex_decode(s: &str) -> Result<Vec<u8>, &'static str> {
    let bytes = s.as_bytes();
    if bytes.len() % 2 != 0 {
        return Err("invalid hex length");
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        let hi = hex_val(bytes[i]).ok_or("invalid hex character")?;
        let lo = hex_val(bytes[i + 1]).ok_or("invalid hex character")?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Ok(out)
}

fn base64_encode_with(data: &[u8], table: &[u8; 64], pad: bool) -> String {
    if data.is_empty() {
        return String::new();
    }
    let cap = data.len().div_ceil(3) * 4;
    let mut out = Vec::with_capacity(cap);
    let mut i = 0;
    while i + 3 <= data.len() {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8) | (data[i + 2] as u32);
        out.push(table[((n >> 18) & 63) as usize]);
        out.push(table[((n >> 12) & 63) as usize]);
        out.push(table[((n >> 6) & 63) as usize]);
        out.push(table[(n & 63) as usize]);
        i += 3;
    }
    let rem = data.len() - i;
    if rem == 1 {
        let n = (data[i] as u32) << 16;
        out.push(table[((n >> 18) & 63) as usize]);
        out.push(table[((n >> 12) & 63) as usize]);
        if pad {
            out.push(b'=');
            out.push(b'=');
        }
    } else if rem == 2 {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8);
        out.push(table[((n >> 18) & 63) as usize]);
        out.push(table[((n >> 12) & 63) as usize]);
        out.push(table[((n >> 6) & 63) as usize]);
        if pad {
            out.push(b'=');
        }
    }
    String::from_utf8(out).unwrap()
}

pub fn base64_encode(data: &[u8]) -> String {
    base64_encode_with(data, B64_STD, true)
}

pub fn base64url_encode(data: &[u8]) -> String {
    base64_encode_with(data, B64_URL, false)
}

fn b64_val_std(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn b64_val_url(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

pub fn base64_decode(s: &str) -> Result<Vec<u8>, &'static str> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length");
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let mut i = 0;
    while i < bytes.len() {
        let last = i + 4 == bytes.len();
        let c0 = bytes[i];
        let c1 = bytes[i + 1];
        let c2 = bytes[i + 2];
        let c3 = bytes[i + 3];
        if c0 == b'=' || c1 == b'=' {
            return Err("invalid base64 padding");
        }
        let v0 = b64_val_std(c0).ok_or("invalid base64 character")? as u32;
        let v1 = b64_val_std(c1).ok_or("invalid base64 character")? as u32;
        if c2 == b'=' {
            if !last || c3 != b'=' {
                return Err("invalid base64 padding");
            }
            if (v1 & 0x0f) != 0 {
                return Err("invalid base64 padding");
            }
            out.push(((v0 << 2) | (v1 >> 4)) as u8);
        } else if c3 == b'=' {
            if !last {
                return Err("invalid base64 padding");
            }
            let v2 = b64_val_std(c2).ok_or("invalid base64 character")? as u32;
            if (v2 & 0x03) != 0 {
                return Err("invalid base64 padding");
            }
            out.push(((v0 << 2) | (v1 >> 4)) as u8);
            out.push((((v1 & 0x0f) << 4) | (v2 >> 2)) as u8);
        } else {
            let v2 = b64_val_std(c2).ok_or("invalid base64 character")? as u32;
            let v3 = b64_val_std(c3).ok_or("invalid base64 character")? as u32;
            let n = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
            out.push((n & 0xff) as u8);
        }
        i += 4;
    }
    Ok(out)
}

pub fn base64url_decode(s: &str) -> Result<Vec<u8>, &'static str> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let rem = bytes.len() % 4;
    if rem == 1 {
        return Err("invalid base64url length");
    }
    let full = bytes.len() - rem;
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut i = 0;
    while i < full {
        let v0 = b64_val_url(bytes[i]).ok_or("invalid base64url character")? as u32;
        let v1 = b64_val_url(bytes[i + 1]).ok_or("invalid base64url character")? as u32;
        let v2 = b64_val_url(bytes[i + 2]).ok_or("invalid base64url character")? as u32;
        let v3 = b64_val_url(bytes[i + 3]).ok_or("invalid base64url character")? as u32;
        let n = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
        i += 4;
    }
    if rem == 2 {
        let v0 = b64_val_url(bytes[i]).ok_or("invalid base64url character")? as u32;
        let v1 = b64_val_url(bytes[i + 1]).ok_or("invalid base64url character")? as u32;
        if (v1 & 0x0f) != 0 {
            return Err("invalid base64url padding");
        }
        out.push(((v0 << 2) | (v1 >> 4)) as u8);
    } else if rem == 3 {
        let v0 = b64_val_url(bytes[i]).ok_or("invalid base64url character")? as u32;
        let v1 = b64_val_url(bytes[i + 1]).ok_or("invalid base64url character")? as u32;
        let v2 = b64_val_url(bytes[i + 2]).ok_or("invalid base64url character")? as u32;
        if (v2 & 0x03) != 0 {
            return Err("invalid base64url padding");
        }
        out.push(((v0 << 2) | (v1 >> 4)) as u8);
        out.push((((v1 & 0x0f) << 4) | (v2 >> 2)) as u8);
    }
    Ok(out)
}

fn is_url_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if is_url_unreserved(b) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX_UPPER[(b >> 4) as usize] as char);
            out.push(HEX_UPPER[(b & 0x0f) as usize] as char);
        }
    }
    out
}

pub fn url_decode(s: &str) -> Result<String, &'static str> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("invalid percent encoding");
            }
            let hi = hex_val(bytes[i + 1]).ok_or("invalid percent encoding")?;
            let lo = hex_val(bytes[i + 2]).ok_or("invalid percent encoding")?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "invalid utf-8")
}

#[cfg(unix)]
pub fn os_rand_bytes(n: usize) -> Result<Vec<u8>, String> {
    let mut out = vec![0u8; n];
    if n == 0 {
        return Ok(out);
    }
    let mut f = fs::File::open("/dev/urandom").map_err(|e| format!("urandom open failed: {e}"))?;
    f.read_exact(&mut out).map_err(|e| format!("urandom read failed: {e}"))?;
    Ok(out)
}

#[cfg(windows)]
pub fn os_rand_bytes(n: usize) -> Result<Vec<u8>, String> {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(alg: *mut std::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
    }
    let mut out = vec![0u8; n];
    if n == 0 {
        return Ok(out);
    }
    let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), out.as_mut_ptr(), n as u32, 0x0000_0002) };
    if status != 0 {
        return Err("BCryptGenRandom failed".into());
    }
    Ok(out)
}

pub fn fs_mkdir_all(path: &str) -> Result<bool, String> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err("invalid path".into());
    }
    fs::create_dir_all(path).map_err(|e| format!("mkdir failed: {e}"))?;
    Ok(true)
}

pub fn fs_list_dir(path: &str) -> Result<Vec<String>, String> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err("cannot read directory".into());
    }
    let rd = fs::read_dir(path).map_err(|e| format!("cannot read directory: {e}"))?;
    let mut names = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| format!("cannot read directory: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != "." && name != ".." {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

pub fn fs_is_dir(path: &str) -> bool {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return false;
    }
    Path::new(path).is_dir()
}

pub fn fs_stat_size(path: &str) -> Result<i64, String> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err("stat failed".into());
    }
    let meta = fs::metadata(path).map_err(|e| format!("stat failed: {e}"))?;
    Ok(meta.len() as i64)
}

pub fn fs_chmod(path: &str, mode: i64) -> Result<bool, String> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err("invalid path".into());
    }
    if !(0..=0o7777).contains(&mode) {
        return Err("invalid mode".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(mode as u32);
        fs::set_permissions(path, perms).map_err(|e| format!("chmod failed: {e}"))?;
        Ok(true)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Err("chmod unsupported on this platform".into())
    }
}

fn fs_write_atomic_mode(path: &str, data: &[u8], mode: u32) -> Result<i64, String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    if path.is_empty() || path.as_bytes().contains(&0) || path.ends_with('/') {
        return Err("invalid path".into());
    }
    let target = Path::new(path);
    let Some(fname) = target.file_name().and_then(|s| s.to_str()) else {
        return Err("invalid path".into());
    };
    if fname.is_empty() || fname == "." || fname == ".." {
        return Err("invalid path".into());
    }
    let parent = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let pid = std::process::id();
    let mut created: Option<(std::path::PathBuf, fs::File)> = None;
    for _ in 0..64 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let rnd = os_rand_bytes(8)
            .ok()
            .and_then(|b| <[u8; 8]>::try_from(b.as_slice()).ok())
            .map(u64::from_le_bytes)
            .unwrap_or(seq ^ 0x9e37_79b9_7f4a_7c15);
        let tmp_path = parent.join(format!(".mg_tmp_{pid}_{seq}_{rnd:016x}"));
        let mut opts = fs::OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode);
        }
        match opts.open(&tmp_path) {
            Ok(f) => {
                created = Some((tmp_path, f));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot create file: {e}")),
        }
    }
    let Some((tmp_path, mut file)) = created else {
        return Err("cannot create file".into());
    };
    if let Err(e) = file.write_all(data) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("cannot write file: {e}"));
    }
    if let Err(e) = file.sync_all() {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("fsync failed: {e}"));
    }
    drop(file);
    if let Err(e) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("cannot rename file: {e}"));
    }
    Ok(data.len() as i64)
}

pub fn fs_create_private(path: &str, data: &[u8]) -> Result<i64, String> {
    fs_write_atomic_mode(path, data, 0o600)
}

pub fn fs_write_atomic(path: &str, data: &[u8]) -> Result<i64, String> {
    fs_write_atomic_mode(path, data, 0o644)
}

const DEFAULT_EXEC_MAX_BYTES: usize = 16 * 1024 * 1024;

#[cfg(unix)]
mod unix_exec {
    use super::*;
    use std::ffi::c_void;
    use std::io::ErrorKind;
    use std::os::unix::io::IntoRawFd;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::ExitStatus;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    const POLLIN: i16 = 0x0001;
    const POLLOUT: i16 = 0x0004;
    const POLLERR: i16 = 0x0008;
    const POLLHUP: i16 = 0x0010;
    const POLLNVAL: i16 = 0x0020;
    const F_SETFD: i32 = 2;
    const F_GETFL: i32 = 3;
    const F_SETFL: i32 = 4;
    const FD_CLOEXEC: i32 = 1;
    #[cfg(target_os = "macos")]
    const O_NONBLOCK: i32 = 0x0004;
    #[cfg(not(target_os = "macos"))]
    const O_NONBLOCK: i32 = 0x0800;
    const WNOHANG: i32 = 1;
    const SIGKILL: i32 = 9;

    unsafe extern "C" {
        fn pipe(fds: *mut i32) -> i32;
        fn close(fd: i32) -> i32;
        fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
        fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
        fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
        fn kill(pid: i32, sig: i32) -> i32;
        fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    }

    fn set_nonblock(fd: i32) {
        if fd < 0 {
            return;
        }
        unsafe {
            let flags = fcntl(fd, F_GETFL, 0);
            if flags >= 0 {
                let _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK);
            }
        }
    }

    fn set_cloexec(fd: i32) {
        if fd < 0 {
            return;
        }
        unsafe {
            let _ = fcntl(fd, F_SETFD, FD_CLOEXEC);
        }
    }

    struct ExecProc {
        pid: i32,
        in_fd: i32,
        out_fd: i32,
        err_fd: i32,
        wake_r: i32,
        wake_w: i32,
        stdin_buf: Vec<u8>,
        stdin_off: usize,
        killed: bool,
        waiting: bool,
        status: Option<i32>,
        reap_lost: bool,
    }

    impl ExecProc {
        fn signal(&self) {
            if self.status.is_none() && !self.reap_lost {
                unsafe {
                    let _ = kill(-self.pid, SIGKILL);
                    let _ = kill(self.pid, SIGKILL);
                }
            }
        }

        fn reap(&mut self, options: i32) {
            while self.status.is_none() && !self.reap_lost {
                let mut status = 0;
                let result = unsafe { waitpid(self.pid, &mut status, options) };
                if result == self.pid {
                    self.status = Some(status);
                } else if result == 0 {
                    break;
                } else if std::io::Error::last_os_error().kind() != ErrorKind::Interrupted {
                    self.reap_lost = true;
                }
            }
        }

        fn close_fds(&mut self) {
            for fd in [&mut self.in_fd, &mut self.out_fd, &mut self.err_fd, &mut self.wake_r, &mut self.wake_w] {
                if *fd >= 0 {
                    unsafe { close(*fd); }
                    *fd = -1;
                }
            }
        }
    }

    impl Drop for ExecProc {
        fn drop(&mut self) {
            self.close_fds();
        }
    }

    #[derive(Default)]
    struct ExecTable {
        procs: HashMap<i64, Arc<Mutex<ExecProc>>>,
        next_id: i64,
    }

    fn table() -> &'static Mutex<ExecTable> {
        static TABLE: OnceLock<Mutex<ExecTable>> = OnceLock::new();
        TABLE.get_or_init(|| Mutex::new(ExecTable::default()))
    }

    pub fn spawn(
        cmd: &str,
        args: &[String],
        cwd: &str,
        env_pairs: &[(String, String)],
        clean_env: bool,
        stdin_text: &str,
    ) -> Result<i64, String> {
        if cmd.is_empty() {
            return Err("empty command".into());
        }
        if cmd.as_bytes().contains(&0)
            || args.iter().any(|a| a.as_bytes().contains(&0))
            || cwd.as_bytes().contains(&0)
            || env_pairs
                .iter()
                .any(|(k, v)| k.is_empty() || k.as_bytes().contains(&0) || k.as_bytes().contains(&b'=') || v.as_bytes().contains(&0))
        {
            return Err("invalid argument: contains null byte".into());
        }

        let resolved_cmd = if clean_env && !cmd.contains('/') && !env_pairs.iter().any(|(k, _)| k == "PATH") {
            let mut found = None;
            for dir in ["/bin", "/usr/bin"] {
                let cand = format!("{dir}/{cmd}");
                if Path::new(&cand).is_file() {
                    found = Some(cand);
                    break;
                }
            }
            found.unwrap_or_else(|| cmd.to_string())
        } else {
            cmd.to_string()
        };

        let mut command = Command::new(&resolved_cmd);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !cwd.is_empty() {
            command.current_dir(cwd);
        }
        if clean_env {
            command.env_clear();
        }
        for (k, v) in env_pairs {
            command.env(k, v);
        }
        command.process_group(0);

        let mut wake_fds = [-1i32; 2];
        if unsafe { pipe(wake_fds.as_mut_ptr()) } != 0 {
            return Err("pipe failed".into());
        }
        set_cloexec(wake_fds[0]);
        set_cloexec(wake_fds[1]);
        set_nonblock(wake_fds[0]);
        set_nonblock(wake_fds[1]);

        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                unsafe {
                    close(wake_fds[0]);
                    close(wake_fds[1]);
                }
                return Err(format!("exec failed: {e}"));
            }
        };

        let pid = child.id() as i32;
        let mut in_fd = child.stdin.take().map(IntoRawFd::into_raw_fd).unwrap_or(-1);
        let out_fd = child.stdout.take().map(IntoRawFd::into_raw_fd).unwrap_or(-1);
        let err_fd = child.stderr.take().map(IntoRawFd::into_raw_fd).unwrap_or(-1);
        set_nonblock(in_fd);
        set_nonblock(out_fd);
        set_nonblock(err_fd);

        let stdin_bytes = stdin_text.as_bytes();
        let mut stdin_off = 0usize;
        let mut rem_stdin = Vec::new();
        if stdin_bytes.is_empty() {
            if in_fd >= 0 {
                unsafe { close(in_fd); }
                in_fd = -1;
            }
        } else if in_fd >= 0 {
            while stdin_off < stdin_bytes.len() {
                let w = unsafe {
                    write(
                        in_fd,
                        stdin_bytes[stdin_off..].as_ptr() as *const c_void,
                        stdin_bytes.len() - stdin_off,
                    )
                };
                if w > 0 {
                    stdin_off += w as usize;
                } else {
                    let kind = std::io::Error::last_os_error().kind();
                    if kind == ErrorKind::Interrupted {
                        continue;
                    }
                    if kind == ErrorKind::WouldBlock {
                        rem_stdin.extend_from_slice(&stdin_bytes[stdin_off..]);
                        break;
                    }
                    unsafe { close(in_fd); }
                    in_fd = -1;
                    break;
                }
            }
            if rem_stdin.is_empty() && in_fd >= 0 {
                unsafe { close(in_fd); }
                in_fd = -1;
            }
        }

        let proc = Arc::new(Mutex::new(ExecProc {
            pid,
            in_fd,
            out_fd,
            err_fd,
            wake_r: wake_fds[0],
            wake_w: wake_fds[1],
            stdin_buf: rem_stdin,
            stdin_off: 0,
            killed: false,
            waiting: false,
            status: None,
            reap_lost: false,
        }));

        let mut g = table().lock().unwrap();
        g.next_id += 1;
        let id = g.next_id;
        g.procs.insert(id, proc);
        Ok(id)
    }

    pub fn kill_handle(handle: i64, reap_now: bool) -> bool {
        let proc = {
            let g = table().lock().unwrap();
            g.procs.get(&handle).cloned()
        };
        let Some(proc) = proc else {
            return false;
        };
        let mut p = proc.lock().unwrap();
        if reap_now {
            p.reap(WNOHANG);
        }
        if p.status.is_some() || p.reap_lost || (reap_now && p.killed) {
            return false;
        }
        p.killed = true;
        p.signal();
        if reap_now {
            p.reap(0);
            if !p.waiting {
                p.close_fds();
            }
        }
        if p.wake_w >= 0 {
            let b: u8 = 1;
            unsafe {
                let _ = write(p.wake_w, &b as *const u8 as *const c_void, 1);
            }
        }
        !reap_now || p.status.is_some()
    }

    pub fn wait_handle(handle: i64, timeout_ms: i64, max_bytes: i64, context: Option<&Context>) -> Result<(i64, String, String), String> {
        let proc = {
            let g = table().lock().unwrap();
            g.procs.get(&handle).cloned()
        };
        let Some(proc) = proc else {
            return Err("invalid exec handle".into());
        };
        let (mut in_fd, mut out_fd, mut err_fd, wake_r, stdin_buf, mut stdin_off) = {
            let mut p = proc.lock().unwrap();
            if p.waiting {
                return Err("exec handle already being waited".into());
            }
            p.waiting = true;
            let in_fd = p.in_fd;
            let out_fd = p.out_fd;
            let err_fd = p.err_fd;
            p.in_fd = -1;
            p.out_fd = -1;
            p.err_fd = -1;
            let stdin_buf = std::mem::take(&mut p.stdin_buf);
            let stdin_off = p.stdin_off;
            (in_fd, out_fd, err_fd, p.wake_r, stdin_buf, stdin_off)
        };

        let limit = if max_bytes > 0 { max_bytes as usize } else { DEFAULT_EXEC_MAX_BYTES };
        let deadline = if timeout_ms > 0 {
            Some(Instant::now() + Duration::from_millis(timeout_ms as u64))
        } else {
            None
        };

        let mut out_bytes = Vec::new();
        let mut err_bytes = Vec::new();
        let mut timed_out = false;
        let mut cancelled = false;
        let mut context_error = None;

        while in_fd >= 0 || out_fd >= 0 || err_fd >= 0 {
            context_error = context.and_then(process_context_error);
            if context_error.is_some() {
                break;
            }
            if proc.lock().unwrap().killed {
                cancelled = true;
                break;
            }
            let mut pfds = [PollFd { fd: -1, events: 0, revents: 0 }; 4];
            let mut nfds = 0usize;
            let mut idx_in = None;
            let mut idx_out = None;
            let mut idx_err = None;
            let mut idx_wake = None;
            if in_fd >= 0 {
                idx_in = Some(nfds);
                pfds[nfds] = PollFd { fd: in_fd, events: POLLOUT, revents: 0 };
                nfds += 1;
            }
            if out_fd >= 0 {
                idx_out = Some(nfds);
                pfds[nfds] = PollFd { fd: out_fd, events: POLLIN, revents: 0 };
                nfds += 1;
            }
            if err_fd >= 0 {
                idx_err = Some(nfds);
                pfds[nfds] = PollFd { fd: err_fd, events: POLLIN, revents: 0 };
                nfds += 1;
            }
            if wake_r >= 0 {
                idx_wake = Some(nfds);
                pfds[nfds] = PollFd { fd: wake_r, events: POLLIN, revents: 0 };
                nfds += 1;
            }

            let poll_ms = match deadline {
                Some(dl) => {
                    let now = Instant::now();
                    if now >= dl {
                        timed_out = true;
                        break;
                    }
                    let rem = dl.saturating_duration_since(now).as_millis();
                    rem.clamp(1, 50) as i32
                }
                None if context.is_some() => 5,
                None => -1,
            };

            let pr = unsafe { poll(pfds.as_mut_ptr(), nfds, poll_ms) };
            if pr < 0 {
                if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if let Some(iw) = idx_wake {
                if pfds[iw].revents != 0 {
                    let mut drain = [0u8; 32];
                    while unsafe { read(wake_r, drain.as_mut_ptr() as *mut c_void, drain.len()) } > 0 {}
                    if proc.lock().unwrap().killed {
                        cancelled = true;
                        break;
                    }
                }
            }
            if pr == 0 {
                if let Some(dl) = deadline {
                    if Instant::now() >= dl {
                        timed_out = true;
                        break;
                    }
                }
                continue;
            }
            if let Some(ii) = idx_in {
                let rev = pfds[ii].revents;
                if rev != 0 {
                    if (rev & (POLLERR | POLLHUP | POLLNVAL)) != 0 {
                        unsafe { close(in_fd); }
                        in_fd = -1;
                    } else if (rev & POLLOUT) != 0 {
                        let w = unsafe {
                            write(
                                in_fd,
                                stdin_buf[stdin_off..].as_ptr() as *const c_void,
                                stdin_buf.len() - stdin_off,
                            )
                        };
                        if w > 0 {
                            stdin_off += w as usize;
                            if stdin_off >= stdin_buf.len() {
                                unsafe { close(in_fd); }
                                in_fd = -1;
                            }
                        } else {
                            let kind = std::io::Error::last_os_error().kind();
                            if kind != ErrorKind::WouldBlock && kind != ErrorKind::Interrupted {
                                unsafe { close(in_fd); }
                                in_fd = -1;
                            }
                        }
                    }
                }
            }
            if let Some(io_idx) = idx_out {
                if pfds[io_idx].revents != 0 {
                    let mut tmp = [0u8; 4096];
                    loop {
                        context_error = context.and_then(process_context_error);
                        if context_error.is_some() {
                            break;
                        }
                        let r = unsafe { read(out_fd, tmp.as_mut_ptr() as *mut c_void, tmp.len()) };
                        if r > 0 {
                            let n = r as usize;
                            if out_bytes.len() < limit {
                                let take = n.min(limit - out_bytes.len());
                                out_bytes.extend_from_slice(&tmp[..take]);
                            }
                        } else if r == 0 {
                            unsafe { close(out_fd); }
                            out_fd = -1;
                            break;
                        } else {
                            let kind = std::io::Error::last_os_error().kind();
                            if kind == ErrorKind::WouldBlock {
                                break;
                            }
                            if kind == ErrorKind::Interrupted {
                                continue;
                            }
                            unsafe { close(out_fd); }
                            out_fd = -1;
                            break;
                        }
                    }
                }
            }
            if context_error.is_some() {
                break;
            }
            if let Some(ie_idx) = idx_err {
                if pfds[ie_idx].revents != 0 {
                    let mut tmp = [0u8; 4096];
                    loop {
                        context_error = context.and_then(process_context_error);
                        if context_error.is_some() {
                            break;
                        }
                        let r = unsafe { read(err_fd, tmp.as_mut_ptr() as *mut c_void, tmp.len()) };
                        if r > 0 {
                            let n = r as usize;
                            if err_bytes.len() < limit {
                                let take = n.min(limit - err_bytes.len());
                                err_bytes.extend_from_slice(&tmp[..take]);
                            }
                        } else if r == 0 {
                            unsafe { close(err_fd); }
                            err_fd = -1;
                            break;
                        } else {
                            let kind = std::io::Error::last_os_error().kind();
                            if kind == ErrorKind::WouldBlock {
                                break;
                            }
                            if kind == ErrorKind::Interrupted {
                                continue;
                            }
                            unsafe { close(err_fd); }
                            err_fd = -1;
                            break;
                        }
                    }
                }
            }
        }

        if in_fd >= 0 { unsafe { close(in_fd); } }
        if out_fd >= 0 { unsafe { close(out_fd); } }
        if err_fd >= 0 { unsafe { close(err_fd); } }

        if !cancelled && !timed_out && context_error.is_none() {
            loop {
                context_error = context.and_then(process_context_error);
                if context_error.is_some() {
                    break;
                }
                {
                    let mut p = proc.lock().unwrap();
                    if p.killed {
                        cancelled = true;
                        break;
                    }
                    p.reap(WNOHANG);
                    if p.status.is_some() || p.reap_lost {
                        break;
                    }
                }
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    timed_out = true;
                    break;
                }
                let mut wpfd = PollFd { fd: wake_r, events: POLLIN, revents: 0 };
                unsafe { let _ = poll(&mut wpfd, 1, 2); }
            }
        }

        let status = {
            let mut p = proc.lock().unwrap();
            p.signal();
            p.reap(0);
            p.close_fds();
            p.status
        };

        {
            let mut g = table().lock().unwrap();
            g.procs.remove(&handle);
        }
        if let Some(error) = context_error {
            return Err(error.into());
        }
        if cancelled {
            return Err("cancelled".into());
        }
        if timed_out {
            return Err("timeout".into());
        }

        let st = ExitStatus::from_raw(status.ok_or("wait failed")?);
        let code: i64 = if let Some(c) = st.code() {
            c as i64
        } else if let Some(sig) = st.signal() {
            128 + sig as i64
        } else {
            -1
        };
        let stdout_s = String::from_utf8_lossy(&out_bytes).into_owned();
        let stderr_s = String::from_utf8_lossy(&err_bytes).into_owned();
        Ok((code, stdout_s, stderr_s))
    }
}

#[cfg(not(unix))]
mod unix_exec {
    use super::*;

    struct ExecProc {
        child: std::process::Child,
        stdin_text: String,
        killed: bool,
        waiting: bool,
    }

    #[derive(Default)]
    struct ExecTable {
        procs: HashMap<i64, Arc<Mutex<ExecProc>>>,
        next_id: i64,
    }

    fn table() -> &'static Mutex<ExecTable> {
        static TABLE: OnceLock<Mutex<ExecTable>> = OnceLock::new();
        TABLE.get_or_init(|| Mutex::new(ExecTable::default()))
    }

    pub fn spawn(
        cmd: &str,
        args: &[String],
        cwd: &str,
        env_pairs: &[(String, String)],
        clean_env: bool,
        stdin_text: &str,
    ) -> Result<i64, String> {
        if cmd.is_empty() {
            return Err("empty command".into());
        }
        if cmd.as_bytes().contains(&0)
            || args.iter().any(|a| a.as_bytes().contains(&0))
            || cwd.as_bytes().contains(&0)
            || env_pairs
                .iter()
                .any(|(k, v)| k.is_empty() || k.as_bytes().contains(&0) || k.as_bytes().contains(&b'=') || v.as_bytes().contains(&0))
        {
            return Err("invalid argument: contains null byte".into());
        }
        let mut command = Command::new(cmd);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !cwd.is_empty() {
            command.current_dir(cwd);
        }
        if clean_env {
            command.env_clear();
        }
        for (k, v) in env_pairs {
            command.env(k, v);
        }
        let child = command.spawn().map_err(|e| format!("exec failed: {e}"))?;
        let proc = Arc::new(Mutex::new(ExecProc {
            child,
            stdin_text: stdin_text.to_string(),
            killed: false,
            waiting: false,
        }));
        let mut g = table().lock().unwrap();
        g.next_id += 1;
        let id = g.next_id;
        g.procs.insert(id, proc);
        Ok(id)
    }

    pub fn kill_handle(handle: i64, reap_now: bool) -> bool {
        let proc = {
            let g = table().lock().unwrap();
            g.procs.get(&handle).cloned()
        };
        let Some(proc) = proc else {
            return false;
        };
        let mut p = proc.lock().unwrap();
        if !reap_now {
            p.killed = true;
            return p.child.kill().is_ok();
        }
        if p.killed || !matches!(p.child.try_wait(), Ok(None)) || p.child.kill().is_err() {
            return false;
        }
        p.killed = true;
        let reaped = p.child.wait().is_ok();
        if !p.waiting {
            p.child.stdin.take();
            p.child.stdout.take();
            p.child.stderr.take();
        }
        reaped
    }

    pub fn wait_handle(handle: i64, timeout_ms: i64, max_bytes: i64, context: Option<&Context>) -> Result<(i64, String, String), String> {
        let proc = {
            let g = table().lock().unwrap();
            g.procs.get(&handle).cloned()
        };
        let Some(proc) = proc else {
            return Err("invalid exec handle".into());
        };
        let (child_in, child_out, child_err, stdin_bytes) = {
            let mut p = proc.lock().unwrap();
            if p.waiting {
                return Err("exec handle already being waited".into());
            }
            p.waiting = true;
            (
                p.child.stdin.take(),
                p.child.stdout.take(),
                p.child.stderr.take(),
                std::mem::take(&mut p.stdin_text).into_bytes(),
            )
        };
        let limit = if max_bytes > 0 { max_bytes as usize } else { DEFAULT_EXEC_MAX_BYTES };
        let writer = std::thread::spawn(move || {
            let mut inp = child_in;
            if let Some(ref mut f) = inp {
                if !stdin_bytes.is_empty() {
                    let _ = f.write_all(&stdin_bytes);
                }
            }
            drop(inp);
        });
        let read_bounded = |mut r: Option<impl Read>| -> Vec<u8> {
            let mut buf = Vec::new();
            if let Some(ref mut src) = r {
                let mut tmp = [0u8; 4096];
                while let Ok(n) = src.read(&mut tmp) {
                    if n == 0 {
                        break;
                    }
                    if buf.len() < limit {
                        let take = n.min(limit - buf.len());
                        buf.extend_from_slice(&tmp[..take]);
                    }
                }
            }
            buf
        };
        let out_reader = std::thread::spawn(move || read_bounded(child_out));
        let err_reader = std::thread::spawn(move || read_bounded(child_err));

        let deadline = if timeout_ms > 0 {
            Some(Instant::now() + Duration::from_millis(timeout_ms as u64))
        } else {
            None
        };
        let mut timed_out = false;
        let mut cancelled = false;
        let mut context_error;
        let status = loop {
            context_error = context.and_then(process_context_error);
            let mut p = proc.lock().unwrap();
            if p.killed || context_error.is_some() {
                cancelled = true;
                let _ = p.child.kill();
                let _ = p.child.wait();
                break None;
            }
            match p.child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {
                    if let Some(dl) = deadline {
                        if Instant::now() >= dl {
                            timed_out = true;
                            let _ = p.child.kill();
                            let _ = p.child.wait();
                            break None;
                        }
                    }
                }
                Err(_) => {
                    let _ = p.child.kill();
                    let _ = p.child.wait();
                    break None;
                }
            }
            drop(p);
            std::thread::sleep(Duration::from_millis(5));
        };
        {
            let mut g = table().lock().unwrap();
            g.procs.remove(&handle);
        }
        if let Some(error) = context_error {
            return Err(error.into());
        }
        if cancelled {
            return Err("cancelled".into());
        }
        if timed_out {
            return Err("timeout".into());
        }
        let Some(status) = status else {
            return Err("wait failed".into());
        };
        let _ = writer.join();
        let out_bytes = out_reader.join().unwrap_or_default();
        let err_bytes = err_reader.join().unwrap_or_default();
        let code = status.code().unwrap_or(-1) as i64;
        Ok((code, String::from_utf8_lossy(&out_bytes).into_owned(), String::from_utf8_lossy(&err_bytes).into_owned()))
    }
}

pub fn exec_spawn(
    cmd: &str,
    args: &[String],
    cwd: &str,
    env_pairs: &[(String, String)],
    clean_env: bool,
    stdin_text: &str,
) -> Result<i64, String> {
    unix_exec::spawn(cmd, args, cwd, env_pairs, clean_env, stdin_text)
}

pub fn exec_kill(handle: i64) -> bool {
    unix_exec::kill_handle(handle, false)
}

pub fn proc_exec_kill(handle: i64) -> bool {
    unix_exec::kill_handle(handle, true)
}

pub fn exec_wait(handle: i64, timeout_ms: i64, max_bytes: i64) -> Result<(i64, String, String), String> {
    unix_exec::wait_handle(handle, timeout_ms, max_bytes, None)
}

pub fn exec_run(cmd: &str, args: &[String], stdin_text: &str, timeout_ms: i64) -> Result<(i64, String, String), String> {
    exec_run_ex(cmd, args, "", &[], stdin_text, timeout_ms)
}

pub fn exec_run_ex(
    cmd: &str,
    args: &[String],
    cwd: &str,
    env_pairs: &[(String, String)],
    stdin_text: &str,
    timeout_ms: i64,
) -> Result<(i64, String, String), String> {
    let handle = exec_spawn(cmd, args, cwd, env_pairs, false, stdin_text)?;
    exec_wait(handle, timeout_ms, DEFAULT_EXEC_MAX_BYTES as i64)
}

fn process_context_error(context: &Context) -> Option<&'static str> {
    context.error().map(|reason| match reason {
        "deadline exceeded" => "deadline_exceeded",
        _ => "canceled",
    })
}

pub fn exec_run_ctx(
    context: &Context,
    cmd: &str,
    args: &[String],
    cwd: &str,
    env_pairs: &[(String, String)],
    stdin_text: &str,
) -> Result<(i64, String, String), String> {
    if let Some(error) = process_context_error(context) {
        return Err(error.into());
    }
    let handle = exec_spawn(cmd, args, cwd, env_pairs, false, stdin_text)?;
    unix_exec::wait_handle(handle, 0, DEFAULT_EXEC_MAX_BYTES as i64, Some(context))
}

const SHA512_K: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
    0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
    0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
    0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
    0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
    0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
    0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
    0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

struct Sha512 {
    state: [u64; 8],
    buf: [u8; 128],
    buf_len: usize,
    total_len: u128,
}

impl Sha512 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
                0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
            ],
            buf: [0u8; 128],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 128]) {
        let mut w = [0u64; 80];
        for i in 0..16 {
            w[i] = u64::from_be_bytes([
                block[i * 8], block[i * 8 + 1], block[i * 8 + 2], block[i * 8 + 3],
                block[i * 8 + 4], block[i * 8 + 5], block[i * 8 + 6], block[i * 8 + 7],
            ]);
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut a = self.state[0];
        let mut b = self.state[1];
        let mut c = self.state[2];
        let mut d = self.state[3];
        let mut e = self.state[4];
        let mut f = self.state[5];
        let mut g = self.state[6];
        let mut h = self.state[7];
        for i in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA512_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn update(&mut self, mut data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.total_len += data.len() as u128;
        if self.buf_len > 0 {
            let take = (128 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 128 {
                let blk = self.buf;
                self.compress(&blk);
                self.buf_len = 0;
            }
        }
        while data.len() >= 128 {
            let blk: [u8; 128] = data[..128].try_into().unwrap();
            self.compress(&blk);
            data = &data[128..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 64] {
        let bit_len = self.total_len * 8;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 112 {
            self.buf[self.buf_len..128].fill(0);
            let blk = self.buf;
            self.compress(&blk);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..112].fill(0);
        self.buf[112..128].copy_from_slice(&bit_len.to_be_bytes());
        let blk = self.buf;
        self.compress(&blk);
        let mut out = [0u8; 64];
        for i in 0..8 {
            out[i * 8..i * 8 + 8].copy_from_slice(&self.state[i].to_be_bytes());
        }
        out
    }
}

type Gf = [i64; 16];

const GF0: Gf = [0; 16];
const GF1: Gf = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const ED_D: Gf = [
    0x78a3, 0x1359, 0x4dca, 0x75eb, 0xd8ab, 0x4141, 0x0a4d, 0x0070,
    0xe898, 0x7779, 0x4079, 0x8cc7, 0xfe73, 0x2b6f, 0x6cee, 0x5203,
];
const ED_D2: Gf = [
    0xf159, 0x26b2, 0x9b94, 0xebd6, 0xb156, 0x8283, 0x149a, 0x00e0,
    0xd130, 0xeef3, 0x80f2, 0x198e, 0xfce7, 0x56df, 0xd9dc, 0x2406,
];
const ED_X: Gf = [
    0xd51a, 0x8f25, 0x2d60, 0xc956, 0xa7b2, 0x9525, 0xc760, 0x692c,
    0xdc5c, 0xfdd6, 0xe231, 0xc0a4, 0x53fe, 0xcd6e, 0x36d3, 0x2169,
];
const ED_Y: Gf = [
    0x6658, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666,
    0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666,
];
const ED_I: Gf = [
    0xa0b0, 0x4a0e, 0x1b27, 0xc4ee, 0xe478, 0xad2f, 0x1806, 0x2f43,
    0xd7a7, 0x3dfb, 0x0099, 0x2b4d, 0xdf0b, 0x4fc1, 0x2480, 0x2b83,
];
const ED_L: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58,
    0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
];

fn car25519(o: &mut Gf) {
    for i in 0..16 {
        o[i] += 1i64 << 16;
        let c = o[i] >> 16;
        o[(i + 1) * usize::from(i < 15)] += c - 1 + 37 * (c - 1) * i64::from(i == 15);
        o[i] -= c << 16;
    }
}

fn sel25519(p: &mut Gf, q: &mut Gf, b: i64) {
    let c = !(b - 1);
    for i in 0..16 {
        let t = c & (p[i] ^ q[i]);
        p[i] ^= t;
        q[i] ^= t;
    }
}

fn gf_add(a: &Gf, b: &Gf) -> Gf {
    let mut o = GF0;
    for i in 0..16 {
        o[i] = a[i] + b[i];
    }
    o
}

fn gf_sub(a: &Gf, b: &Gf) -> Gf {
    let mut o = GF0;
    for i in 0..16 {
        o[i] = a[i] - b[i];
    }
    o
}

fn gf_mul(a: &Gf, b: &Gf) -> Gf {
    let mut t = [0i64; 31];
    for i in 0..16 {
        for j in 0..16 {
            t[i + j] += a[i] * b[j];
        }
    }
    for i in 0..15 {
        t[i] += 38 * t[i + 16];
    }
    let mut o = GF0;
    o.copy_from_slice(&t[..16]);
    car25519(&mut o);
    car25519(&mut o);
    o
}

fn gf_sq(a: &Gf) -> Gf {
    gf_mul(a, a)
}

fn gf_inv(i: &Gf) -> Gf {
    let mut c = *i;
    for a in (0..=253).rev() {
        c = gf_sq(&c);
        if a != 2 && a != 4 {
            c = gf_mul(&c, i);
        }
    }
    c
}

fn pow2523(i: &Gf) -> Gf {
    let mut c = *i;
    for a in (0..=250).rev() {
        c = gf_sq(&c);
        if a != 1 {
            c = gf_mul(&c, i);
        }
    }
    c
}

fn pack25519(n: &Gf) -> [u8; 32] {
    let mut t = *n;
    car25519(&mut t);
    car25519(&mut t);
    car25519(&mut t);
    let mut m = GF0;
    for _ in 0..2 {
        m[0] = t[0] - 0xffed;
        for i in 1..15 {
            m[i] = t[i] - 0xffff - ((m[i - 1] >> 16) & 1);
            m[i - 1] &= 0xffff;
        }
        m[15] = t[15] - 0x7fff - ((m[14] >> 16) & 1);
        let b = (m[15] >> 16) & 1;
        m[14] &= 0xffff;
        sel25519(&mut t, &mut m, 1 - b);
    }
    let mut o = [0u8; 32];
    for i in 0..16 {
        o[2 * i] = (t[i] & 0xff) as u8;
        o[2 * i + 1] = ((t[i] >> 8) & 0xff) as u8;
    }
    o
}

fn unpack25519(n: &[u8; 32]) -> Gf {
    let mut o = GF0;
    for i in 0..16 {
        o[i] = (n[2 * i] as i64) + ((n[2 * i + 1] as i64) << 8);
    }
    o[15] &= 0x7fff;
    o
}

fn neq25519(a: &Gf, b: &Gf) -> bool {
    pack25519(a) != pack25519(b)
}

fn par25519(a: &Gf) -> u8 {
    pack25519(a)[0] & 1
}

fn pt_add(p: &[Gf; 4], q: &[Gf; 4]) -> [Gf; 4] {
    let a = gf_mul(&gf_sub(&p[1], &p[0]), &gf_sub(&q[1], &q[0]));
    let b = gf_mul(&gf_add(&p[1], &p[0]), &gf_add(&q[1], &q[0]));
    let c = gf_mul(&gf_mul(&p[3], &q[3]), &ED_D2);
    let t = gf_mul(&p[2], &q[2]);
    let d = gf_add(&t, &t);
    let e = gf_sub(&b, &a);
    let f = gf_sub(&d, &c);
    let g = gf_add(&d, &c);
    let h = gf_add(&b, &a);
    [gf_mul(&e, &f), gf_mul(&h, &g), gf_mul(&g, &f), gf_mul(&e, &h)]
}

fn pt_cswap(p: &mut [Gf; 4], q: &mut [Gf; 4], b: i64) {
    for i in 0..4 {
        sel25519(&mut p[i], &mut q[i], b);
    }
}

fn scalarmult(q_in: &[Gf; 4], s: &[u8; 32]) -> [Gf; 4] {
    let mut p = [GF0, GF1, GF1, GF0];
    let mut q = *q_in;
    for i in (0..=255).rev() {
        let b = i64::from((s[i >> 3] >> (i & 7)) & 1);
        pt_cswap(&mut p, &mut q, b);
        q = pt_add(&q, &p);
        p = pt_add(&p, &p);
        pt_cswap(&mut p, &mut q, b);
    }
    p
}

fn scalarbase(s: &[u8; 32]) -> [Gf; 4] {
    let q = [ED_X, ED_Y, GF1, gf_mul(&ED_X, &ED_Y)];
    scalarmult(&q, s)
}

fn pack_point(p: &[Gf; 4]) -> [u8; 32] {
    let zi = gf_inv(&p[2]);
    let tx = gf_mul(&p[0], &zi);
    let ty = gf_mul(&p[1], &zi);
    let mut r = pack25519(&ty);
    r[31] ^= par25519(&tx) << 7;
    r
}

fn is_canonical_field_elem(s: &[u8; 32]) -> bool {
    if (s[31] & 0x7f) != 0x7f {
        return true;
    }
    for &b in &s[1..31] {
        if b != 0xff {
            return true;
        }
    }
    s[0] < 0xed
}

fn is_canonical_scalar(s: &[u8; 32]) -> bool {
    for i in (0..32).rev() {
        if s[i] < ED_L[i] {
            return true;
        }
        if s[i] > ED_L[i] {
            return false;
        }
    }
    false
}

fn unpack_point(s: &[u8; 32]) -> Option<[Gf; 4]> {
    if !is_canonical_field_elem(s) {
        return None;
    }
    let y = unpack25519(s);
    let sign = (s[31] >> 7) & 1;
    let y2 = gf_sq(&y);
    let u = gf_sub(&y2, &GF1);
    let v = gf_add(&gf_mul(&y2, &ED_D), &GF1);
    let v2 = gf_sq(&v);
    let v3 = gf_mul(&v2, &v);
    let v7 = gf_mul(&gf_sq(&v2), &v3);
    let uv7 = gf_mul(&u, &v7);
    let mut x = gf_mul(&gf_mul(&u, &v3), &pow2523(&uv7));
    let chk = gf_mul(&v, &gf_sq(&x));
    if neq25519(&chk, &u) {
        x = gf_mul(&x, &ED_I);
        let chk2 = gf_mul(&v, &gf_sq(&x));
        if neq25519(&chk2, &u) {
            return None;
        }
    }
    let x_bytes = pack25519(&x);
    if sign == 1 && x_bytes == [0u8; 32] {
        return None;
    }
    if (x_bytes[0] & 1) != sign {
        x = gf_sub(&GF0, &x);
    }
    Some([x, y, GF1, gf_mul(&x, &y)])
}

fn mod_l(x: &mut [i64; 64]) -> [u8; 32] {
    for i in (32..=63).rev() {
        let mut carry = 0i64;
        for j in (i - 32)..(i - 12) {
            x[j] += carry - 16 * x[i] * i64::from(ED_L[j - (i - 32)]);
            carry = (x[j] + 128) >> 8;
            x[j] -= carry * 256;
        }
        x[i - 12] += carry;
        x[i] = 0;
    }
    let mut carry = 0i64;
    for j in 0..32 {
        x[j] += carry - (x[31] >> 4) * i64::from(ED_L[j]);
        carry = x[j] >> 8;
        x[j] &= 255;
    }
    for j in 0..32 {
        x[j] -= carry * i64::from(ED_L[j]);
    }
    let mut r = [0u8; 32];
    for i in 0..32 {
        x[i + 1] += x[i] >> 8;
        r[i] = (x[i] & 255) as u8;
    }
    while !is_canonical_scalar(&r) {
        let mut borrow = 0i16;
        for i in 0..32 {
            let v = i16::from(r[i]) - i16::from(ED_L[i]) - borrow;
            if v < 0 {
                r[i] = (v + 256) as u8;
                borrow = 1;
            } else {
                r[i] = v as u8;
                borrow = 0;
            }
        }
    }
    r
}

fn reduce_64(h: &[u8; 64]) -> [u8; 32] {
    let mut x = [0i64; 64];
    for i in 0..64 {
        x[i] = i64::from(h[i]);
    }
    mod_l(&mut x)
}

pub fn ed25519_public_key(seed: &[u8]) -> Result<Vec<u8>, &'static str> {
    if seed.len() != 32 {
        return Err("invalid ed25519 seed length");
    }
    let mut sh = Sha512::new();
    sh.update(seed);
    let mut h = sh.finalize();
    h[0] &= 248;
    h[31] &= 127;
    h[31] |= 64;
    let s: [u8; 32] = h[..32].try_into().unwrap();
    let p = scalarbase(&s);
    Ok(pack_point(&p).to_vec())
}

pub fn ed25519_sign(seed: &[u8], msg: &[u8]) -> Result<Vec<u8>, &'static str> {
    if seed.len() != 32 {
        return Err("invalid ed25519 seed length");
    }
    let mut sh = Sha512::new();
    sh.update(seed);
    let mut h = sh.finalize();
    h[0] &= 248;
    h[31] &= 127;
    h[31] |= 64;
    let a: [u8; 32] = h[..32].try_into().unwrap();
    let pk = pack_point(&scalarbase(&a));

    let mut rh = Sha512::new();
    rh.update(&h[32..64]);
    rh.update(msg);
    let r = reduce_64(&rh.finalize());
    let r_enc = pack_point(&scalarbase(&r));

    let mut kh = Sha512::new();
    kh.update(&r_enc);
    kh.update(&pk);
    kh.update(msg);
    let k = reduce_64(&kh.finalize());

    let mut x = [0i64; 64];
    for i in 0..32 {
        x[i] = i64::from(r[i]);
    }
    for i in 0..32 {
        for j in 0..32 {
            x[i + j] += i64::from(k[i]) * i64::from(a[j]);
        }
    }
    let s = mod_l(&mut x);
    let mut sig = Vec::with_capacity(64);
    sig.extend_from_slice(&r_enc);
    sig.extend_from_slice(&s);
    Ok(sig)
}

fn mul_by_cofactor(mut point: [Gf; 4]) -> [Gf; 4] {
    for _ in 0..3 {
        point = pt_add(&point, &point);
    }
    point
}

pub fn ed25519_verify(pubkey: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    if pubkey.len() != 32 || sig.len() != 64 {
        return false;
    }
    let pk_arr: [u8; 32] = pubkey.try_into().unwrap();
    let r_arr: [u8; 32] = sig[..32].try_into().unwrap();
    let s_arr: [u8; 32] = sig[32..64].try_into().unwrap();
    if !is_canonical_scalar(&s_arr) {
        return false;
    }
    let Some(a_pt) = unpack_point(&pk_arr) else {
        return false;
    };
    let a8 = mul_by_cofactor(a_pt);
    if !neq25519(&a8[0], &GF0) && !neq25519(&a8[1], &a8[2]) {
        return false;
    }
    let Some(r_pt) = unpack_point(&r_arr) else {
        return false;
    };
    let mut kh = Sha512::new();
    kh.update(&r_arr);
    kh.update(&pk_arr);
    kh.update(msg);
    let k = reduce_64(&kh.finalize());

    let lhs = mul_by_cofactor(scalarbase(&s_arr));
    let ka = scalarmult(&a8, &k);
    let rhs = pt_add(&mul_by_cofactor(r_pt), &ka);
    pack_point(&lhs) == pack_point(&rhs)
}
