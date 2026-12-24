fn producer(ch: chan<i64>, val: i64) needs { async } {
    send(ch, val)
}

fn consumer(ch: chan<i64>, out: chan<i64>, count: i64) needs { async } {
    let acc = 0
    let i = 0
    while i < count {
        acc = acc + recv(ch)
        i = i + 1
    }
    send(out, acc)
}

fn heavy_kernel(seed: i64) -> i64 {
    let x = (seed * 1103515245 + 12345) % 2147483647
    if x < 0 {
        x = -x
    }
    let i = 0
    while i < 2000 {
        x = (x * 1103515245 + 12345) % 2147483647
        if x < 0 {
            x = -x
        }
        i = i + 1
    }
    return x % 1000
}

fn main() needs { io, async, par } {
    let total_tasks = 10000
    let num_consumers = 4
    let per_consumer = total_tasks / num_consumers
    let work_ch = chan(64)
    let done_ch = chan(num_consumers)
    let t0 = clock_us()
    scope {
        let c = 0
        while c < num_consumers {
            spawn consumer(work_ch, done_ch, per_consumer)
            c = c + 1
        }
        let i = 1
        while i <= total_tasks {
            spawn producer(work_ch, i)
            i = i + 1
        }
    }
    let green_us = clock_us() - t0
    let sum_received = 0
    let k = 0
    while k < num_consumers {
        sum_received = sum_received + recv(done_ch)
        k = k + 1
    }
    let expected = total_tasks * (total_tasks + 1) / 2
    print("part A (M:N work-stealing green threads):")
    print("  green_tasks_spawned=", total_tasks + num_consumers, "bounded_chan_cap=64")
    print("  sum_received=", sum_received, "expected=", expected, "match=", sum_received == expected)
    print("  workers=", sched_workers(), "tasks_executed=", sched_executed(), "tasks_stolen=", sched_stolen())
    print("  wall_us=", green_us, "wall_ms=", green_us / 1000)
    let n = 40000
    let inputs = range(n)
    let ts0 = clock_us()
    let seq_out = map(inputs, heavy_kernel)
    let seq_total = seq_out.sum()
    let seq_us = clock_us() - ts0
    let tp0 = clock_us()
    let par_out = parallel_map(inputs, heavy_kernel)
    let par_total = par_out.sum()
    let par_us = clock_us() - tp0
    let tp2 = clock_us()
    let par_sum_total = parallel_sum(n, heavy_kernel)
    let par_sum_us = clock_us() - tp2
    let speedup_x10 = seq_us * 10 / max(par_us, 1)
    let sum_speedup_x10 = seq_us * 10 / max(par_sum_us, 1)
    print("part B (single-thread vs OS thread pool):")
    print("  items=", n, "os_threads=", cpu_threads())
    print("  single_thread:   wall_us=", seq_us, "wall_ms=", seq_us / 1000, "checksum=", seq_total)
    print("  parallel_map:    wall_us=", par_us, "wall_ms=", par_us / 1000, "checksum=", par_total, "speedup_x10=", speedup_x10)
    print("  parallel_sum:    wall_us=", par_sum_us, "wall_ms=", par_sum_us / 1000, "checksum=", par_sum_total, "speedup_x10=", sum_speedup_x10)
    print("  checksums_match=", seq_total == par_total and par_total == par_sum_total)
}
