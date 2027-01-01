pub mod common;

use common::{Engine, HOSTS, parity};

#[test]
fn sha512_fips_vectors_and_raw_octets() {
    parity(&HOSTS, r#"
import std/crypto as crypto

fn vector(message: str, digest: str) {
    assert crypto.sha512_hex(message) == digest
    let raw: [u8] = crypto.sha512_bytes(str_to_bytes(message))
    assert raw.len() == 64 and hex_encode(raw) == digest
}

fn main() {
    vector("", "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e")
    vector("abc", "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f")
    vector("abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu", "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909")
    assert hex_encode(crypto.sha512_bytes([0,255,128])) == "2b60394e2123658df234eb52f83e93b28277add493936ba37e80bb0003a9136a03d471e70b3345e69a365053e9bf459a13c98e169fbbd5d88ab5dad5642c4d20"
}
"#, "");
}

#[test]
fn argon2id_rfc9106_section_5_3_with_secret_and_associated_data() {
    parity(&HOSTS, r#"
import std/crypto as crypto

fn vector() -> Result<bool, str> {
    let password = bytes_to_str(hex_decode("01".repeat(32))?)?
    let salt = hex_decode("02".repeat(16))?
    let secret = hex_decode("03".repeat(8))?
    let ad = hex_decode("04".repeat(12))?
    let tag = crypto.argon2id_hash_ex(password, salt, secret, ad, 32, 3, 4, 32)?
    assert hex_encode(tag) == "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659"
    assert crypto.argon2id_hash_ex(password, salt, [], [], 32, 3, 4, 32)? == crypto.argon2id_hash(password, salt, 32, 3, 4, 32)?
    return Ok(true)
}

fn main() { assert vector() == Ok(true) }
"#, "");
}

#[test]
fn argon2id_public_vector_and_mismatches() {
    parity(&HOSTS, r#"
import std/crypto as crypto

fn verify() -> Result<bool, str> {
    let password = bytes_to_str(hex_decode("01".repeat(32))?)?
    let salt = hex_decode("02".repeat(16))?
    let expected = hex_decode("03aab965c12001c9d7d0d2de33192c0494b684bb148196d73c1df1acaf6d0c2e")?
    assert crypto.argon2id_hash(password, salt, 32, 3, 4, 32)? == expected
    assert crypto.argon2id_verify(password, salt, 32, 3, 4, expected) == Ok(true)
    assert crypto.argon2id_verify("wrong", salt, 32, 3, 4, expected) == Ok(false)
    for index in [0, 15, 31] {
        let mut bad = hex_decode(hex_encode(expected))?
        bad[index] = bad[index] ^ u8(1)
        assert crypto.argon2id_verify(password, salt, 32, 3, 4, bad) == Ok(false)
    }
    let short = crypto.argon2id_hash("password", str_to_bytes("somesalt"), 8, 1, 1, 4)?
    assert hex_encode(short) == "6b7a947d"
    assert crypto.argon2id_verify("password", str_to_bytes("somesalt"), 8, 1, 1, short)?
    return Ok(true)
}

fn main() { assert verify() == Ok(true) }
"#, "");
}

#[test]
fn argon2id_rejects_invalid_inputs_before_allocation_or_narrowing() {
    parity(&HOSTS, r#"
import std/crypto as crypto

fn invalid(salt: [u8], m: i64, t: i64, p: i64) {
    assert crypto.argon2id_hash("pw", salt, m, t, p, 4).is_err()
    assert crypto.argon2id_verify("pw", salt, m, t, p, [1,2,3,4]).is_err()
}

fn main() {
    let salt = str_to_bytes("somesalt")
    invalid(str_to_bytes("1234567"), 32, 1, 1)
    invalid(salt, 31, 1, 4)
    for n in [-1, 0, 4294967304] {
        invalid(salt, n, 1, 1)
        invalid(salt, 32, n, 1)
        invalid(salt, 32, 1, n)
    }
    for n in [-1, 0, 3, 4294967300] {
        assert crypto.argon2id_hash("pw", salt, 32, 1, 1, n).is_err()
    }
    assert crypto.argon2id_verify("pw", salt, 32, 1, 1, [1,2,3]).is_err()
}
"#, "");
}

#[test]
fn release_argon2id_19_mib_under_500_ms() {
    parity(&[Engine::Release], r#"
import std/crypto as crypto

fn main() needs { clock, io } {
    let salt = str_to_bytes("somesalt")
    let start = clock_us()
    let tag = crypto.argon2id_hash("password", salt, 19456, 2, 1, 32)
    let elapsed = clock_us() - start
    assert hex_encode(tag.unwrap_or([])) == "3cbd356a63f2794bb11bb1f4bc8af95fea87919bd69c79860465c562f87ccf61"
    if elapsed >= 500000 { print(elapsed) }
    assert elapsed > 0 and elapsed < 500000
}
"#, "");
}
