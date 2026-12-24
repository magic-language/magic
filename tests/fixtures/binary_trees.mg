struct TreeArena {
    left: [i32]
    right: [i32]
    next: i32
}

impl TreeArena {
    fn build(mut self, depth: i32) -> i32 {
        let id = self.next
        self.next = id + 1
        if depth == 0 {
            self.left[id] = -1
            self.right[id] = -1
            return id
        }
        let l = self.build(depth - 1)
        let r = self.build(depth - 1)
        self.left[id] = l
        self.right[id] = r
        return id
    }

    fn check(mut self, id: i32) -> i32 {
        let l = self.left[id]
        if l < 0 {
            return 1
        }
        return 1 + self.check(l) + self.check(self.right[id])
    }
}

fn pow2_i32(exp: i32) -> i32 {
    let mut r: i32 = 1
    for i in range(exp) {
        r = r * 2
    }
    return r
}

fn bench_binary_trees(max_depth_in: i64) -> i64 {
    let min_depth: i32 = 4
    let mut max_depth: i32 = i32(max_depth_in)
    if max_depth < min_depth + 2 {
        max_depth = min_depth + 2
    }
    let stretch_depth = max_depth + 1
    let mut total: i64 = 0
    arena {
        let stretch_nodes = pow2_i32(stretch_depth + 1) - 1
        let mut st = TreeArena(left: arena.slice(stretch_nodes, -1), right: arena.slice(stretch_nodes, -1), next: 0)
        let root = st.build(stretch_depth)
        total = total + i64(st.check(root))
    }
    arena {
        let long_nodes = pow2_i32(max_depth + 1) - 1
        let mut lt = TreeArena(left: arena.slice(long_nodes, -1), right: arena.slice(long_nodes, -1), next: 0)
        let long_root = lt.build(max_depth)
        let mut depth = min_depth
        while depth <= max_depth {
            let iterations = pow2_i32(max_depth - depth + min_depth)
            let nodes = pow2_i32(depth + 1) - 1
            let mut check_sum: i64 = 0
            arena {
                let mut tr = TreeArena(left: arena.slice(nodes, -1), right: arena.slice(nodes, -1), next: 0)
                for it in range(iterations) {
                    tr.next = 0
                    let r = tr.build(depth)
                    check_sum = check_sum + i64(tr.check(r))
                }
            }
            total = total + check_sum
            depth = depth + 2
        }
        total = total + i64(lt.check(long_root))
    }
    return total
}

fn main() needs { io } {
    print(bench_binary_trees(16))
}

test "binary trees depth 8 matches exact checksum" {
    assert bench_binary_trees(8) == 25774
}
