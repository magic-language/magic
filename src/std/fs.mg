fn read_text(path: str) -> Result<str, str> needs { fs } {
    return fs_read_text(path)
}

fn write_text(path: str, text: str) -> Result<i64, str> needs { fs } {
    return fs_write_text(path, text)
}

fn write_text_sync(path: str, text: str) -> Result<i64, str> needs { fs } {
    return fs_write_text_sync(path, text)
}

fn append_text(path: str, text: str) -> Result<i64, str> needs { fs } {
    return fs_append_text(path, text)
}

fn read_bytes(path: str) -> Result<[u8], str> needs { fs } {
    return fs_read_bytes(path)
}

fn write_bytes(path: str, data: [u8]) -> Result<i64, str> needs { fs } {
    return fs_write_bytes(path, data)
}

fn rename(from: str, to: str) -> Result<bool, str> needs { fs } {
    return fs_rename(from, to)
}

fn hard_link(src: str, dst: str) -> Result<bool, str> needs { fs } {
    return fs_hard_link(src, dst)
}

fn exists(path: str) -> Result<bool, str> needs { fs } {
    return fs_exists(path)
}

fn remove(path: str) -> i64 needs { fs } {
    return fs_remove(path)
}

fn mkdir_all(path: str) -> Result<bool, str> needs { fs } {
    return fs_mkdir_all(path)
}

fn list_dir(path: str) -> Result<[str], str> needs { fs } {
    return fs_list_dir(path)
}

fn is_dir(path: str) -> bool needs { fs } {
    return fs_is_dir(path)
}

fn stat_size(path: str) -> Result<i64, str> needs { fs } {
    return fs_stat_size(path)
}

fn chmod(path: str, mode: i64) -> Result<bool, str> needs { fs } {
    return fs_chmod(path, mode)
}

fn create_private(path: str, data: [u8]) -> Result<i64, str> needs { fs } {
    return fs_create_private(path, data)
}

fn write_atomic(path: str, data: [u8]) -> Result<i64, str> needs { fs } {
    return fs_write_atomic(path, data)
}

fn mtime_ms(path: str) -> Result<i64, str> needs { fs } {
    return fs_mtime_ms(path)
}
