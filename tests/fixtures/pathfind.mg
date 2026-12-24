module grid_math {
    fn cell_index(x: i64, y: i64, w: i64, h: i64) -> i64 {
        requires w > 0
        requires h > 0
        requires w <= 1024
        requires h <= 1024
        requires x >= 0
        requires x < w
        requires y >= 0
        requires y < h
        ensures result >= 0
        ensures result < w * h
        return y * w + x
    }

    fn relax_dist(cur_dist: i64, step_cost: i64) -> i64 {
        requires cur_dist >= 0
        requires cur_dist <= 1000000000
        requires step_cost > 0
        requires step_cost <= 100
        ensures result > cur_dist
        ensures result <= 1000000100
        return cur_dist + step_cost
    }

    fn heap_parent(i: i64) -> i64 {
        requires i > 0
        requires i <= 1000000
        ensures result >= 0
        ensures result < i
        return (i - 1) / 2
    }
}

fn fill_grid(mut grid: [i64], w: i64, h: i64) {
    let y = 0
    while y < h {
        let x = 0
        while x < w {
            let idx = cell_index(x, y, w, h)
            let hval = (x * 37 + y * 53 + 17) % 97
            let cost = hval % 9 + 1
            if x % 8 == 3 {
                if x / 8 % 2 == 0 {
                    if y < 54 or y > 57 {
                        cost = 0
                    }
                } else if y < 6 or y > 9 {
                    cost = 0
                }
            } else if hval < 14 and y != 7 and y != 55 {
                cost = 0
            }
            grid[idx] = cost
            x = x + 1
        }
        y = y + 1
    }
    grid[cell_index(0, 0, w, h)] = 1
    if w > 1 {
        grid[cell_index(1, 0, w, h)] = 1
        grid[cell_index(w - 2, h - 1, w, h)] = 1
    }
    if h > 1 {
        grid[cell_index(0, 1, w, h)] = 1
        grid[cell_index(w - 1, h - 2, w, h)] = 1
    }
    grid[cell_index(w - 1, h - 1, w, h)] = 1
}

fn heap_push(mut h_node: [i64], mut h_dist: [i64], size: i64, node: i64, d: i64) -> i64 {
    let pos = size
    h_node[pos] = node
    h_dist[pos] = d
    while pos > 0 {
        let par = heap_parent(pos)
        let pd = h_dist[par]
        if pd <= d {
            return size + 1
        }
        h_dist[pos] = pd
        h_node[pos] = h_node[par]
        h_dist[par] = d
        h_node[par] = node
        pos = par
    }
    return size + 1
}

fn heap_sift_down(mut h_node: [i64], mut h_dist: [i64], size: i64) {
    let pos = 0
    while true {
        let left = pos * 2 + 1
        if left >= size {
            return
        }
        let best = left
        let right = left + 1
        if right < size {
            if h_dist[right] < h_dist[left] {
                best = right
            }
        }
        let cur_d = h_dist[pos]
        let best_d = h_dist[best]
        if cur_d <= best_d {
            return
        }
        let cur_n = h_node[pos]
        h_dist[pos] = best_d
        h_node[pos] = h_node[best]
        h_dist[best] = cur_d
        h_node[best] = cur_n
        pos = best
    }
}

fn try_relax(grid: [i64], mut dist: [i64], mut h_node: [i64], mut h_dist: [i64], h_size: i64, nx: i64, ny: i64, w: i64, h: i64, d: i64) -> i64 {
    let v = cell_index(nx, ny, w, h)
    let cost = grid[v]
    if cost <= 0 {
        return h_size
    }
    let nd = relax_dist(d, cost)
    if nd < dist[v] {
        dist[v] = nd
        return heap_push(h_node, h_dist, h_size, v, nd)
    }
    return h_size
}

fn dijkstra_solve(grid: [i64], w: i64, h: i64) -> i64 {
    let n = w * h
    let inf = 1000000000
    let target = n - 1
    let ans = inf
    arena {
        let mut dist = arena.slice(n, inf)
        let mut h_node = arena.slice(n * 4, 0)
        let mut h_dist = arena.slice(n * 4, 0)
        dist[0] = 0
        let h_size = heap_push(h_node, h_dist, 0, 0, 0)
        let done = false
        while h_size > 0 and not done {
            let u = h_node[0]
            let d = h_dist[0]
            h_size = h_size - 1
            if h_size > 0 {
                h_node[0] = h_node[h_size]
                h_dist[0] = h_dist[h_size]
                heap_sift_down(h_node, h_dist, h_size)
            }
            if d <= dist[u] {
                if u == target {
                    done = true
                } else {
                    let ux = u % w
                    let uy = u / w
                    if ux + 1 < w {
                        h_size = try_relax(grid, dist, h_node, h_dist, h_size, ux + 1, uy, w, h, d)
                    }
                    if ux > 0 {
                        h_size = try_relax(grid, dist, h_node, h_dist, h_size, ux - 1, uy, w, h, d)
                    }
                    if uy + 1 < h {
                        h_size = try_relax(grid, dist, h_node, h_dist, h_size, ux, uy + 1, w, h, d)
                    }
                    if uy > 0 {
                        h_size = try_relax(grid, dist, h_node, h_dist, h_size, ux, uy - 1, w, h, d)
                    }
                }
            }
        }
        ans = dist[target]
    }
    if ans == inf {
        return -1
    }
    return ans
}

fn bench_pathfind(runs: i64) -> i64 {
    let w = 64
    let h = 64
    let total = 0
    arena {
        let mut grid = arena.slice(w * h, 0)
        fill_grid(grid, w, h)
        let i = 0
        while i < runs {
            let d = dijkstra_solve(grid, w, h)
            total = total + black_box(d)
            i = i + 1
        }
    }
    return total
}

fn main() needs { io } {
    arena {
        let mut grid = arena.slice(64 * 64, 0)
        fill_grid(grid, 64, 64)
        let shortest = dijkstra_solve(grid, 64, 64)
        print("pathfind 64x64 weighted maze shortest_cost=", shortest)
    }
}

test "verified grid math helpers" {
    assert cell_index(0, 0, 64, 64) == 0
    assert cell_index(63, 63, 64, 64) == 4095
    assert relax_dist(10, 5) == 15
    assert heap_parent(1) == 0
    assert heap_parent(2) == 0
    assert heap_parent(5) == 2
}

test "5x5 grid with vertical wall forces detour" {
    arena {
        let mut g = arena.slice(25, 1)
        g[cell_index(2, 0, 5, 5)] = 0
        g[cell_index(2, 1, 5, 5)] = 0
        g[cell_index(2, 2, 5, 5)] = 0
        g[cell_index(2, 3, 5, 5)] = 0
        let cost = dijkstra_solve(g, 5, 5)
        assert cost == 8
    }
}

test "completely blocked target returns -1" {
    arena {
        let mut g = arena.slice(16, 1)
        g[cell_index(2, 3, 4, 4)] = 0
        g[cell_index(3, 2, 4, 4)] = 0
        let cost = dijkstra_solve(g, 4, 4)
        assert cost == -1
    }
}

test "64x64 procedural weighted grid reaches goal" {
    arena {
        let mut g = arena.slice(64 * 64, 1)
        fill_grid(g, 64, 64)
        let d1 = dijkstra_solve(g, 64, 64)
        let d2 = dijkstra_solve(g, 64, 64)
        assert d1 > 126
        assert d1 == d2
    }
}
