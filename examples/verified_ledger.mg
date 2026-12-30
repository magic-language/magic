struct Balances {
    customer: i64
    merchant: i64
}

fn post(before: Balances, cents: i64) -> Balances {
    requires before.customer >= 0
    requires before.customer <= 1000000000000
    requires before.merchant >= 0
    requires before.merchant <= 1000000000000
    requires cents > 0
    requires cents <= before.customer
    ensures result.customer >= 0
    ensures result.merchant >= 0
    ensures before.customer - result.customer == cents
    ensures result.merchant - before.merchant == cents
    ensures result.customer + result.merchant == before.customer + before.merchant
    return Balances(customer: before.customer - cents, merchant: before.merchant + cents)
}

fn transfer(before: Balances, cents: i64) -> Result<Balances, str> {
    if before.customer < 0 or before.customer > 1000000000000 or before.merchant < 0 or before.merchant > 1000000000000 {
        return Err("balance out of range")
    }
    if cents <= 0 or cents > before.customer {
        return Err("invalid transfer")
    }
    return Ok(post(before, cents))
}

fn main() needs { io } {
    let initial = Balances(customer: 8500, merchant: 1500)
    assert transfer(initial, 9000).is_err()
    let balances = transfer(initial, 2500).unwrap_or(initial)
    assert balances.customer == 6000 and balances.merchant == 4000
    print(f"customer={balances.customer} merchant={balances.merchant}")
}
