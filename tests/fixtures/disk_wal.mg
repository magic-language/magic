fn record_crc(seq: i64, account: i64, delta: i64) -> i64 {
    return seq * 131 + account * 17 + delta
}

fn run_disk_wal(path: str, total_records: i64) -> i64 needs { fs } {
    let chunk_records: i64 = 2048
    let chunk_i64s: i64 = 8192
    let mut checksum: i64 = 0
    arena {
        let mut buf: [i64] = arena.slice(chunk_i64s, 0)
        let wf = fs_open_write(path)
        let mut pending: i64 = 0
        for i in range(total_records) {
            let seq = i
            let account = i * 2654435761 % 10000
            let delta = (i * 31 + 7) % 2001 - 1000
            let crc = record_crc(seq, account, delta)
            let base = pending * 4
            buf[base] = seq
            buf[base + 1] = account
            buf[base + 2] = delta
            buf[base + 3] = crc
            pending = pending + 1
            if pending == chunk_records {
                let wrote = fs_write_i64_buf(wf, buf, pending * 4)
                assert wrote == pending * 4
                pending = 0
            }
        }
        if pending > 0 {
            let wrote = fs_write_i64_buf(wf, buf, pending * 4)
            assert wrote == pending * 4
        }
        let sync_rc = fs_sync(wf)
        assert sync_rc == 0
        fs_close(wf)
        let rf = fs_open_read(path)
        let mut verified: i64 = 0
        while true {
            let got = fs_read_i64_buf(rf, buf, chunk_i64s)
            if got <= 0 {
                break
            }
            let recs = got / 4
            for r in range(recs) {
                let base = r * 4
                let seq = buf[base]
                let account = buf[base + 1]
                let delta = buf[base + 2]
                let crc = buf[base + 3]
                assert crc == record_crc(seq, account, delta)
                checksum = checksum + delta + account
                verified = verified + 1
            }
        }
        fs_close(rf)
        assert verified == total_records
    }
    let rm_rc = fs_remove(path)
    assert rm_rc == 0
    return checksum
}

fn main() needs { io, fs } {
    let path = "magic_disk_wal_bench.bin"
    let t0 = clock_us()
    let checksum = run_disk_wal(path, 100000)
    let t1 = clock_us()
    let elapsed_ms = f64(t1 - t0) / 1000.0
    print(f"checksum={checksum}")
    print(f"elapsed_ms={fmt_f64(elapsed_ms, 2)}")
}

test "disk wal writes fsyncs reads and verifies CRCs" with fs {
    let cs = run_disk_wal("magic_disk_wal_test.bin", 5000)
    assert cs == 24979858
}
