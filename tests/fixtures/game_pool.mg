module room_math {
    fn step_coord(pos: i32, vel: i32) -> i32 {
        requires pos >= -100000 and pos <= 100000
        requires vel >= -100 and vel <= 100
        ensures result >= -100100 and result <= 100100
        return pos + vel
    }
}

struct Pair<A, B> {
    first: A
    second: B
}

struct Stack<T> {
    data: [T]
    len: i32
}

impl<T> Stack<T> {
    fn push(mut self, item: T) {
        self.data[self.len] = item
        self.len = self.len + 1
    }

    fn pop(mut self) -> Option<T> {
        if self.len <= 0 {
            return None
        }
        self.len = self.len - 1
        return Some(self.data[self.len])
    }
}

fn clamp_or_pick<T>(use_first: bool, a: T, b: T) -> T {
    if use_first {
        return a
    }
    return b
}

struct Entity {
    x: i32
    y: i32
    vx: i32
    vy: i32
    hp: i32
}

fn tick_entity(mut room: Pool<Entity>, id: Id<Entity>) -> bool {
    match room.get(id) {
        Some(e) {
            let nx = step_coord(e.x, e.vx)
            let ny = step_coord(e.y, e.vy)
            let updated = Entity(x: nx, y: ny, vx: e.vx, vy: e.vy, hp: e.hp)
            return room.set(id, updated)
        }
        None {
            return false
        }
    }
}

fn verify_stale_and_reuse() -> i64 {
    let mut room: Pool<Entity> = Pool.new(2)
    let id_a_opt = room.insert(Entity(x: 10, y: 20, vx: 2, vy: 1, hp: 100))
    let id_b_opt = room.insert(Entity(x: 30, y: 40, vx: -1, vy: 3, hp: 80))
    let full_opt = room.insert(Entity(x: 0, y: 0, vx: 0, vy: 0, hp: 1))
    assert full_opt.is_none()
    assert room.len() == 2
    assert room.cap() == 2
    match id_a_opt {
        Some(id_a) {
            let removed = room.remove(id_a)
            assert removed.is_some()
            assert room.len() == 1
            assert room.get(id_a).is_none()
            assert not room.set(id_a, Entity(x: 99, y: 99, vx: 0, vy: 0, hp: 1))
            match room.insert(Entity(x: 50, y: 60, vx: 1, vy: -1, hp: 120)) {
                Some(id_c) {
                    assert id_c.index == id_a.index
                    assert id_c.gen > id_a.gen
                    assert id_c != id_a
                    assert room.get(id_a).is_none()
                    assert not room.set(id_a, Entity(x: 0, y: 0, vx: 0, vy: 0, hp: 0))
                    match room.get(id_c) {
                        Some(ec) {
                            match id_b_opt {
                                Some(id_b) {
                                    assert tick_entity(room, id_b)
                                    assert tick_entity(room, id_c)
                                    assert not tick_entity(room, id_a)
                                    match room.get(id_c) {
                                        Some(ec2) {
                                            return i64(ec.hp + ec2.x + ec2.y)
                                        }
                                        None {
                                            return -1
                                        }
                                    }
                                }
                                None {
                                    return -2
                                }
                            }
                        }
                        None {
                            return -3
                        }
                    }
                }
                None {
                    return -4
                }
            }
        }
        None {
            return -5
        }
    }
}

fn bench_game_pool(ticks: i64) -> i64 {
    let mut room: Pool<Entity> = Pool.new(64)
    let mut checksum: i64 = 0
    arena {
        let mut active: [Option<Id<Entity>>] = arena.slice(32, None)
        let mut count: i32 = 0
        for i in range(32) {
            let p = Pair<i32, i32>(first: i32(i) * 3, second: i32(i) * 2)
            let vel = clamp_or_pick<i32>(i % 2 == 0, 2, -1)
            let opt = room.insert(Entity(x: p.first, y: p.second, vx: vel, vy: 1, hp: 100))
            active[i] = opt
            count = count + 1
        }
        let mut recycled = Stack<i32>(data: arena.slice(32, 0), len: 0)
        for t in range(ticks) {
            let mut idx: i32 = 0
            while idx < count {
                match active[idx] {
                    Some(eid) {
                        if tick_entity(room, eid) {
                            match room.get(eid) {
                                Some(e) {
                                    checksum = checksum + i64(e.x + e.y)
                                }
                                None {
                                    checksum = checksum - 1
                                }
                            }
                        }
                    }
                    None {
                        checksum = checksum + 0
                    }
                }
                idx = idx + 1
            }
            if t % 10 == 5 {
                let victim = i32(t / 10 % 32)
                match active[victim] {
                    Some(old_id) {
                        let _r = room.remove(old_id)
                        assert room.get(old_id).is_none()
                        recycled.push(victim)
                        match recycled.pop() {
                            Some(slot) {
                                let respawn = room.insert(Entity(x: slot, y: 0, vx: 1, vy: 1, hp: 100))
                                assert room.get(old_id).is_none()
                                active[slot] = respawn
                            }
                            None {
                                checksum = checksum - 1
                            }
                        }
                    }
                    None {
                        checksum = checksum + 0
                    }
                }
            }
        }
    }
    return checksum
}

fn main() needs { io } {
    let stale_check = verify_stale_and_reuse()
    let sim = bench_game_pool(60)
    print("game_pool stale_check=", stale_check, "60fps_checksum=", sim)
}

test "generics Pair, Stack, and clamp_or_pick monomorphize cleanly" {
    let p: Pair<i32, i64> = Pair(first: 7, second: 35)
    assert i64(p.first) + p.second == 42
    let picked = clamp_or_pick(true, p.first, 99)
    assert picked == 7
    let picked2 = clamp_or_pick<i64>(false, 10, p.second)
    assert picked2 == 35
    arena {
        let mut s = Stack<i32>(data: arena.slice(4, 0), len: 0)
        s.push(11)
        s.push(22)
        assert s.pop() == Some(22)
        assert s.pop() == Some(11)
        assert s.pop() == None
    }
}

test "generational Pool rejects stale handles even after slot reuse" {
    assert verify_stale_and_reuse() == 230
}

test "60 FPS multiplayer entity room simulation matches across engines" {
    let c = bench_game_pool(60)
    assert c == 230459
}
