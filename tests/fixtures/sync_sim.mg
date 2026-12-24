struct SyncWorld {
    server_ver: i64
    server_val: i64
    actors: i64
    client_base_ver: [i64]
    client_val: [i64]
    client_dirty: [bool]
    client_conflicts: [i64]
    last_write_ms: i64
    lost_updates: i64
    total_commits: i64
    dropped_packets: i64
}

fn can_commit(client_ver: i64, server_ver: i64) -> bool {
    return client_ver == server_ver
}

fn next_version(ver: i64) -> i64 {
    requires ver >= 1
    requires ver < 1000000000
    ensures result == ver + 1
    return ver + 1
}

fn conflict_after_attempt(prev_conflicts: i64, client_ver: i64, server_ver: i64) -> i64 {
    if can_commit(client_ver, server_ver) {
        return prev_conflicts
    }
    return prev_conflicts + 1
}

fn sim_actions() -> i64 {
    return 4
}

fn sim_init(actors: i64) -> SyncWorld {
    let mut base_ver: [i64] = []
    let mut vals: [i64] = []
    let mut dirty: [bool] = []
    let mut conflicts: [i64] = []
    for i in range(actors) {
        base_ver.push(1)
        vals.push(100)
        dirty.push(false)
        conflicts.push(0)
    }
    return SyncWorld(server_ver: 1, server_val: 100, actors: actors, client_base_ver: base_ver, client_val: vals, client_dirty: dirty, client_conflicts: conflicts, last_write_ms: 1000, lost_updates: 0, total_commits: 0, dropped_packets: 0)
}

fn sim_step(state: SyncWorld, actor: i64, action: i64, clock_ms: i64, drop_net: bool) -> SyncWorld {
    let mut w = state
    if actor < 0 or actor >= w.actors {
        return w
    }
    if action == 0 {
        w.client_val[actor] = w.client_val[actor] + (actor + 1) * 10 + 1
        w.client_dirty[actor] = true
        return w
    }
    if drop_net {
        w.dropped_packets = w.dropped_packets + 1
        return w
    }
    if action == 1 {
        if w.client_dirty[actor] {
            let base_v = w.client_base_ver[actor]
            if can_commit(base_v, w.server_ver) {
                w.server_ver = next_version(w.server_ver)
                w.server_val = w.client_val[actor]
                w.client_base_ver[actor] = w.server_ver
                w.client_dirty[actor] = false
                w.last_write_ms = clock_ms
                w.total_commits = w.total_commits + 1
            } else {
                w.client_conflicts[actor] = conflict_after_attempt(w.client_conflicts[actor], base_v, w.server_ver)
            }
        }
        return w
    }
    if action == 2 {
        if not w.client_dirty[actor] {
            w.client_base_ver[actor] = w.server_ver
            w.client_val[actor] = w.server_val
        }
        return w
    }
    if action == 3 {
        if w.client_dirty[actor] and w.client_base_ver[actor] < w.server_ver {
            w.client_val[actor] = w.server_val + (actor + 1)
            w.client_base_ver[actor] = w.server_ver
        }
        return w
    }
    return w
}

fn sim_invariant(w: SyncWorld) -> bool {
    if w.lost_updates != 0 {
        return false
    }
    if w.server_ver != 1 + w.total_commits {
        return false
    }
    for i in range(w.actors) {
        let bv = w.client_base_ver[i]
        if bv < 1 or bv > w.server_ver {
            return false
        }
        if not w.client_dirty[i] and bv == w.server_ver {
            if w.client_val[i] != w.server_val {
                return false
            }
        }
    }
    return true
}

test "optimistic sync rejects stale overwrite and resolves cleanly" {
    let mut w = sim_init(3)
    w = sim_step(w, 0, 0, 1010, false)
    w = sim_step(w, 1, 0, 1020, false)
    w = sim_step(w, 0, 1, 1030, false)
    assert w.server_ver == 2
    assert sim_invariant(w)
    w = sim_step(w, 1, 1, 1040, false)
    assert w.server_ver == 2
    assert w.client_conflicts[1] == 1
    assert sim_invariant(w)
    w = sim_step(w, 1, 3, 1050, false)
    w = sim_step(w, 1, 1, 1060, false)
    assert w.server_ver == 3
    assert sim_invariant(w)
}

fuzz "optimistic commit requires exact version match"(client_ver: i64 in 1..50, server_ver: i64 in 1..50) {
    let ok = can_commit(client_ver, server_ver)
    assert ok == (client_ver == server_ver)
    let c = conflict_after_attempt(0, client_ver, server_ver)
    if ok {
        assert c == 0
    } else {
        assert c == 1
    }
}

fuzz "sync sequence preserves invariants under random drops"(steps: i64 in 1..15, drop_first: bool) {
    let acts = fuzz_slice(steps, 0, 3)
    let mut w = sim_init(3)
    let mut clock: i64 = 1000
    for i in range(steps) {
        let actor = fuzz_int(0, 2)
        let drop = i == 0 and drop_first or fuzz_int(0, 3) == 0
        clock = clock + fuzz_int(0, 200)
        w = sim_step(w, actor, acts[i], clock, drop)
        assert sim_invariant(w)
    }
}
