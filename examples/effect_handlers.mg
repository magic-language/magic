effect TimeSource {
    fn milliseconds() -> i64
}

struct SystemTime {
    offset: i64
}

impl TimeSource for SystemTime {
    fn milliseconds(self) -> i64 needs { clock } {
        return now_ms() + self.offset
    }
}

struct TestTime {
    milliseconds: i64
}

impl TimeSource for TestTime {
    fn milliseconds(self) -> i64 {
        return self.milliseconds
    }
}

fn has_expired(expires_at: i64) -> bool needs { TimeSource } {
    return TimeSource.milliseconds() >= expires_at
}

fn main() needs { clock, io } {
    handle TimeSource with SystemTime(offset: 0) {
        assert has_expired(0)
    }
    handle TimeSource with TestTime(milliseconds: 500) {
        assert not has_expired(501)
        assert has_expired(500)
    }
    print("lease expiry checked with system and test clocks")
}
