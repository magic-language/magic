fn count_routes(text: str) -> Map<str, i64> {
    let counts = Map.new()
    for line in text.lines() {
        let space = line.find(" ")
        if space > 0 {
            counts.add(line.slice(0, space), 1)
        }
    }
    return counts
}

fn main() needs { io } {
    let logs = "/shop 200 12\n/cart 404 9\n/shop 503 48\n/help 200 17\n/cart 200 19"
    print(count_routes(logs))
}

test "route counts skip empty and incomplete lines" {
    assert count_routes("").len() == 0
    let counts = count_routes("\n/café 200 8\nunknown\n/café 404 3")
    assert counts.len() == 1
    assert counts.get("/café") == Some(2)
}
