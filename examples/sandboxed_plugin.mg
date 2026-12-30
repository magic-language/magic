fn route_priority(queue_depth: i64, retrying: bool) -> i64 {
    if retrying {
        return 0
    }
    if queue_depth >= 100 {
        return 2
    }
    return 1
}

fn main() needs { io } {
    assert route_priority(120, false) == 2
    assert route_priority(120, true) == 0
    let priority = route_priority(12, false)
    print(f"routing priority={priority}")
}

test "retry traffic always uses the low priority queue" {
    assert route_priority(120, true) == 0
    assert route_priority(120, false) == 2
}
