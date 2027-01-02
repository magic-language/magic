use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use super::{BuildHasher, is_nonempty_regular_file, map_clang_spawn_err, toolchain_fingerprint};

pub(super) struct VendorUnit {
    pub name: &'static str,
    pub source: (&'static str, &'static str),
    pub headers: &'static [(&'static str, &'static str)],
    pub defines: &'static [&'static str],
}

#[derive(Default, Clone, Copy)]
pub(super) struct VendorNeeds {
    pub json: bool,
    pub http: bool,
    pub crypto: bool,
}

pub(super) struct VendorBuild {
    pub include_dir: PathBuf,
    pub objects: Vec<PathBuf>,
}

const YYJSON_UNIT: VendorUnit = VendorUnit {
    name: "yyjson",
    source: ("yyjson.c", include_str!("vendor/yyjson/yyjson.c")),
    headers: &[("yyjson.h", include_str!("vendor/yyjson/yyjson.h"))],
    defines: &[
        "YYJSON_READER_DEPTH_LIMIT=129",
        "YYJSON_DISABLE_INCR_READER=1",
        "YYJSON_DISABLE_UTILS=1",
        "YYJSON_DISABLE_FILE=1",
        "YYJSON_DISABLE_NON_STANDARD=1",
    ],
};

const PICOHTTPPARSER_UNIT: VendorUnit = VendorUnit {
    name: "picohttpparser",
    source: ("picohttpparser.c", include_str!("vendor/picohttpparser/picohttpparser.c")),
    headers: &[("picohttpparser.h", include_str!("vendor/picohttpparser/picohttpparser.h"))],
    defines: &[],
};

const MONOCYPHER_UNIT: VendorUnit = VendorUnit {
    name: "monocypher",
    source: ("monocypher.c", include_str!("vendor/monocypher/monocypher.c")),
    headers: &[("monocypher.h", include_str!("vendor/monocypher/monocypher.h"))],
    defines: &[],
};

const MONOCYPHER_ED25519_UNIT: VendorUnit = VendorUnit {
    name: "monocypher-ed25519",
    source: ("monocypher-ed25519.c", include_str!("vendor/monocypher/monocypher-ed25519.c")),
    headers: &[
        ("monocypher.h", include_str!("vendor/monocypher/monocypher.h")),
        ("monocypher-ed25519.h", include_str!("vendor/monocypher/monocypher-ed25519.h")),
    ],
    defines: &[],
};

const BEARSSL_SHA2SMALL_UNIT: VendorUnit = VendorUnit {
    name: "bearssl-sha2small",
    source: ("sha2small.c", include_str!("vendor/bearssl/sha2small.c")),
    headers: &[("inner.h", include_str!("vendor/bearssl/inner.h"))],
    defines: &[],
};

const BEARSSL_HMAC_UNIT: VendorUnit = VendorUnit {
    name: "bearssl-hmac",
    source: ("hmac.c", include_str!("vendor/bearssl/hmac.c")),
    headers: &[("inner.h", include_str!("vendor/bearssl/inner.h"))],
    defines: &[],
};

pub(super) fn units(needs: &VendorNeeds) -> Vec<&'static VendorUnit> {
    let mut out = Vec::new();
    if needs.json {
        out.push(&YYJSON_UNIT);
    }
    if needs.http {
        out.push(&PICOHTTPPARSER_UNIT);
    }
    if needs.crypto {
        out.push(&MONOCYPHER_UNIT);
        out.push(&MONOCYPHER_ED25519_UNIT);
        out.push(&BEARSSL_SHA2SMALL_UNIT);
        out.push(&BEARSSL_HMAC_UNIT);
    }
    out
}

pub(super) fn fingerprint(units: &[&VendorUnit]) -> String {
    let mut h = BuildHasher::new(b"magic-vendor-fp-v1\0");
    for unit in units {
        h.feed_part(unit.name);
        h.feed_part(unit.source.0);
        h.feed_part(unit.source.1);
        for (hname, hsrc) in unit.headers {
            h.feed_part(hname);
            h.feed_part(hsrc);
        }
        for def in unit.defines {
            h.feed_part(def);
        }
    }
    h.finish()
}

pub(super) fn build(
    units: &[&VendorUnit],
    compile_flags: &[String],
    cache: Option<&Path>,
    work: &Path,
) -> Result<VendorBuild, String> {
    let include_dir = work.join("vendor_inc");
    fs::create_dir_all(&include_dir)
        .map_err(|e| format!("failed to create vendor include dir: {e}"))?;

    for unit in units {
        for (hname, hsrc) in unit.headers {
            let hpath = include_dir.join(hname);
            if !hpath.exists() {
                fs::write(&hpath, hsrc)
                    .map_err(|e| format!("failed to write vendor header {hname}: {e}"))?;
            }
        }
    }

    if let Some(dir) = cache {
        let _ = fs::create_dir_all(dir);
    }

    struct Task<'a> {
        unit: &'a VendorUnit,
        key: String,
        final_obj: PathBuf,
        cached_target: Option<PathBuf>,
    }

    let mut objects = Vec::with_capacity(units.len());
    let mut misses: Vec<Task<'_>> = Vec::new();

    for unit in units {
        let mut h = BuildHasher::new(b"magic-vendor-obj-v1\0");
        h.feed_part(toolchain_fingerprint());
        h.feed_part(unit.name);
        h.feed_part(unit.source.0);
        h.feed_part(unit.source.1);
        for (hname, hsrc) in unit.headers {
            h.feed_part(hname);
            h.feed_part(hsrc);
        }
        for def in unit.defines {
            h.feed_part(def);
        }
        h.feed_args(compile_flags);
        let key = h.finish();

        if let Some(dir) = cache {
            let cached_obj = dir.join(format!("vendor-{}-{key}.o", unit.name));
            if is_nonempty_regular_file(&cached_obj) {
                objects.push(cached_obj);
                continue;
            }
            objects.push(cached_obj.clone());
            misses.push(Task {
                unit,
                key,
                final_obj: cached_obj.clone(),
                cached_target: Some(cached_obj),
            });
        } else {
            let local_obj = work.join(format!("vendor_{}.o", unit.name.replace('-', "_")));
            objects.push(local_obj.clone());
            misses.push(Task {
                unit,
                key,
                final_obj: local_obj,
                cached_target: None,
            });
        }
    }

    if !misses.is_empty() {
        let pid = std::process::id();
        let avail = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let workers = misses.len().min(avail.min(8)).max(1);
        let next_idx = AtomicUsize::new(0);
        let first_err: Mutex<Option<String>> = Mutex::new(None);

        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    if first_err.lock().unwrap().is_some() {
                        break;
                    }
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= misses.len() {
                        break;
                    }
                    let task = &misses[idx];
                    let src_path = work.join(format!("src_{}_{}", idx, task.unit.source.0));
                    if let Err(e) = fs::write(&src_path, task.unit.source.1) {
                        let mut slot = first_err.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(format!("failed to write vendor source {}: {e}", task.unit.name));
                        }
                        break;
                    }
                    let compile_out = if let Some(dir) = cache {
                        dir.join(format!("tmp_{pid}_{idx}_{}.o", task.key))
                    } else {
                        task.final_obj.clone()
                    };
                    let _ = fs::remove_file(&compile_out);
                    let mut cmd = Command::new("clang");
                    for f in compile_flags {
                        cmd.arg(f);
                    }
                    for def in task.unit.defines {
                        cmd.arg(format!("-D{def}"));
                    }
                    cmd.arg("-I")
                        .arg(&include_dir)
                        .arg("-c")
                        .arg(&src_path)
                        .arg("-o")
                        .arg(&compile_out);
                    let out = match cmd.output() {
                        Ok(o) => o,
                        Err(e) => {
                            let _ = fs::remove_file(&compile_out);
                            let mut slot = first_err.lock().unwrap();
                            if slot.is_none() {
                                *slot = Some(map_clang_spawn_err(e));
                            }
                            break;
                        }
                    };
                    let _ = fs::remove_file(&src_path);
                    if !out.status.success() {
                        let _ = fs::remove_file(&compile_out);
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        let mut slot = first_err.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(format!(
                                "clang exited with status {} compiling vendor {}: {stderr}",
                                out.status, task.unit.name
                            ));
                        }
                        break;
                    }
                    if !is_nonempty_regular_file(&compile_out) {
                        let _ = fs::remove_file(&compile_out);
                        let mut slot = first_err.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(format!(
                                "clang produced an empty or missing object file compiling vendor {}",
                                task.unit.name
                            ));
                        }
                        break;
                    }
                    if let Some(ref cached_obj) = task.cached_target {
                        if fs::rename(&compile_out, cached_obj).is_err() {
                            if !is_nonempty_regular_file(cached_obj) {
                                let _ = fs::remove_file(&compile_out);
                                let mut slot = first_err.lock().unwrap();
                                if slot.is_none() {
                                    *slot = Some(format!("failed to store cached vendor object {}", task.unit.name));
                                }
                                break;
                            }
                            let _ = fs::remove_file(&compile_out);
                        }
                    }
                });
            }
        });

        if let Some(err) = first_err.into_inner().unwrap() {
            return Err(err);
        }
    }

    Ok(VendorBuild { include_dir, objects })
}
