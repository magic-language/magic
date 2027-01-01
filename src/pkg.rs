use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{self, Command};

pub const DEFAULT_REGISTRY_URL: &str = "https://registry.magic-lang.com";

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    pub fn finalize_hex(self) -> String {
        let digest = self.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            let _ = write!(hex, "{b:02x}");
        }
        hex
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut a = self.state[0];
        let mut b = self.state[1];
        let mut c = self.state[2];
        let mut d = self.state[3];
        let mut e = self.state[4];
        let mut f = self.state[5];
        let mut g = self.state[6];
        let mut h = self.state[7];
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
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
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize_hex()
}

fn collect_mg_files(root: &Path, cur: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let entries = fs::read_dir(cur).map_err(|e| format!("cannot read directory {}: {e}", cur.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("directory entry error in {}: {e}", cur.display()))?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || name_str == "target" || name_str == ".magic" {
            continue;
        }
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        if meta.file_type().is_symlink() {
            let canon = fs::canonicalize(&path)
                .map_err(|e| format!("broken symlink {}: {e}", path.display()))?;
            let canon_root = fs::canonicalize(root)
                .map_err(|e| format!("cannot canonicalize {}: {e}", root.display()))?;
            if !canon.starts_with(&canon_root) {
                return Err(format!("symlink {} escapes package root {}", path.display(), root.display()));
            }
            if canon.is_file() && path.extension().is_some_and(|ext| ext == "mg") {
                let rel = path
                    .strip_prefix(root)
                    .map_err(|e| format!("path strip error: {e}"))?;
                out.push((rel_path_unix(rel), canon));
            }
        } else if meta.is_dir() {
            collect_mg_files(root, &path, out)?;
        } else if meta.is_file() && path.extension().is_some_and(|ext| ext == "mg") {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("path strip error: {e}"))?;
            out.push((rel_path_unix(rel), path));
        }
    }
    Ok(())
}

fn rel_path_unix(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

pub fn hash_package_dir(root: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    collect_mg_files(root, root, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    hasher.update(b"magic-pkg-v1\n");
    for (rel, full) in files {
        let bytes = fs::read(&full).map_err(|e| format!("cannot read {}: {e}", full.display()))?;
        hasher.update(&(rel.len() as u64).to_be_bytes());
        hasher.update(rel.as_bytes());
        hasher.update(&(bytes.len() as u64).to_be_bytes());
        hasher.update(&bytes);
    }
    Ok(hasher.finalize_hex())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DepSpec {
    Path {
        path: String,
    },
    Git {
        git: String,
        rev: Option<String>,
    },
    Registry {
        version: String,
        registry: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub dependencies: BTreeMap<String, DepSpec>,
    pub link_libs: Vec<String>,
    pub link_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockSource {
    Path {
        path: String,
    },
    Git {
        url: String,
        rev: String,
    },
    Registry {
        registry: String,
        version: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockEntry {
    pub name: String,
    pub source: LockSource,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lockfile {
    pub version: u32,
    pub packages: BTreeMap<String, LockEntry>,
}

pub fn sanitize_pkg_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "magic-app".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn infer_project_name(dir_path: &Path) -> String {
    if dir_path == Path::new(".") {
        if let Ok(cwd) = env::current_dir() {
            if let Some(name) = cwd.file_name().and_then(|s| s.to_str()) {
                return sanitize_pkg_name(name);
            }
        }
        return "magic-app".to_string();
    }
    dir_path
        .file_name()
        .and_then(|s| s.to_str())
        .map(sanitize_pkg_name)
        .unwrap_or_else(|| "magic-app".to_string())
}

pub fn default_manifest_toml(name: &str) -> String {
    let manifest = Manifest {
        name: sanitize_pkg_name(name),
        version: "0.1.0".to_string(),
        entry: "main.mg".to_string(),
        dependencies: BTreeMap::new(),
        link_libs: Vec::new(),
        link_dirs: Vec::new(),
    };
    format_manifest(&manifest)
}

pub fn validate_pkg_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("package name cannot be empty".to_string());
    }
    let first = name.as_bytes()[0];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return Err(format!("invalid package name `{name}`: must start with an ASCII letter or `_`"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!(
            "invalid package name `{name}`: only ASCII letters, digits, `_`, and `-` are allowed"
        ));
    }
    Ok(())
}

fn validate_rel_subpath(sub: &str, label: &str) -> Result<(), String> {
    if sub.is_empty() {
        return Err(format!("{label}: empty path is not allowed"));
    }
    if sub.starts_with('/') || sub.contains('\\') || sub.contains('\0') {
        return Err(format!("{label}: path `{sub}` escapes root (path traversal is not allowed)"));
    }
    for seg in sub.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(format!("{label}: path `{sub}` escapes root (path traversal is not allowed)"));
        }
    }
    for comp in Path::new(sub).components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(format!("{label}: path `{sub}` escapes root (path traversal is not allowed)"));
        }
    }
    Ok(())
}

fn escape_toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

fn strip_toml_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut esc = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == b'#' {
            return &line[..i];
        }
    }
    line
}

fn split_kv(line: &str, line_no: usize) -> Result<(&str, &str), String> {
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut esc = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == b'=' {
            return Ok((line[..i].trim(), line[i + 1..].trim()));
        }
    }
    Err(format!("line {line_no}: expected `key = value`"))
}

fn parse_toml_string(raw: &str, line_no: usize) -> Result<String, String> {
    let s = raw.trim();
    if !(s.starts_with('"') && s.ends_with('"') && s.len() >= 2) {
        return Err(format!("line {line_no}: expected quoted string, found `{s}`"));
    }
    let inner = &s[1..s.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => return Err(format!("line {line_no}: invalid escape `\\{other}`")),
                None => return Err(format!("line {line_no}: trailing backslash in string")),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn parse_toml_key(raw: &str, line_no: usize) -> Result<String, String> {
    let s = raw.trim();
    if s.starts_with('"') {
        return parse_toml_string(s, line_no);
    }
    if s.is_empty()
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!("line {line_no}: invalid key `{s}`"));
    }
    Ok(s.to_string())
}

fn parse_inline_table(raw: &str, line_no: usize) -> Result<BTreeMap<String, String>, String> {
    let s = raw.trim();
    if !(s.starts_with('{') && s.ends_with('}')) {
        return Err(format!("line {line_no}: expected inline table `{{ ... }}`, found `{s}`"));
    }
    let inner = s[1..s.len() - 1].trim();
    let mut map = BTreeMap::new();
    if inner.is_empty() {
        return Ok(map);
    }
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_str = false;
    let mut esc = false;
    for (i, b) in inner.bytes().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == b',' {
            parts.push(&inner[start..i]);
            start = i + 1;
        }
    }
    parts.push(&inner[start..]);
    for part in parts {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (k, v) = split_kv(trimmed, line_no)?;
        let key = parse_toml_key(k, line_no)?;
        let val = parse_toml_string(v, line_no)?;
        map.insert(key, val);
    }
    Ok(map)
}

fn dep_spec_from_map(name: &str, fields: &BTreeMap<String, String>, line_no: usize) -> Result<DepSpec, String> {
    for k in fields.keys() {
        if !matches!(k.as_str(), "path" | "git" | "rev" | "version" | "registry") {
            return Err(format!(
                "line {line_no}: unknown dependency field `{k}` for `{name}`"
            ));
        }
    }
    let has_path = fields.contains_key("path");
    let has_git = fields.contains_key("git");
    let has_version = fields.contains_key("version");
    let kinds = usize::from(has_path) + usize::from(has_git) + usize::from(has_version);
    if kinds != 1 {
        return Err(format!(
            "line {line_no}: dependency `{name}` must specify exactly one of `path`, `git`, or `version`"
        ));
    }
    if let Some(path) = fields.get("path") {
        if fields.contains_key("rev") || fields.contains_key("registry") {
            return Err(format!(
                "line {line_no}: path dependency `{name}` cannot set `rev` or `registry`"
            ));
        }
        return Ok(DepSpec::Path { path: path.clone() });
    }
    if let Some(git) = fields.get("git") {
        if fields.contains_key("registry") {
            return Err(format!(
                "line {line_no}: git dependency `{name}` cannot set `registry`"
            ));
        }
        return Ok(DepSpec::Git {
            git: git.clone(),
            rev: fields.get("rev").cloned(),
        });
    }
    if fields.contains_key("rev") {
        return Err(format!(
            "line {line_no}: registry dependency `{name}` cannot set `rev`"
        ));
    }
    let version = fields.get("version").cloned().unwrap_or_default();
    Ok(DepSpec::Registry {
        version,
        registry: fields.get("registry").cloned(),
    })
}

fn parse_toml_string_array(raw: &str, line_no: usize) -> Result<Vec<String>, String> {
    let s = raw.trim();
    if !(s.starts_with('[') && s.ends_with(']')) {
        return Err(format!("line {line_no}: expected string array `[ ... ]`, found `{s}`"));
    }
    let inner = s[1..s.len() - 1].trim();
    let mut out = Vec::new();
    if inner.is_empty() {
        return Ok(out);
    }
    let mut start = 0usize;
    let mut in_str = false;
    let mut esc = false;
    for (i, b) in inner.bytes().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == b',' {
            let part = inner[start..i].trim();
            if !part.is_empty() {
                out.push(parse_toml_string(part, line_no)?);
            }
            start = i + 1;
        }
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        out.push(parse_toml_string(tail, line_no)?);
    }
    Ok(out)
}

pub fn parse_manifest(src: &str) -> Result<Manifest, String> {
    let mut name = String::new();
    let mut version = "0.1.0".to_string();
    let mut entry = "main.mg".to_string();
    let mut dependencies: BTreeMap<String, DepSpec> = BTreeMap::new();
    let mut dep_tables: BTreeMap<String, (usize, BTreeMap<String, String>)> = BTreeMap::new();
    let mut link_libs: Vec<String> = Vec::new();
    let mut link_dirs: Vec<String> = Vec::new();
    let mut section = String::new();

    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && !line.starts_with("[[") {
            section = line[1..line.len() - 1].trim().to_string();
            if let Some(dep_name) = section.strip_prefix("dependencies.") {
                let dep_key = parse_toml_key(dep_name, line_no)?;
                validate_pkg_name(&dep_key)?;
                dep_tables
                    .entry(dep_key)
                    .or_insert_with(|| (line_no, BTreeMap::new()));
            }
            continue;
        }
        let (k_raw, v_raw) = split_kv(line, line_no)?;
        let key = parse_toml_key(k_raw, line_no)?;
        if section == "package" {
            let val = parse_toml_string(v_raw, line_no)?;
            match key.as_str() {
                "name" => name = val,
                "version" => version = val,
                "entry" => entry = val,
                other => return Err(format!("line {line_no}: unknown [package] key `{other}`")),
            }
        } else if section == "dependencies" {
            validate_pkg_name(&key)?;
            let spec = if v_raw.starts_with('{') {
                let fields = parse_inline_table(v_raw, line_no)?;
                dep_spec_from_map(&key, &fields, line_no)?
            } else {
                let ver = parse_toml_string(v_raw, line_no)?;
                DepSpec::Registry {
                    version: ver,
                    registry: None,
                }
            };
            dependencies.insert(key, spec);
        } else if let Some(dep_name) = section.strip_prefix("dependencies.") {
            let dep_key = parse_toml_key(dep_name, line_no)?;
            let val = parse_toml_string(v_raw, line_no)?;
            dep_tables
                .entry(dep_key)
                .or_insert_with(|| (line_no, BTreeMap::new()))
                .1
                .insert(key, val);
        } else if section == "link" {
            let vals = parse_toml_string_array(v_raw, line_no)?;
            match key.as_str() {
                "libs" => link_libs = vals,
                "lib_dirs" => link_dirs = vals,
                other => return Err(format!("line {line_no}: unknown [link] key `{other}`")),
            }
        } else {
            return Err(format!("line {line_no}: unexpected section `[{section}]`"));
        }
    }

    for (dep_name, (line_no, fields)) in dep_tables {
        let spec = dep_spec_from_map(&dep_name, &fields, line_no)?;
        dependencies.insert(dep_name, spec);
    }
    if name.is_empty() {
        name = "magic-app".to_string();
    }
    Ok(Manifest {
        name,
        version,
        entry,
        dependencies,
        link_libs,
        link_dirs,
    })
}

pub fn format_manifest(m: &Manifest) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "[package]");
    let _ = writeln!(out, "name = \"{}\"", escape_toml_str(&m.name));
    let _ = writeln!(out, "version = \"{}\"", escape_toml_str(&m.version));
    let _ = writeln!(out, "entry = \"{}\"", escape_toml_str(&m.entry));
    let _ = writeln!(out);
    let _ = writeln!(out, "[dependencies]");
    for (name, spec) in &m.dependencies {
        match spec {
            DepSpec::Path { path } => {
                let _ = writeln!(out, "{name} = {{ path = \"{}\" }}", escape_toml_str(path));
            }
            DepSpec::Git { git, rev } => match rev {
                Some(r) => {
                    let _ = writeln!(
                        out,
                        "{name} = {{ git = \"{}\", rev = \"{}\" }}",
                        escape_toml_str(git),
                        escape_toml_str(r)
                    );
                }
                None => {
                    let _ = writeln!(out, "{name} = {{ git = \"{}\" }}", escape_toml_str(git));
                }
            },
            DepSpec::Registry { version, registry } => match registry {
                Some(reg) => {
                    let _ = writeln!(
                        out,
                        "{name} = {{ version = \"{}\", registry = \"{}\" }}",
                        escape_toml_str(version),
                        escape_toml_str(reg)
                    );
                }
                None => {
                    let _ = writeln!(
                        out,
                        "{name} = {{ version = \"{}\" }}",
                        escape_toml_str(version)
                    );
                }
            },
        }
    }
    if !m.link_libs.is_empty() || !m.link_dirs.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "[link]");
        if !m.link_libs.is_empty() {
            let items: Vec<String> = m
                .link_libs
                .iter()
                .map(|s| format!("\"{}\"", escape_toml_str(s)))
                .collect();
            let _ = writeln!(out, "libs = [{}]", items.join(", "));
        }
        if !m.link_dirs.is_empty() {
            let items: Vec<String> = m
                .link_dirs
                .iter()
                .map(|s| format!("\"{}\"", escape_toml_str(s)))
                .collect();
            let _ = writeln!(out, "lib_dirs = [{}]", items.join(", "));
        }
    }
    out
}

fn finish_lock_entry(
    fields: &BTreeMap<String, String>,
    line_no: usize,
) -> Result<LockEntry, String> {
    let name = fields
        .get("name")
        .cloned()
        .ok_or_else(|| format!("magic.lock line {line_no}: missing `name`"))?;
    let source_kind = fields
        .get("source")
        .map(String::as_str)
        .ok_or_else(|| format!("magic.lock line {line_no}: missing `source` for `{name}`"))?;
    let sha256 = fields
        .get("sha256")
        .cloned()
        .ok_or_else(|| format!("magic.lock line {line_no}: missing `sha256` for `{name}`"))?;
    let source = match source_kind {
        "path" => {
            let path = fields
                .get("path")
                .cloned()
                .ok_or_else(|| format!("magic.lock line {line_no}: missing `path` for `{name}`"))?;
            LockSource::Path { path }
        }
        "git" => {
            let url = fields
                .get("url")
                .cloned()
                .ok_or_else(|| format!("magic.lock line {line_no}: missing `url` for `{name}`"))?;
            let rev = fields
                .get("rev")
                .cloned()
                .ok_or_else(|| format!("magic.lock line {line_no}: missing `rev` for `{name}`"))?;
            LockSource::Git { url, rev }
        }
        "registry" => {
            let registry = fields
                .get("registry")
                .cloned()
                .ok_or_else(|| format!("magic.lock line {line_no}: missing `registry` for `{name}`"))?;
            let version = fields
                .get("version")
                .cloned()
                .ok_or_else(|| format!("magic.lock line {line_no}: missing `version` for `{name}`"))?;
            LockSource::Registry { registry, version }
        }
        other => {
            return Err(format!(
                "magic.lock line {line_no}: unknown source kind `{other}` for `{name}`"
            ));
        }
    };
    Ok(LockEntry {
        name,
        source,
        sha256,
    })
}

pub fn parse_lockfile(src: &str) -> Result<Lockfile, String> {
    let mut version = 1u32;
    let mut packages = BTreeMap::new();
    let mut in_pkg = false;
    let mut cur_line = 1usize;
    let mut cur_fields: BTreeMap<String, String> = BTreeMap::new();

    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[package]]" {
            if in_pkg {
                let entry = finish_lock_entry(&cur_fields, cur_line)?;
                packages.insert(entry.name.clone(), entry);
                cur_fields.clear();
            }
            in_pkg = true;
            cur_line = line_no;
            continue;
        }
        let (k_raw, v_raw) = split_kv(line, line_no)?;
        let key = parse_toml_key(k_raw, line_no)?;
        if !in_pkg {
            if key == "version" {
                version = v_raw
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| format!("magic.lock line {line_no}: invalid version `{v_raw}`"))?;
            } else {
                return Err(format!("magic.lock line {line_no}: unexpected key `{key}`"));
            }
        } else {
            let val = parse_toml_string(v_raw, line_no)?;
            cur_fields.insert(key, val);
        }
    }
    if in_pkg {
        let entry = finish_lock_entry(&cur_fields, cur_line)?;
        packages.insert(entry.name.clone(), entry);
    }
    Ok(Lockfile { version, packages })
}

pub fn format_lockfile(lock: &Lockfile) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "version = {}", lock.version);
    for entry in lock.packages.values() {
        let _ = writeln!(out);
        let _ = writeln!(out, "[[package]]");
        let _ = writeln!(out, "name = \"{}\"", escape_toml_str(&entry.name));
        match &entry.source {
            LockSource::Path { path } => {
                let _ = writeln!(out, "source = \"path\"");
                let _ = writeln!(out, "path = \"{}\"", escape_toml_str(path));
            }
            LockSource::Git { url, rev } => {
                let _ = writeln!(out, "source = \"git\"");
                let _ = writeln!(out, "url = \"{}\"", escape_toml_str(url));
                let _ = writeln!(out, "rev = \"{}\"", escape_toml_str(rev));
            }
            LockSource::Registry { registry, version } => {
                let _ = writeln!(out, "source = \"registry\"");
                let _ = writeln!(out, "registry = \"{}\"", escape_toml_str(registry));
                let _ = writeln!(out, "version = \"{}\"", escape_toml_str(version));
            }
        }
        let _ = writeln!(out, "sha256 = \"{}\"", escape_toml_str(&entry.sha256));
    }
    out
}

fn parse_flat_toml(src: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() || (line.starts_with('[') && line.ends_with(']')) {
            continue;
        }
        let (k_raw, v_raw) = split_kv(line, line_no)?;
        let key = parse_toml_key(k_raw, line_no)?;
        let val = parse_toml_string(v_raw, line_no)?;
        map.insert(key, val);
    }
    Ok(map)
}

fn magic_home() -> Result<PathBuf, String> {
    if let Some(v) = env::var_os("MAGIC_HOME") {
        if !v.is_empty() {
            return Ok(PathBuf::from(v));
        }
    }
    if let Some(home) = env::var_os("HOME") {
        if !home.is_empty() {
            return Ok(PathBuf::from(home).join(".magic"));
        }
    }
    Err("cannot determine MAGIC_HOME or HOME directory".to_string())
}

fn resolved_registry_url(explicit: Option<&str>) -> String {
    if let Some(u) = explicit {
        if !u.is_empty() {
            return u.trim_end_matches('/').to_string();
        }
    }
    if let Ok(env_url) = env::var("MAGIC_REGISTRY_URL") {
        if !env_url.trim().is_empty() {
            return env_url.trim().trim_end_matches('/').to_string();
        }
    }
    DEFAULT_REGISTRY_URL.to_string()
}

fn git_cache_dir(name: &str, url: &str, resolved_rev: &str) -> Result<PathBuf, String> {
    let key_input = format!("{url}\n{resolved_rev}");
    let short_hash = &sha256_hex(key_input.as_bytes())[..16];
    Ok(magic_home()?
        .join("cache")
        .join("git")
        .join(format!("{name}-{short_hash}")))
}

fn registry_cache_dir(name: &str, version: &str, registry_url: &str) -> Result<PathBuf, String> {
    let key_input = format!("{registry_url}\n{name}\n{version}");
    let short_hash = &sha256_hex(key_input.as_bytes())[..16];
    Ok(magic_home()?
        .join("cache")
        .join("registry")
        .join(format!("{name}-{version}-{short_hash}")))
}

pub fn find_manifest_upward(start_dir: &Path) -> Option<PathBuf> {
    let abs = if start_dir.is_absolute() {
        start_dir.to_path_buf()
    } else if let Ok(c) = fs::canonicalize(start_dir) {
        c
    } else {
        env::current_dir().ok()?.join(start_dir)
    };
    let mut cur: Option<&Path> = Some(abs.as_path());
    while let Some(dir) = cur {
        let candidate = dir.join("magic.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        cur = dir.parent();
    }
    None
}

pub fn load_manifest_file(path: &Path) -> Result<Manifest, String> {
    let src = fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse_manifest(&src).map_err(|e| format!("{}: {e}", path.display()))
}

#[allow(dead_code)]
pub fn load_project_manifest_from(start_dir: &Path) -> Result<Option<(PathBuf, Manifest)>, String> {
    let Some(manifest_path) = find_manifest_upward(start_dir) else {
        return Ok(None);
    };
    let manifest_dir = manifest_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let manifest = load_manifest_file(&manifest_path)?;
    Ok(Some((manifest_dir, manifest)))
}

fn load_lockfile_optional(manifest_dir: &Path) -> Result<Option<Lockfile>, String> {
    let lock_path = manifest_dir.join("magic.lock");
    if !lock_path.is_file() {
        return Ok(None);
    }
    let src = fs::read_to_string(&lock_path)
        .map_err(|e| format!("cannot read {}: {e}", lock_path.display()))?;
    parse_lockfile(&src).map(Some)
}

fn validate_package_dir(dir: &Path, pkg_name: &str) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("dependency directory does not exist: {}", dir.display()));
    }
    let has_entry = dir.join("lib.mg").is_file()
        || dir.join("src").join("lib.mg").is_file()
        || dir.join(format!("{pkg_name}.mg")).is_file()
        || dir.join("magic.toml").is_file();
    if !has_entry {
        return Err(format!(
            "directory {} is not a valid Magic package (expected `lib.mg`, `src/lib.mg`, `{pkg_name}.mg`, or `magic.toml`)",
            dir.display()
        ));
    }
    let mut mg_files = Vec::new();
    collect_mg_files(dir, dir, &mut mg_files)?;
    if mg_files.is_empty() {
        return Err(format!(
            "package `{pkg_name}` at {} contains no `.mg` source files",
            dir.display()
        ));
    }
    Ok(())
}

fn local_import_path(base_dir: &Path, spec: &str) -> PathBuf {
    if spec.ends_with(".mg") {
        base_dir.join(spec)
    } else if spec.contains('/') || spec.starts_with('.') {
        base_dir.join(format!("{spec}.mg"))
    } else if spec.contains('.') {
        base_dir.join(format!("{}.mg", spec.replace('.', "/")))
    } else {
        base_dir.join(format!("{spec}.mg"))
    }
}

fn dep_root_for_import(
    manifest_dir: &Path,
    lock: Option<&Lockfile>,
    pkg_name: &str,
    spec: &DepSpec,
) -> Result<PathBuf, String> {
    match spec {
        DepSpec::Path { path } => Ok(manifest_dir.join(path)),
        DepSpec::Git { git, rev: _ } => {
            let entry = lock
                .and_then(|l| l.packages.get(pkg_name))
                .ok_or_else(|| {
                    format!(
                        "git dependency `{pkg_name}` is not locked in magic.lock (run `magic add {pkg_name} --git {git}`)"
                    )
                })?;
            match &entry.source {
                LockSource::Git { url, rev } if url == git => {
                    let cache = git_cache_dir(pkg_name, url, rev)?;
                    if !cache.is_dir() {
                        return Err(format!(
                            "git dependency `{pkg_name}` is missing from cache at {} (re-run `magic add {pkg_name} --git {git}`)",
                            cache.display()
                        ));
                    }
                    Ok(cache)
                }
                _ => Err(format!(
                    "magic.lock entry for `{pkg_name}` does not match git dependency `{git}`"
                )),
            }
        }
        DepSpec::Registry { version, registry } => {
            let reg_url = match lock.and_then(|l| l.packages.get(pkg_name)) {
                Some(LockEntry {
                    source: LockSource::Registry { registry: locked_reg, version: locked_ver },
                    ..
                }) if locked_ver == version && (registry.is_none() || registry.as_deref().map(|s| s.trim_end_matches('/')) == Some(locked_reg.as_str())) => {
                    locked_reg.clone()
                }
                _ => resolved_registry_url(registry.as_deref()),
            };
            let cache = registry_cache_dir(pkg_name, version, &reg_url)?;
            if !cache.is_dir() {
                return Err(format!(
                    "registry dependency `{pkg_name}` v{version} is missing from cache at {} (re-run `magic add {pkg_name} --version {version}`)",
                    cache.display()
                ));
            }
            Ok(cache)
        }
    }
}

fn resolve_inside_package(
    dep_root: &Path,
    pkg_name: &str,
    subpath: Option<&str>,
    full_spec: &str,
) -> Result<PathBuf, String> {
    let canon_root = fs::canonicalize(dep_root)
        .map_err(|e| format!("cannot resolve dependency `{pkg_name}` at {}: {e}", dep_root.display()))?;
    let mut candidates = Vec::new();
    match subpath {
        None => {
            candidates.push(canon_root.join("lib.mg"));
            candidates.push(canon_root.join("src").join("lib.mg"));
            candidates.push(canon_root.join(format!("{pkg_name}.mg")));
            let dep_manifest_path = canon_root.join("magic.toml");
            if dep_manifest_path.is_file() {
                if let Ok(dep_manifest) = load_manifest_file(&dep_manifest_path) {
                    if validate_rel_subpath(&dep_manifest.entry, "manifest entry").is_ok() {
                        candidates.push(canon_root.join(&dep_manifest.entry));
                    }
                }
            }
        }
        Some(sub) => {
            validate_rel_subpath(sub, &format!("import `{full_spec}`"))?;
            let rel = if sub.ends_with(".mg") {
                sub.to_string()
            } else {
                format!("{sub}.mg")
            };
            candidates.push(canon_root.join(&rel));
            candidates.push(canon_root.join("lib").join(&rel));
            candidates.push(canon_root.join("src").join(&rel));
        }
    }
    for cand in &candidates {
        if cand.exists() {
            let canon = fs::canonicalize(cand)
                .map_err(|e| format!("cannot canonicalize {}: {e}", cand.display()))?;
            if !canon.starts_with(&canon_root) {
                return Err(format!(
                    "import `{full_spec}` escapes package `{pkg_name}` root (path traversal is not allowed)"
                ));
            }
            if canon.is_file() {
                return Ok(canon);
            }
        }
    }
    Err(format!(
        "module `{full_spec}` not found in dependency `{pkg_name}` at {}",
        canon_root.display()
    ))
}

pub fn resolve_import_path(base_dir: &Path, spec: &str) -> Result<PathBuf, String> {
    let local_path = local_import_path(base_dir, spec);
    if spec.starts_with('.') || spec.starts_with('/') {
        return Ok(local_path);
    }
    if !spec.contains("..") && local_path.is_file() {
        return Ok(local_path);
    }
    if let Some(manifest_path) = find_manifest_upward(base_dir) {
        let manifest_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
        let manifest = load_manifest_file(&manifest_path)?;
        let (pkg_name, subpath): (&str, Option<String>) = if let Some((head, tail)) = spec.split_once('/') {
            (head, Some(tail.to_string()))
        } else if !spec.ends_with(".mg") {
            if let Some((head, tail)) = spec.split_once('.') {
                if manifest.dependencies.contains_key(head) {
                    (head, Some(tail.replace('.', "/")))
                } else {
                    (spec, None)
                }
            } else {
                (spec, None)
            }
        } else {
            (spec, None)
        };
        if let Some(dep_spec) = manifest.dependencies.get(pkg_name) {
            let lock = load_lockfile_optional(manifest_dir)?;
            let dep_root = dep_root_for_import(manifest_dir, lock.as_ref(), pkg_name, dep_spec)?;
            return resolve_inside_package(&dep_root, pkg_name, subpath.as_deref(), spec);
        }
    }
    Ok(local_path)
}

fn run_cmd_capture(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("failed to run `{program}`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("`{program} {}` failed: {detail}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn make_staging_dir(parent: &Path, prefix: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create cache directory {}: {e}", parent.display()))?;
    let pid = process::id();
    for attempt in 0..1000u32 {
        let dir = parent.join(format!(".tmp-{prefix}-{pid}-{attempt}"));
        if !dir.exists() {
            fs::create_dir(&dir)
                .map_err(|e| format!("cannot create staging directory {}: {e}", dir.display()))?;
            return Ok(dir);
        }
    }
    Err(format!("cannot allocate staging directory in {}", parent.display()))
}

fn replace_dir(staging: &Path, final_dir: &Path) -> Result<(), String> {
    if final_dir.exists() {
        fs::remove_dir_all(final_dir)
            .map_err(|e| format!("cannot replace {}: {e}", final_dir.display()))?;
    }
    if let Some(parent) = final_dir.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    fs::rename(staging, final_dir)
        .map_err(|e| format!("cannot move {} to {}: {e}", staging.display(), final_dir.display()))
}

fn fetch_git_dep(name: &str, url: &str, requested_rev: Option<&str>) -> Result<(String, PathBuf, String), String> {
    let git_cache_root = magic_home()?.join("cache").join("git");
    let staging = make_staging_dir(&git_cache_root, name)?;
    let staging_str = staging.to_string_lossy().to_string();

    let clone_res: Result<(), String> = (|| {
        match requested_rev {
            None => {
                if run_cmd_capture("git", &["clone", "--depth", "1", "--quiet", url, &staging_str]).is_err() {
                    let _ = fs::remove_dir_all(&staging);
                    run_cmd_capture("git", &["clone", "--quiet", url, &staging_str])?;
                }
            }
            Some(rev) => {
                if run_cmd_capture(
                    "git",
                    &["clone", "--depth", "1", "--branch", rev, "--quiet", url, &staging_str],
                )
                .is_err()
                {
                    let _ = fs::remove_dir_all(&staging);
                    fs::create_dir_all(&staging)
                        .map_err(|e| format!("cannot recreate {}: {e}", staging.display()))?;
                    run_cmd_capture("git", &["init", "--quiet", &staging_str])?;
                    run_cmd_capture("git", &["-C", &staging_str, "remote", "add", "origin", url])?;
                    if run_cmd_capture(
                        "git",
                        &["-C", &staging_str, "fetch", "--depth", "1", "--quiet", "origin", rev],
                    )
                    .is_ok()
                    {
                        run_cmd_capture("git", &["-C", &staging_str, "checkout", "--quiet", "FETCH_HEAD"])?;
                    } else {
                        run_cmd_capture("git", &["-C", &staging_str, "fetch", "--quiet", "origin"])?;
                        run_cmd_capture("git", &["-C", &staging_str, "checkout", "--quiet", rev])?;
                    }
                }
            }
        }
        Ok(())
    })();

    if let Err(e) = clone_res {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }

    let resolved_rev = match run_cmd_capture("git", &["-C", &staging_str, "rev-parse", "HEAD"]) {
        Ok(r) if !r.is_empty() => r,
        Ok(_) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!("git rev-parse HEAD returned empty SHA for `{name}`"));
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
    };

    if let Err(e) = validate_package_dir(&staging, name) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }

    let final_dir = git_cache_dir(name, url, &resolved_rev)?;
    if let Err(e) = replace_dir(&staging, &final_dir) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }

    let sha256 = hash_package_dir(&final_dir)?;
    Ok((resolved_rev, final_dir, sha256))
}

fn copy_dir_recursive(src_root: &Path, src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("cannot create {}: {e}", dst.display()))?;
    let canon_root = fs::canonicalize(src_root)
        .map_err(|e| format!("cannot canonicalize {}: {e}", src_root.display()))?;
    let entries = fs::read_dir(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("directory entry error: {e}"))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || name_str == "target" || name_str == ".magic" {
            continue;
        }
        let sp = entry.path();
        let dp = dst.join(&name);
        let meta = fs::symlink_metadata(&sp)
            .map_err(|e| format!("cannot stat {}: {e}", sp.display()))?;
        if meta.file_type().is_symlink() {
            let target = fs::canonicalize(&sp)
                .map_err(|e| format!("cannot resolve symlink {}: {e}", sp.display()))?;
            if !target.starts_with(&canon_root) {
                return Err(format!("symlink {} escapes registry package root", sp.display()));
            }
            if target.is_file() {
                fs::copy(&target, &dp)
                    .map_err(|e| format!("cannot copy {}: {e}", target.display()))?;
            }
        } else if meta.is_dir() {
            copy_dir_recursive(src_root, &sp, &dp)?;
        } else if meta.is_file() {
            fs::copy(&sp, &dp).map_err(|e| format!("cannot copy {}: {e}", sp.display()))?;
        }
    }
    Ok(())
}

fn verify_and_extract_tar_gz(archive: &Path, dst: &Path) -> Result<(), String> {
    let archive_str = archive.to_string_lossy().to_string();
    let dst_str = dst.to_string_lossy().to_string();
    let listing = run_cmd_capture("tar", &["-tzf", &archive_str])?;
    for raw_entry in listing.lines() {
        let trimmed = raw_entry.trim().trim_start_matches("./");
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('/') || trimmed.contains('\\') {
            return Err(format!("archive contains unsafe path `{raw_entry}`"));
        }
        for seg in trimmed.split('/') {
            if seg == ".." {
                return Err(format!("archive contains path traversal `{raw_entry}`"));
            }
        }
    }
    run_cmd_capture("tar", &["-xzf", &archive_str, "-C", &dst_str])?;
    Ok(())
}

fn parse_json_latest_field(src: &str) -> Option<String> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'"' => {
                let (key, next) = parse_json_string(bytes, i)?;
                i = next;
                if depth == 1 && key == "latest" {
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i] == b':' {
                        i += 1;
                        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                            i += 1;
                        }
                        if i < bytes.len() && bytes[i] == b'"' {
                            let (val, _) = parse_json_string(bytes, i)?;
                            return Some(val);
                        }
                    }
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

fn parse_json_string(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some((out, i + 1)),
            b'\\' => {
                i += 1;
                let esc = *bytes.get(i)?;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    _ => out.push(esc as char),
                }
                i += 1;
            }
            b => {
                out.push(b as char);
                i += 1;
            }
        }
    }
    None
}

fn semver_sort_key(ver: &str) -> (u64, u64, u64, String) {
    let base = ver.split('-').next().unwrap_or(ver);
    let mut parts = base.split('.');
    let major = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    (major, minor, patch, ver.to_string())
}

fn resolve_latest_registry_version(name: &str, registry_url: &str) -> Result<String, String> {
    let version = if let Some(local_root_str) = registry_url.strip_prefix("file://") {
        let local_root = PathBuf::from(local_root_str);
        if !local_root.is_dir() {
            return Err(format!(
                "local registry directory does not exist: {}",
                local_root.display()
            ));
        }
        let canon_reg = fs::canonicalize(&local_root)
            .map_err(|e| format!("cannot canonicalize {}: {e}", local_root.display()))?;
        let json_path = canon_reg.join("index").join(format!("{name}.json"));
        if json_path.is_file() {
            let src = fs::read_to_string(&json_path)
                .map_err(|e| format!("cannot read {}: {e}", json_path.display()))?;
            parse_json_latest_field(&src).ok_or_else(|| {
                format!(
                    "registry metadata {} is missing a string `latest` version",
                    json_path.display()
                )
            })?
        } else {
            let dir_path = canon_reg.join("index").join(name);
            if !dir_path.is_dir() {
                return Err(format!(
                    "package `{name}` not found in registry index at {}",
                    canon_reg.join("index").display()
                ));
            }
            let mut versions = Vec::new();
            let entries = fs::read_dir(&dir_path)
                .map_err(|e| format!("cannot read {}: {e}", dir_path.display()))?;
            for entry in entries {
                let entry = entry.map_err(|e| format!("directory error: {e}"))?;
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("toml") {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        versions.push(stem.to_string());
                    }
                }
            }
            versions.sort_by_key(|v| semver_sort_key(v));
            versions.pop().ok_or_else(|| {
                format!("package `{name}` has no published versions in {}", dir_path.display())
            })?
        }
    } else if registry_url.starts_with("https://") || registry_url.starts_with("http://") {
        let meta_url = format!("{registry_url}/index/{name}.json");
        let meta_src = run_cmd_capture("curl", &["-fsSL", &meta_url]).map_err(|e| {
            format!("cannot resolve latest version for `{name}` from {meta_url}: {e}")
        })?;
        parse_json_latest_field(&meta_src).ok_or_else(|| {
            format!("registry metadata from {meta_url} is missing a string `latest` version")
        })?
    } else {
        return Err(format!(
            "unsupported registry URL `{registry_url}` (expected `https://`, `http://`, or `file://`)"
        ));
    };
    if version.is_empty() || version.contains('/') || version.contains("..") || version.contains('\\') {
        return Err(format!("invalid resolved package version `{version}`"));
    }
    Ok(version)
}

fn fetch_registry_dep(name: &str, version: &str, registry_url: &str) -> Result<(PathBuf, String), String> {
    if version.is_empty() || version.contains('/') || version.contains("..") || version.contains('\\') {
        return Err(format!("invalid package version `{version}`"));
    }
    let reg_cache_root = magic_home()?.join("cache").join("registry");
    let staging = make_staging_dir(&reg_cache_root, name)?;

    let fetch_res: Result<Option<String>, String> = (|| {
        if let Some(local_root_str) = registry_url.strip_prefix("file://") {
            let local_root = PathBuf::from(local_root_str);
            if !local_root.is_dir() {
                return Err(format!(
                    "local registry directory does not exist: {}",
                    local_root.display()
                ));
            }
            let canon_reg = fs::canonicalize(&local_root)
                .map_err(|e| format!("cannot canonicalize {}: {e}", local_root.display()))?;
            let index_path = canon_reg.join("index").join(name).join(format!("{version}.toml"));
            if !index_path.is_file() {
                return Err(format!(
                    "package `{name}` v{version} not found in registry index at {}",
                    index_path.display()
                ));
            }
            let index_src = fs::read_to_string(&index_path)
                .map_err(|e| format!("cannot read {}: {e}", index_path.display()))?;
            let meta = parse_flat_toml(&index_src)?;
            if let Some(meta_name) = meta.get("name") {
                if meta_name != name {
                    return Err(format!(
                        "registry index mismatch: expected name `{name}`, found `{meta_name}`"
                    ));
                }
            }
            if let Some(meta_ver) = meta.get("version") {
                if meta_ver != version {
                    return Err(format!(
                        "registry index mismatch: expected version `{version}`, found `{meta_ver}`"
                    ));
                }
            }
            let expected_sha = meta.get("sha256").cloned();
            if let Some(archive_rel) = meta.get("archive") {
                validate_rel_subpath(archive_rel, "registry archive")?;
                let archive_path = fs::canonicalize(canon_reg.join(archive_rel))
                    .map_err(|e| format!("cannot find registry archive `{archive_rel}`: {e}"))?;
                if !archive_path.starts_with(&canon_reg) {
                    return Err("registry archive path escapes registry root".to_string());
                }
                if let Some(exp_arch_sha) = meta.get("archive_sha256") {
                    let bytes = fs::read(&archive_path)
                        .map_err(|e| format!("cannot read archive: {e}"))?;
                    let got = sha256_hex(&bytes);
                    if &got != exp_arch_sha {
                        return Err(format!(
                            "registry archive sha256 mismatch for `{name}` v{version}: expected {exp_arch_sha}, got {got}"
                        ));
                    }
                }
                verify_and_extract_tar_gz(&archive_path, &staging)?;
            } else if let Some(pkg_rel) = meta.get("path") {
                validate_rel_subpath(pkg_rel, "registry package path")?;
                let pkg_dir = fs::canonicalize(canon_reg.join(pkg_rel))
                    .map_err(|e| format!("cannot find registry package path `{pkg_rel}`: {e}"))?;
                if !pkg_dir.starts_with(&canon_reg) {
                    return Err("registry package path escapes registry root".to_string());
                }
                copy_dir_recursive(&pkg_dir, &pkg_dir, &staging)?;
            } else {
                let default_dir = canon_reg.join("packages").join(name).join(version);
                let default_arc = canon_reg.join("packages").join(name).join(format!("{version}.tar.gz"));
                if default_arc.is_file() {
                    verify_and_extract_tar_gz(&default_arc, &staging)?;
                } else if default_dir.is_dir() {
                    copy_dir_recursive(&default_dir, &default_dir, &staging)?;
                } else {
                    return Err(format!(
                        "registry index for `{name}` v{version} has no `archive` or `path`"
                    ));
                }
            }
            Ok(expected_sha)
        } else if registry_url.starts_with("https://") || registry_url.starts_with("http://") {
            let index_url = format!("{registry_url}/index/{name}/{version}.toml");
            let index_src = run_cmd_capture("curl", &["-fsSL", &index_url])?;
            let meta = parse_flat_toml(&index_src)?;
            let expected_sha = meta
                .get("sha256")
                .cloned()
                .ok_or_else(|| format!("remote registry index for `{name}` v{version} is missing `sha256`"))?;
            let archive_rel = meta
                .get("archive")
                .ok_or_else(|| format!("remote registry index for `{name}` v{version} is missing `archive`"))?;
            validate_rel_subpath(archive_rel, "registry archive")?;
            let archive_url = format!("{registry_url}/{archive_rel}");
            let tmp_archive = reg_cache_root.join(format!(".tmp-{name}-{version}-{}.tar.gz", process::id()));
            let tmp_archive_str = tmp_archive.to_string_lossy().to_string();
            let dl_res = run_cmd_capture("curl", &["-fsSL", "-o", &tmp_archive_str, &archive_url]);
            if let Err(e) = dl_res {
                let _ = fs::remove_file(&tmp_archive);
                return Err(e);
            }
            if let Some(exp_arch_sha) = meta.get("archive_sha256") {
                let bytes = fs::read(&tmp_archive)
                    .map_err(|e| format!("cannot read downloaded archive: {e}"))?;
                let got = sha256_hex(&bytes);
                if &got != exp_arch_sha {
                    let _ = fs::remove_file(&tmp_archive);
                    return Err(format!(
                        "registry archive sha256 mismatch for `{name}` v{version}: expected {exp_arch_sha}, got {got}"
                    ));
                }
            }
            let ext_res = verify_and_extract_tar_gz(&tmp_archive, &staging);
            let _ = fs::remove_file(&tmp_archive);
            ext_res?;
            Ok(Some(expected_sha))
        } else {
            Err(format!(
                "unsupported registry URL `{registry_url}` (expected `https://`, `http://`, or `file://`)"
            ))
        }
    })();

    let expected_sha = match fetch_res {
        Ok(s) => s,
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
    };

    if let Err(e) = validate_package_dir(&staging, name) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }

    let actual_sha = match hash_package_dir(&staging) {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
    };

    if let Some(exp) = expected_sha {
        if actual_sha != exp {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!(
                "registry sha256 verification failed for `{name}` v{version}: expected {exp}, got {actual_sha}"
            ));
        }
    }

    let final_dir = registry_cache_dir(name, version, registry_url)?;
    if let Err(e) = replace_dir(&staging, &final_dir) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    Ok((final_dir, actual_sha))
}

fn locate_project_manifest() -> Result<(PathBuf, PathBuf), String> {
    let cwd = env::current_dir().map_err(|e| format!("cannot get current directory: {e}"))?;
    let manifest_path = find_manifest_upward(&cwd).ok_or_else(|| {
        "no magic.toml found in current or parent directories (run `magic init` first)".to_string()
    })?;
    let manifest_dir = manifest_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    Ok((manifest_dir, manifest_path))
}

fn lock_entry_for_existing_dep(
    manifest_dir: &Path,
    name: &str,
    spec: &DepSpec,
    existing: Option<&LockEntry>,
) -> Result<LockEntry, String> {
    match spec {
        DepSpec::Path { path } => {
            let dep_dir = manifest_dir.join(path);
            validate_package_dir(&dep_dir, name)?;
            let sha256 = hash_package_dir(&dep_dir)?;
            Ok(LockEntry {
                name: name.to_string(),
                source: LockSource::Path { path: path.clone() },
                sha256,
            })
        }
        DepSpec::Git { git, rev } => {
            if let Some(ex) = existing {
                if let LockSource::Git { url, rev: locked_rev } = &ex.source {
                    if url == git {
                        let cache = git_cache_dir(name, url, locked_rev)?;
                        if cache.is_dir() {
                            return Ok(ex.clone());
                        }
                    }
                }
            }
            let (resolved_rev, _, sha256) = fetch_git_dep(name, git, rev.as_deref())?;
            Ok(LockEntry {
                name: name.to_string(),
                source: LockSource::Git {
                    url: git.clone(),
                    rev: resolved_rev,
                },
                sha256,
            })
        }
        DepSpec::Registry { version, registry } => {
            let reg_url = resolved_registry_url(registry.as_deref());
            if let Some(ex) = existing {
                if let LockSource::Registry {
                    registry: locked_reg,
                    version: locked_ver,
                } = &ex.source
                {
                    if locked_ver == version && locked_reg == &reg_url {
                        let cache = registry_cache_dir(name, version, locked_reg)?;
                        if cache.is_dir() {
                            return Ok(ex.clone());
                        }
                    }
                }
            }
            let (_, sha256) = fetch_registry_dep(name, version, &reg_url)?;
            Ok(LockEntry {
                name: name.to_string(),
                source: LockSource::Registry {
                    registry: reg_url,
                    version: version.clone(),
                },
                sha256,
            })
        }
    }
}

pub fn run_add(rest: &[String]) {
    if rest.is_empty() || rest[0].starts_with('-') {
        eprintln!(
            "usage:\n  magic add <name>[@<ver>] [--version <ver>] [--registry <url>]\n  magic add <name> --path <dir>\n  magic add <name> --git <url> [--rev <ref>]"
        );
        process::exit(2);
    }
    let (name, at_version) = match rest[0].split_once('@') {
        Some((pkg_name, ver)) => {
            if ver.is_empty() {
                eprintln!("magic add error: empty version after `@` in `{}`", rest[0]);
                process::exit(2);
            }
            (pkg_name.to_string(), Some(ver.to_string()))
        }
        None => (rest[0].clone(), None),
    };
    if let Err(e) = validate_pkg_name(&name) {
        eprintln!("magic add error: {e}");
        process::exit(2);
    }

    let mut path_opt: Option<String> = None;
    let mut git_opt: Option<String> = None;
    let mut rev_opt: Option<String> = None;
    let mut version_opt: Option<String> = at_version;
    let mut has_at_version = version_opt.is_some();
    let mut registry_opt: Option<String> = None;

    let mut i = 1usize;
    while i < rest.len() {
        match rest[i].as_str() {
            "--path" if i + 1 < rest.len() => {
                path_opt = Some(rest[i + 1].clone());
                i += 2;
            }
            "--git" if i + 1 < rest.len() => {
                git_opt = Some(rest[i + 1].clone());
                i += 2;
            }
            "--rev" if i + 1 < rest.len() => {
                rev_opt = Some(rest[i + 1].clone());
                i += 2;
            }
            "--version" if i + 1 < rest.len() => {
                if has_at_version {
                    eprintln!("magic add error: specify version with either `<name>@<ver>` or `--version`, not both");
                    process::exit(2);
                }
                has_at_version = true;
                version_opt = Some(rest[i + 1].clone());
                i += 2;
            }
            "--registry" if i + 1 < rest.len() => {
                registry_opt = Some(rest[i + 1].clone());
                i += 2;
            }
            other => {
                eprintln!("magic add error: unexpected or incomplete option `{other}`");
                process::exit(2);
            }
        }
    }

    let is_registry_explicit = version_opt.is_some() || registry_opt.is_some();
    let source_count =
        usize::from(path_opt.is_some()) + usize::from(git_opt.is_some()) + usize::from(is_registry_explicit);
    if source_count > 1 {
        eprintln!("magic add error: specify at most one source (`--path`, `--git`, or registry options)");
        process::exit(2);
    }
    if rev_opt.is_some() && git_opt.is_none() {
        eprintln!("magic add error: `--rev` can only be used with `--git`");
        process::exit(2);
    }

    let (manifest_dir, manifest_path) = match locate_project_manifest() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("magic add error: {e}");
            process::exit(1);
        }
    };
    let mut manifest = match load_manifest_file(&manifest_path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("magic add error: {e}");
            process::exit(1);
        }
    };
    let prev_lock = match load_lockfile_optional(&manifest_dir) {
        Ok(l) => l.unwrap_or(Lockfile {
            version: 1,
            packages: BTreeMap::new(),
        }),
        Err(e) => {
            eprintln!("magic add error: {e}");
            process::exit(1);
        }
    };

    let (dep_spec, new_lock_entry, summary) = if let Some(path) = path_opt {
        let dep_dir = manifest_dir.join(&path);
        if let Err(e) = validate_package_dir(&dep_dir, &name) {
            eprintln!("magic add error: {e}");
            process::exit(1);
        }
        let sha256 = match hash_package_dir(&dep_dir) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("magic add error: {e}");
                process::exit(1);
            }
        };
        let summary = format!("path={path}, sha256={sha256}");
        (
            DepSpec::Path { path: path.clone() },
            LockEntry {
                name: name.clone(),
                source: LockSource::Path { path },
                sha256,
            },
            summary,
        )
    } else if let Some(git_url) = git_opt {
        let (resolved_rev, _, sha256) = match fetch_git_dep(&name, &git_url, rev_opt.as_deref()) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("magic add error: {e}");
                process::exit(1);
            }
        };
        let summary = format!("git={git_url}, rev={resolved_rev}, sha256={sha256}");
        (
            DepSpec::Git {
                git: git_url.clone(),
                rev: rev_opt,
            },
            LockEntry {
                name: name.clone(),
                source: LockSource::Git {
                    url: git_url,
                    rev: resolved_rev,
                },
                sha256,
            },
            summary,
        )
    } else {
        let reg_url = resolved_registry_url(registry_opt.as_deref());
        let version = match version_opt {
            Some(v) => v,
            None => match resolve_latest_registry_version(&name, &reg_url) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("magic add error: {e}");
                    process::exit(1);
                }
            },
        };
        let (_, sha256) = match fetch_registry_dep(&name, &version, &reg_url) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("magic add error: {e}");
                process::exit(1);
            }
        };
        let summary = format!("registry={reg_url}, version={version}, sha256={sha256}");
        (
            DepSpec::Registry {
                version: version.clone(),
                registry: registry_opt,
            },
            LockEntry {
                name: name.clone(),
                source: LockSource::Registry {
                    registry: reg_url,
                    version,
                },
                sha256,
            },
            summary,
        )
    };

    manifest.dependencies.insert(name.clone(), dep_spec);

    let mut next_lock = Lockfile {
        version: 1,
        packages: BTreeMap::new(),
    };
    for (dep_name, spec) in &manifest.dependencies {
        if dep_name == &name {
            next_lock.packages.insert(dep_name.clone(), new_lock_entry.clone());
        } else {
            let entry = match lock_entry_for_existing_dep(
                &manifest_dir,
                dep_name,
                spec,
                prev_lock.packages.get(dep_name),
            ) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("magic add error: failed to lock existing dependency `{dep_name}`: {e}");
                    process::exit(1);
                }
            };
            next_lock.packages.insert(dep_name.clone(), entry);
        }
    }

    if let Err(e) = fs::write(&manifest_path, format_manifest(&manifest)) {
        eprintln!("magic add error: cannot write {}: {e}", manifest_path.display());
        process::exit(1);
    }
    let lock_path = manifest_dir.join("magic.lock");
    if let Err(e) = fs::write(&lock_path, format_lockfile(&next_lock)) {
        eprintln!("magic add error: cannot write {}: {e}", lock_path.display());
        process::exit(1);
    }
    println!("magic add ok: added `{name}` ({summary})");
}

pub fn run_remove(rest: &[String]) {
    if rest.len() != 1 || rest[0].starts_with('-') {
        eprintln!("usage: magic remove <name>");
        process::exit(2);
    }
    let name = &rest[0];
    let (manifest_dir, manifest_path) = match locate_project_manifest() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("magic remove error: {e}");
            process::exit(1);
        }
    };
    let mut manifest = match load_manifest_file(&manifest_path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("magic remove error: {e}");
            process::exit(1);
        }
    };
    if manifest.dependencies.remove(name).is_none() {
        eprintln!("magic remove error: dependency `{name}` is not in {}", manifest_path.display());
        process::exit(1);
    }
    if let Err(e) = fs::write(&manifest_path, format_manifest(&manifest)) {
        eprintln!("magic remove error: cannot write {}: {e}", manifest_path.display());
        process::exit(1);
    }
    let lock_path = manifest_dir.join("magic.lock");
    if lock_path.is_file() {
        let mut lock = match load_lockfile_optional(&manifest_dir) {
            Ok(Some(l)) => l,
            Ok(None) => Lockfile {
                version: 1,
                packages: BTreeMap::new(),
            },
            Err(e) => {
                eprintln!("magic remove error: {e}");
                process::exit(1);
            }
        };
        lock.packages.remove(name);
        if let Err(e) = fs::write(&lock_path, format_lockfile(&lock)) {
            eprintln!("magic remove error: cannot write {}: {e}", lock_path.display());
            process::exit(1);
        }
    }
    println!("magic remove ok: removed `{name}`");
}

fn verify_manifest_and_lock(manifest_dir: &Path, manifest: &Manifest, lock: Option<&Lockfile>) -> Result<usize, Vec<String>> {
    let mut errors = Vec::new();
    if manifest.dependencies.is_empty() {
        if let Some(l) = lock {
            if !l.packages.is_empty() {
                errors.push("magic.lock contains stale entries not listed in magic.toml".to_string());
            }
        }
        return if errors.is_empty() { Ok(0) } else { Err(errors) };
    }
    let Some(lock) = lock else {
        errors.push("magic.lock is missing (re-run `magic add` to generate lockfile)".to_string());
        return Err(errors);
    };
    for locked_name in lock.packages.keys() {
        if !manifest.dependencies.contains_key(locked_name) {
            errors.push(format!(
                "magic.lock contains `{locked_name}` which is not in magic.toml"
            ));
        }
    }
    for (dep_name, dep_spec) in &manifest.dependencies {
        let Some(entry) = lock.packages.get(dep_name) else {
            errors.push(format!("dependency `{dep_name}` is missing from magic.lock"));
            continue;
        };
        let dep_dir = match (dep_spec, &entry.source) {
            (DepSpec::Path { path: mp }, LockSource::Path { path: lp }) => {
                if mp != lp {
                    errors.push(format!(
                        "dependency `{dep_name}` path mismatch: magic.toml has `{mp}`, magic.lock has `{lp}`"
                    ));
                    continue;
                }
                manifest_dir.join(lp)
            }
            (DepSpec::Git { git: mg, .. }, LockSource::Git { url: lg, rev }) => {
                if mg != lg {
                    errors.push(format!(
                        "dependency `{dep_name}` git URL mismatch: magic.toml has `{mg}`, magic.lock has `{lg}`"
                    ));
                    continue;
                }
                match git_cache_dir(dep_name, lg, rev) {
                    Ok(d) => d,
                    Err(e) => {
                        errors.push(format!("dependency `{dep_name}`: {e}"));
                        continue;
                    }
                }
            }
            (
                DepSpec::Registry {
                    version: mv,
                    registry: mr,
                },
                LockSource::Registry {
                    registry: lr,
                    version: lv,
                },
            ) => {
                if mv != lv {
                    errors.push(format!(
                        "dependency `{dep_name}` version mismatch: magic.toml has `{mv}`, magic.lock has `{lv}`"
                    ));
                    continue;
                }
                if let Some(mreg) = mr {
                    if mreg.trim_end_matches('/') != lr {
                        errors.push(format!(
                            "dependency `{dep_name}` registry mismatch: magic.toml has `{mreg}`, magic.lock has `{lr}`"
                        ));
                        continue;
                    }
                }
                match registry_cache_dir(dep_name, lv, lr) {
                    Ok(d) => d,
                    Err(e) => {
                        errors.push(format!("dependency `{dep_name}`: {e}"));
                        continue;
                    }
                }
            }
            _ => {
                errors.push(format!(
                    "dependency `{dep_name}` source kind in magic.toml does not match magic.lock"
                ));
                continue;
            }
        };
        if !dep_dir.is_dir() {
            errors.push(format!(
                "dependency `{dep_name}` directory is missing on disk: {}",
                dep_dir.display()
            ));
            continue;
        }
        match hash_package_dir(&dep_dir) {
            Ok(actual_sha) => {
                if actual_sha != entry.sha256 {
                    errors.push(format!(
                        "dependency `{dep_name}` sha256 mismatch at {} (locked {}, actual {})",
                        dep_dir.display(),
                        entry.sha256,
                        actual_sha
                    ));
                }
            }
            Err(e) => errors.push(format!("dependency `{dep_name}` hash error: {e}")),
        }
    }
    if errors.is_empty() {
        Ok(manifest.dependencies.len())
    } else {
        Err(errors)
    }
}

pub fn run_pkg(rest: &[String]) {
    let Some(sub) = rest.first().map(String::as_str) else {
        eprintln!("usage:\n  magic pkg check\n  magic pkg list\n  magic pkg hash <dir>");
        process::exit(2);
    };
    match sub {
        "check" => {
            if rest.len() > 1 {
                eprintln!("usage: magic pkg check");
                process::exit(2);
            }
            let (manifest_dir, manifest_path) = match locate_project_manifest() {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("magic pkg check error: {e}");
                    process::exit(1);
                }
            };
            let manifest = match load_manifest_file(&manifest_path) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("magic pkg check error: {e}");
                    process::exit(1);
                }
            };
            let lock = match load_lockfile_optional(&manifest_dir) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("magic pkg check error: {e}");
                    process::exit(1);
                }
            };
            match verify_manifest_and_lock(&manifest_dir, &manifest, lock.as_ref()) {
                Ok(count) => {
                    println!(
                        "magic pkg check ok: {count} dependencies verified (all SHA-256 hashes match)"
                    );
                }
                Err(errors) => {
                    for err in errors {
                        eprintln!("magic pkg check FAILED: {err}");
                    }
                    process::exit(1);
                }
            }
        }
        "list" => {
            if rest.len() > 1 {
                eprintln!("usage: magic pkg list");
                process::exit(2);
            }
            let (manifest_dir, manifest_path) = match locate_project_manifest() {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("magic pkg list error: {e}");
                    process::exit(1);
                }
            };
            let manifest = match load_manifest_file(&manifest_path) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("magic pkg list error: {e}");
                    process::exit(1);
                }
            };
            let lock = match load_lockfile_optional(&manifest_dir) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("magic pkg list error: {e}");
                    process::exit(1);
                }
            };
            println!(
                "{} v{} (entry: {})",
                manifest.name, manifest.version, manifest.entry
            );
            if manifest.dependencies.is_empty() {
                println!("  (no dependencies)");
                return;
            }
            for (name, spec) in &manifest.dependencies {
                let lock_info = lock
                    .as_ref()
                    .and_then(|l| l.packages.get(name))
                    .map(|e| format!("sha256={}", &e.sha256[..12.min(e.sha256.len())]))
                    .unwrap_or_else(|| "unlocked".to_string());
                match spec {
                    DepSpec::Path { path } => {
                        println!("  {name}  path={path}  [{lock_info}]");
                    }
                    DepSpec::Git { git, rev } => {
                        let resolved = lock
                            .as_ref()
                            .and_then(|l| l.packages.get(name))
                            .and_then(|e| match &e.source {
                                LockSource::Git { rev, .. } => Some(rev.as_str()),
                                _ => None,
                            })
                            .or(rev.as_deref())
                            .unwrap_or("HEAD");
                        let short_rev = &resolved[..12.min(resolved.len())];
                        println!("  {name}  git={git} rev={short_rev}  [{lock_info}]");
                    }
                    DepSpec::Registry { version, registry } => {
                        let reg = lock
                            .as_ref()
                            .and_then(|l| l.packages.get(name))
                            .and_then(|e| match &e.source {
                                LockSource::Registry { registry, .. } => Some(registry.clone()),
                                _ => None,
                            })
                            .unwrap_or_else(|| resolved_registry_url(registry.as_deref()));
                        println!("  {name}  version={version} registry={reg}  [{lock_info}]");
                    }
                }
            }
        }
        "hash" => {
            if rest.len() != 2 {
                eprintln!("usage: magic pkg hash <dir>");
                process::exit(2);
            }
            let dir = Path::new(&rest[1]);
            if !dir.is_dir() {
                eprintln!("magic pkg hash error: directory does not exist: {}", dir.display());
                process::exit(1);
            }
            match hash_package_dir(dir) {
                Ok(h) => println!("{h}"),
                Err(e) => {
                    eprintln!("magic pkg hash error: {e}");
                    process::exit(1);
                }
            }
        }
        other => {
            eprintln!("magic pkg: unknown subcommand `{other}` (expected `check`, `list`, or `hash`)");
            process::exit(2);
        }
    }
}
