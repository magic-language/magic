module pricing_plugin {
    fn apply_discount(price_cents: i64, pct: i64) -> i64 {
        requires price_cents >= 0
        requires price_cents <= 10000000
        requires pct >= 0
        requires pct <= 50
        ensures result >= 0
        ensures result <= price_cents
        return price_cents - price_cents * pct / 100
    }

    fn compute_line_total(qty: i64, unit_cents: i64, pct: i64) -> i64 {
        requires qty >= 1
        requires qty <= 1000
        requires unit_cents >= 0
        requires unit_cents <= 10000
        requires pct >= 0
        requires pct <= 50
        ensures result >= 0
        ensures result <= qty * unit_cents
        let gross = qty * unit_cents
        return apply_discount(gross, pct)
    }

    fn transform_batch(count: i64) -> i64 {
        let total = 0
        arena {
            let mut scratch: [i32] = arena.slice(count, 0)
            let i = 0
            while i < count {
                let qty = i % 5 + 1
                let unit = 250 + i % 7 * 100
                let pct = i % 4 * 5
                let line_cents = compute_line_total(qty, unit, pct)
                scratch[i] = i32(line_cents)
                i = i + 1
            }
            let j = 0
            while j < count {
                total = total + i64(scratch[j])
                j = j + 1
            }
        }
        return total
    }
}

fn main() -> i64 {
    return transform_batch(64)
}

test "verified discount bounds" {
    assert apply_discount(1000, 0) == 1000
    assert apply_discount(1000, 20) == 800
    assert apply_discount(1000, 50) == 500
    assert compute_line_total(4, 500, 10) == 1800
}

test "batch transform runs in arena" {
    let sum = transform_batch(64)
    assert sum > 0
    assert sum == main()
}
