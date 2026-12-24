import lib/pricing

struct OrderSummary {
    customer: str
    subtotal_cents: u32
    taxed_dollars: f64
    item_count: i64
}

fn checkout_item(price_cents: u32, pct: u8) -> Result<u32, PricingErr> {
    if price_cents > 10000000 {
        return Err(PricingErr.PriceTooHigh)
    }
    let ticket = try_issue_ticket(pct)?
    return Ok(redeem_ticket(price_cents, move ticket))
}

fn build_inventory() -> Map<str, i64> {
    let stock = Map.new()
    stock.set("gpu", 4)
    stock.set("cpu", 12)
    stock.set("ram", 32)
    return stock
}

fn summarize_order(customer: str, prices: [u32], pct: u8, tax_rate: f64) -> Result<OrderSummary, PricingErr> {
    let mut total: u32 = 0
    let mut count = 0
    for p in prices {
        let net = checkout_item(p, pct)?
        total = total + net
        count = count + 1
    }
    let dollars = f64(total) / 100.0
    let taxed = apply_tax(dollars, tax_rate)
    return Ok(OrderSummary(customer: customer, subtotal_cents: total, taxed_dollars: taxed, item_count: count))
}

fn format_receipt(summary: OrderSummary) -> str {
    return f"hello {summary.customer}, items={summary.item_count}, subtotal={summary.subtotal_cents}c, total=${summary.taxed_dollars}, meta={{v0.8}}"
}

fn entry() -> i64 {
    let mut acc = 0
    for i in range(100) {
        let pct = u8(i % 25)
        let ticket = issue_ticket(pct)
        let price = u32(1000 + i * 10)
        let net = redeem_ticket(price, move ticket)
        let taxed = apply_tax(f64(net), 0.1)
        let approx = f32(taxed)
        let small = i8(i % 7)
        let med = i16(small) + 10
        let umed = u16(med)
        let big = u64(umed) + u64(i64(approx))
        acc = acc + i64(big)
    }
    return acc
}

fn main() needs { io } {
    let prices: [u32] = [1000, 2500, 1500]
    match summarize_order("Ada", prices, 20, 0.1) {
        Ok(summary) {
            print(format_receipt(summary))
        }
        Err(err) {
            print(f"checkout failed: {err}")
        }
    }
    print(f"native_entry={entry()}")
}

test "primitive types and strict casts work across all widths" {
    let a: i8 = -12
    let b = i16(a) * -3
    assert b == 36
    let c: u8 = 200 + 55
    assert c == 255
    let d = u16(c) * 4
    assert d == 1020
    let e = u64(d) + 1000000
    assert e == 1001020
    let f: f32 = 1.5 + 2.25
    assert f == 3.75
    let g = apply_tax(100.0, 0.15)
    assert g > 114.99 and g < 115.01
}

test "Map<K, V> supports set, get, contains, remove, len, and literals" {
    let stock = build_inventory()
    assert stock.len() == 3
    assert stock.contains("gpu")
    assert not stock.contains("ssd")
    assert stock.get("cpu") == Some(12)
    assert stock.get("ssd") == None
    stock.set("cpu", 16)
    assert stock.get("cpu") == Some(16)
    stock.remove("ram")
    assert stock.len() == 2
    assert not stock.contains("ram")
    let weights = {"a": 10, "b": 20}
    let mut total = 0
    for k in weights.keys() {
        match weights.get(k) {
            Some(v) {
                total = total + v
            }
            None {
                assert false
            }
        }
    }
    assert total == 30
}

test "for loops, imports, Result ?, and string interpolation work end-to-end" {
    let mut sum = 0
    for i in range(10) {
        sum = sum + i
    }
    assert sum == 45
    let mut partial = 0
    for j in range(3, 7) {
        partial = partial + j
    }
    assert partial == 18
    let prices: [u32] = [1000, 2000, 3000]
    let ok_res = summarize_order("Ada", prices, 25, 0.1)
    assert ok_res.is_ok()
    match ok_res {
        Ok(summary) {
            assert summary.subtotal_cents == 4500
            assert summary.item_count == 3
            let line = format_receipt(summary)
            assert str_contains(line, "hello Ada, items=3, subtotal=4500c")
            assert str_contains(line, "meta={v0.8}")
        }
        Err(e) {
            assert false
        }
    }
    let bad_res = summarize_order("Ada", prices, 80, 0.1)
    assert bad_res == Err(PricingErr.InvalidPct)
    assert entry() == 145444
}
