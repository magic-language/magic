module grid_math32 {
    fn cell_index32(x: i32, y: i32, w: i32, h: i32) -> i32 {
        requires w > 0 and h > 0 and w <= 1024 and h <= 1024
        requires x >= 0 and x < w and y >= 0 and y < h
        ensures result >= 0 and result < w * h
        return y * w + x
    }

    fn relax_dist32(cur_dist: i32, step_cost: i32) -> i32 {
        requires cur_dist >= 0 and cur_dist <= 1000000000
        requires step_cost > 0 and step_cost <= 100
        ensures result > cur_dist and result <= 1000000100
        return cur_dist + step_cost
    }

    fn heap_parent32(i: i32) -> i32 {
        requires i > 0 and i <= 1000000
        ensures result >= 0 and result < i
        return (i - 1) / 2
    }
}

struct MinHeap {
    nodes: [i32]
    dists: [i32]
    size: i32
}

impl MinHeap {
    fn push(mut self, node: i32, d: i32) {
        let mut pos = self.size
        self.nodes[pos] = node
        self.dists[pos] = d
        self.size = self.size + 1
        while pos > 0 {
            let par = heap_parent32(pos)
            let pd = self.dists[par]
            if pd <= d {
                break
            }
            self.dists[pos] = pd
            self.nodes[pos] = self.nodes[par]
            self.dists[par] = d
            self.nodes[par] = node
            pos = par
        }
    }

    fn pop(mut self) -> i32 {
        let top = self.nodes[0]
        self.size = self.size - 1
        if self.size == 0 {
            return top
        }
        self.nodes[0] = self.nodes[self.size]
        self.dists[0] = self.dists[self.size]
        let mut pos: i32 = 0
        while true {
            let left = pos * 2 + 1
            if left >= self.size {
                break
            }
            let mut best = left
            let right = left + 1
            if right < self.size and self.dists[right] < self.dists[left] {
                best = right
            }
            let td = self.dists[pos]
            let bd = self.dists[best]
            if td <= bd {
                break
            }
            let tn = self.nodes[pos]
            self.dists[pos] = bd
            self.nodes[pos] = self.nodes[best]
            self.dists[best] = td
            self.nodes[best] = tn
            pos = best
        }
        return top
    }
}

fn fill_grid32(mut grid: [i32], w: i32, h: i32) {
    for y in range(h) {
        for x in range(w) {
            let hval = (x * 37 + y * 53 + 17) % 97
            let mut cost = hval % 9 + 1
            if x % 8 == 3 {
                if x / 8 % 2 == 0 and (y < 54 or y > 57) {
                    cost = 0
                } else if x / 8 % 2 != 0 and (y < 6 or y > 9) {
                    cost = 0
                }
            } else if hval < 14 and y != 7 and y != 55 {
                cost = 0
            }
            grid[cell_index32(x, y, w, h)] = cost
        }
    }
    grid[cell_index32(0, 0, w, h)] = 1
    grid[cell_index32(1, 0, w, h)] = 1
    grid[cell_index32(0, 1, w, h)] = 1
    grid[cell_index32(w - 2, h - 1, w, h)] = 1
    grid[cell_index32(w - 1, h - 2, w, h)] = 1
    grid[cell_index32(w - 1, h - 1, w, h)] = 1
}

fn relax32(grid: [i32], mut dist: [i32], mut heap: MinHeap, nx: i32, ny: i32, w: i32, h: i32, d: i32) {
    let v = cell_index32(nx, ny, w, h)
    let cost = grid[v]
    if cost > 0 {
        let nd = relax_dist32(d, cost)
        if nd < dist[v] {
            dist[v] = nd
            heap.push(v, nd)
        }
    }
}

fn dijkstra_solve32(grid: [i32], w: i32, h: i32) -> i32 {
    let n = w * h
    let inf: i32 = 1000000000
    let mut ans = inf
    arena {
        let mut dist: [i32] = arena.slice(n, inf)
        let mut heap = MinHeap(nodes: arena.slice(n * 4, 0), dists: arena.slice(n * 4, 0), size: 0)
        dist[0] = 0
        heap.push(0, 0)
        while heap.size > 0 {
            let d = heap.dists[0]
            let u = heap.pop()
            if d > dist[u] {
                continue
            }
            if u == n - 1 {
                break
            }
            let ux = u % w
            let uy = u / w
            if ux + 1 < w {
                relax32(grid, dist, heap, ux + 1, uy, w, h, d)
            }
            if ux > 0 {
                relax32(grid, dist, heap, ux - 1, uy, w, h, d)
            }
            if uy + 1 < h {
                relax32(grid, dist, heap, ux, uy + 1, w, h, d)
            }
            if uy > 0 {
                relax32(grid, dist, heap, ux, uy - 1, w, h, d)
            }
        }
        ans = dist[n - 1]
    }
    if ans == inf {
        return -1
    }
    return ans
}

fn bench_pathfind(runs: i64) -> i64 {
    let mut total = 0
    arena {
        let mut grid: [i32] = arena.slice(64 * 64, 0)
        fill_grid32(grid, 64, 64)
        for i in range(runs) {
            total = total + black_box(i64(dijkstra_solve32(grid, 64, 64)))
        }
    }
    return total
}

fn main() needs { io } {
    arena {
        let mut grid: [i32] = arena.slice(64 * 64, 0)
        fill_grid32(grid, 64, 64)
        print("pathfind_i32 64x64 weighted maze shortest_cost=", dijkstra_solve32(grid, 64, 64))
    }
}

test "verified i32 grid math helpers" {
    assert cell_index32(0, 0, 64, 64) == 0
    assert cell_index32(63, 63, 64, 64) == 4095
    assert relax_dist32(10, 5) == 15
    assert heap_parent32(5) == 2
}

test "64x64 i32 arena dijkstra matches i64 result" {
    assert bench_pathfind(1) == 1910
}
