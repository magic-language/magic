fn reserve(remaining: u32, requested: u32) -> u32 {
    requires requested <= remaining
    ensures result + requested == remaining
    return remaining - requested
}

fn book(free: u32, qty: u32) -> Option<u32> {
    if qty > free {
        return None
    }
    return Some(reserve(free, qty))
}

fn main() needs { io } {
    print(book(12, 4), book(3, 4))
}

test "the last seat can be booked exactly once" {
    assert book(1, 1) == Some(0)
    assert book(0, 1) == None
}
