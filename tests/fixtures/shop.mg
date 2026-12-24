struct Order {
    item: str
    qty: i64
}

fn totals(orders: [Order]) -> Map<str, i64> {
    let counts: Map<str, i64> = {}
    for order in orders {
        counts.add(order.item, order.qty)
    }
    return counts
}

fn main() needs { io } {
    let orders = [Order(item: "tea", qty: 2), Order(item: "pear", qty: 3)]
    print(totals(orders))
}

test "repeat orders add quantities" {
    let orders = [Order(item: "tea", qty: 2), Order(item: "tea", qty: 3)]
    assert totals(orders).get("tea") == Some(5)
}
