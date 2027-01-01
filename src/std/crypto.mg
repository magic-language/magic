fn sha256_bytes(data: [u8]) -> [u8] {
    return sha256_bytes(data)
}

fn sha256_hex(s: str) -> str {
    return sha256_hex(s)
}

fn hmac_sha256(key: [u8], msg: [u8]) -> [u8] {
    return hmac_sha256(key, msg)
}

fn hmac_sha256_hex(key: str, msg: str) -> str {
    return hmac_sha256_hex(key, msg)
}

fn const_time_eq(a: str, b: str) -> bool {
    return const_time_eq(a, b)
}

fn ed25519_public_key(seed: [u8]) -> Result<[u8], str> {
    return ed25519_public_key(seed)
}

fn ed25519_sign(seed: [u8], msg: [u8]) -> Result<[u8], str> {
    return ed25519_sign(seed, msg)
}

fn ed25519_verify(pubkey: [u8], msg: [u8], sig: [u8]) -> bool {
    return ed25519_verify(pubkey, msg, sig)
}

fn hex_encode(data: [u8]) -> str {
    return hex_encode(data)
}

fn hex_decode(s: str) -> Result<[u8], str> {
    return hex_decode(s)
}

fn base64_encode(data: [u8]) -> str {
    return base64_encode(data)
}

fn base64_decode(s: str) -> Result<[u8], str> {
    return base64_decode(s)
}

fn base64url_encode(data: [u8]) -> str {
    return base64url_encode(data)
}

fn base64url_decode(s: str) -> Result<[u8], str> {
    return base64url_decode(s)
}

fn url_encode(s: str) -> str {
    return url_encode(s)
}

fn url_decode(s: str) -> Result<str, str> {
    return url_decode(s)
}

fn sha512_bytes(data: [u8]) -> [u8] {
    return sha512_bytes(data)
}

fn sha512_hex(s: str) -> str {
    return sha512_hex(s)
}

fn argon2id_hash(password: str, salt: [u8], m_cost_kib: i64, t_cost: i64, parallelism: i64, out_len: i64) -> Result<[u8], str> {
    return argon2id_hash(password, salt, m_cost_kib, t_cost, parallelism, out_len)
}

fn argon2id_verify(password: str, salt: [u8], m_cost_kib: i64, t_cost: i64, parallelism: i64, expected: [u8]) -> Result<bool, str> {
    return argon2id_verify(password, salt, m_cost_kib, t_cost, parallelism, expected)
}

fn argon2id_hash_ex(password: str, salt: [u8], secret: [u8], ad: [u8], m_cost_kib: i64, t_cost: i64, parallelism: i64, out_len: i64) -> Result<[u8], str> {
    return argon2id_hash_ex(password, salt, secret, ad, m_cost_kib, t_cost, parallelism, out_len)
}
