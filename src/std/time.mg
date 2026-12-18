fn now_ms() -> i64 needs { clock } {
    return now_ms()
}

fn clock_us() -> i64 needs { clock } {
    return clock_us()
}

fn sleep_ms(ms: i64) needs { clock } {
    sleep_ms(ms)
}
