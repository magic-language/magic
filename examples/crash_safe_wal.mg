import std/env as env

fn record(account: str, amount: i64) -> str {
    let payload = f"{account} {amount}"
    return f"{sha256_hex(payload)} {payload}\n"
}

fn recover(path: str) -> Result<Map<str, i64>, str> needs { fs } {
    let log = fs_read_bytes(path)?
    let data = bytes_view(log)
    let accounts: Map<str, i64> = {}
    let _ = accounts.reserve(16)?
    let mut offset = 0
    while offset < data.len() {
        let end = data.find_byte(10, offset)
        if end == -1 {
            let _ = fs_write_atomic(path, data.slice(0, offset).to_owned())?
            break
        }
        let line = bytes_to_str(data.slice(offset, end).to_owned())?
        let fields = line.split(" ")
        if fields.len() != 3 or fields[0] != sha256_hex(fields[1] + " " + fields[2]) {
            return Err("invalid WAL record")
        }
        match str_view(fields[2]).parse_i64() {
            Some(amount) {
                accounts.add(fields[1], amount)
            }
            None {
                return Err("invalid WAL amount")
            }
        }
        offset = end + 1
    }
    return Ok(accounts)
}

fn exercise() -> Result<i64, str> needs { fs, env, rand } {
    let dir = env.get("TMPDIR").unwrap_or("/tmp")
    let id = rand_u64()
    let path = f"{dir}/magic-wal-{id}.log"
    let _ = fs_create_private(path, [])?
    defer fs_remove(path)
    let committed = record("inventory", 12) + record("inventory", -3)
    let _ = fs_append_text(path, committed)?
    let _ = fs_append_text(path, "torn final record")?
    let balances = recover(path)?
    assert fs_read_text(path)? == committed
    return Ok(balances.get("inventory").unwrap_or(0))
}

fn main() needs { fs, env, rand, io } {
    assert exercise() == Ok(9)
    print("inventory=9 after recovery")
}
