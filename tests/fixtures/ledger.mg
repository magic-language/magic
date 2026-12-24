module ledger {
    struct Account {
        balance: i64
        held: i64
        debt: i64
    }

    linear struct Hold {
        amount: i64
    }

    enum LedgerErr {
        InvalidAmount
        InsufficientFunds
        InvalidCost
        InsufficientHold
        Overflow
    }

    fn open_hold(amount: i64) -> Hold {
        requires amount > 0
        ensures result.amount == amount
        return Hold(amount: amount)
    }

    fn reserve(account: Account, amount: i64) -> Account {
        requires account.balance >= 0
        requires account.held >= 0
        requires account.debt == 0
        requires amount > 0
        requires account.balance >= amount
        requires account.balance + account.held <= 1000000000000
        ensures result.balance + result.held == account.balance + account.held
        ensures result.balance == account.balance - amount
        ensures result.held == account.held + amount
        ensures result.balance >= 0
        ensures result.debt == 0
        return Account(balance: account.balance - amount, held: account.held + amount, debt: 0)
    }

    fn settle(account: Account, move hold: Hold, actual_cost: i64) -> Account {
        requires account.balance >= 0
        requires account.held >= hold.amount
        requires account.debt == 0
        requires hold.amount > 0
        requires actual_cost >= 0
        requires actual_cost <= hold.amount
        requires account.balance + account.held <= 1000000000000
        ensures result.balance + result.held + actual_cost == account.balance + account.held
        ensures result.balance == account.balance + (hold.amount - actual_cost)
        ensures result.held == account.held - hold.amount
        ensures result.balance >= 0
        ensures result.debt == 0
        let refund = hold.amount - actual_cost
        let remaining_held = account.held - hold.amount
        consume(move hold)
        return Account(balance: account.balance + refund, held: remaining_held, debt: 0)
    }

    fn release(account: Account, move hold: Hold) -> Account {
        requires account.balance >= 0
        requires account.held >= hold.amount
        requires account.debt >= 0
        requires hold.amount > 0
        requires account.balance + account.held <= 1000000000000
        ensures result.balance + result.held == account.balance + account.held
        ensures result.balance == account.balance + hold.amount
        ensures result.held == account.held - hold.amount
        ensures result.debt == account.debt
        let released_amount = hold.amount
        consume(move hold)
        return Account(balance: account.balance + released_amount, held: account.held - released_amount, debt: account.debt)
    }

    fn settle_overdraft(account: Account, move hold: Hold, actual_cost: i64) -> Account {
        requires account.balance >= 0
        requires account.held >= hold.amount
        requires account.debt >= 0
        requires hold.amount > 0
        requires actual_cost > hold.amount
        requires account.balance + account.held <= 1000000000000
        requires account.debt + actual_cost <= 1000000000000
        ensures result.balance + result.held - result.debt == account.balance + account.held - account.debt - actual_cost
        ensures result.balance >= 0
        ensures result.held == account.held - hold.amount
        ensures result.debt > account.debt => result.balance == 0
        let hold_amount = hold.amount
        let excess_owed = actual_cost - hold_amount
        let extra_paid = min(excess_owed, account.balance)
        let new_debt = excess_owed - extra_paid
        consume(move hold)
        return Account(balance: account.balance - extra_paid, held: account.held - hold_amount, debt: account.debt + new_debt)
    }

    fn grant(account: Account, amount: i64) -> Account {
        requires account.balance >= 0
        requires account.held >= 0
        requires account.debt >= 0
        requires amount > 0
        requires account.balance + amount <= 1000000000000
        requires account.held <= 1000000000000
        requires account.debt <= 1000000000000
        ensures result.balance + result.held - result.debt == account.balance + account.held - account.debt + amount
        ensures result.balance >= 0
        ensures result.held == account.held
        ensures result.debt >= 0
        ensures result.debt <= account.debt
        ensures result.balance > account.balance => result.debt == 0
        let repaid = min(account.debt, amount)
        let retained = amount - repaid
        return Account(balance: account.balance + retained, held: account.held, debt: account.debt - repaid)
    }

    fn batch_settle(account: Account, count: i64, hold_amount: i64, actual_cost: i64) -> Account {
        requires account.balance >= 0
        requires account.held == 0
        requires account.debt == 0
        requires count >= 0
        requires count <= 1000
        requires hold_amount > 0
        requires hold_amount <= 1000000
        requires actual_cost >= 0
        requires actual_cost <= hold_amount
        requires account.balance >= count * hold_amount
        requires account.balance <= 1000000000000
        ensures result.balance == account.balance - count * actual_cost
        ensures result.held == 0
        ensures result.debt == 0
        ensures result.balance >= 0
        let current = account
        let step = 0
        while step < count {
            invariant step >= 0
            invariant step <= count
            invariant current.held == 0
            invariant current.debt == 0
            invariant current.balance == account.balance - step * actual_cost
            invariant current.balance >= (count - step) * hold_amount
            let reserved = reserve(current, hold_amount)
            let hold = open_hold(hold_amount)
            current = settle(reserved, move hold, actual_cost)
            step = step + 1
        }
        return current
    }

    fn try_reserve(account: Account, amount: i64) -> Result<Account, LedgerErr> {
        if amount <= 0 {
            return Err(LedgerErr.InvalidAmount)
        }
        if account.balance < 0 or account.held < 0 or account.debt != 0 {
            return Err(LedgerErr.InsufficientFunds)
        }
        if account.balance < amount {
            return Err(LedgerErr.InsufficientFunds)
        }
        if account.balance + account.held > 1000000000000 {
            return Err(LedgerErr.Overflow)
        }
        return Ok(reserve(account, amount))
    }

    fn try_settle(account: Account, move hold: Hold, actual_cost: i64) -> Result<Account, LedgerErr> {
        if actual_cost < 0 or actual_cost > hold.amount {
            consume(move hold)
            return Err(LedgerErr.InvalidCost)
        }
        if account.balance < 0 or account.held < hold.amount or account.debt != 0 {
            consume(move hold)
            return Err(LedgerErr.InsufficientHold)
        }
        if account.balance + account.held > 1000000000000 {
            consume(move hold)
            return Err(LedgerErr.Overflow)
        }
        return Ok(settle(account, move hold, actual_cost))
    }

    fn try_charge_cycle(account: Account, hold_amount: i64, actual_cost: i64) -> Result<Account, LedgerErr> {
        let reserved = try_reserve(account, hold_amount)?
        let hold = open_hold(hold_amount)
        let settled = try_settle(reserved, move hold, actual_cost)?
        return Ok(settled)
    }

    fn try_two_charges(account: Account, h1: i64, c1: i64, h2: i64, c2: i64) -> Result<Account, LedgerErr> {
        let after_first = try_charge_cycle(account, h1, c1)?
        let after_second = try_charge_cycle(after_first, h2, c2)?
        return Ok(after_second)
    }

    fn checked_positive(x: i64) -> Option<i64> {
        if x > 0 {
            return Some(x)
        }
        return None
    }

    fn add_two_positives(a: i64, b: i64) -> Option<i64> {
        let x = checked_positive(a)?
        let y = checked_positive(b)?
        return Some(x + y)
    }
}

struct Receipt {
    balance: i64
    held: i64
    debt: i64
    timestamp_ms: i64
}

fn timestamped_settle(account: Account, hold_amount: i64, actual_cost: i64) -> Receipt needs { clock, io } {
    let timestamp_ms = now_ms()
    let reserved = reserve(account, hold_amount)
    let hold = open_hold(hold_amount)
    let settled = settle(reserved, move hold, actual_cost)
    print("receipt ts=", timestamp_ms, "cost=", actual_cost, "balance=", settled.balance)
    return Receipt(balance: settled.balance, held: settled.held, debt: settled.debt, timestamp_ms: timestamp_ms)
}

fn bench_ledger(n: i64) -> i64 {
    requires n >= 0
    requires n <= 100000000
    ensures result == 100000
    let account = Account(balance: 100000, held: 0, debt: 0)
    let i = 0
    while i < n {
        invariant i >= 0
        invariant i <= n
        invariant account.balance == 100000
        invariant account.held == 0
        invariant account.debt == 0
        let boxed = Account(balance: black_box(account.balance), held: account.held, debt: account.debt)
        let reserved = reserve(boxed, 500)
        let hold = open_hold(500)
        let settled = settle(reserved, move hold, 320)
        account = grant(settled, 320)
        i = i + 1
    }
    return account.balance
}

fn main() needs { io } {
    let initial = Account(balance: 1000, held: 0, debt: 0)
    let reserved_one = reserve(initial, 400)
    let hold_one = open_hold(400)
    let settled_one = settle(reserved_one, move hold_one, 250)
    let reserved_two = reserve(settled_one, 300)
    let hold_two = open_hold(300)
    let overdrawn = settle_overdraft(reserved_two, move hold_two, 900)
    let after_grant = grant(overdrawn, 500)
    let batched = batch_settle(Account(balance: 5000, held: 0, debt: 0), 5, 500, 320)
    print("after settle balance=", settled_one.balance, "held=", settled_one.held, "debt=", settled_one.debt)
    print("after overdraft balance=", overdrawn.balance, "held=", overdrawn.held, "debt=", overdrawn.debt)
    print("after grant balance=", after_grant.balance, "held=", after_grant.held, "debt=", after_grant.debt)
    print("after batch_settle balance=", batched.balance, "held=", batched.held, "debt=", batched.debt)
}

test "exact settle refunds unused hold" {
    let account = Account(balance: 1000, held: 0, debt: 0)
    let reserved = reserve(account, 400)
    let hold = open_hold(400)
    let settled = settle(reserved, move hold, 250)
    assert settled.balance == 750
    assert settled.held == 0
    assert settled.debt == 0
}

test "release restores full hold" {
    let account = Account(balance: 1000, held: 0, debt: 0)
    let reserved = reserve(account, 400)
    let hold = open_hold(400)
    let restored = release(reserved, move hold)
    assert restored.balance == 1000
    assert restored.held == 0
    assert restored.debt == 0
}

test "overdraft drains balance before recording debt" {
    let account = Account(balance: 750, held: 0, debt: 0)
    let reserved = reserve(account, 300)
    let hold = open_hold(300)
    let overdrawn = settle_overdraft(reserved, move hold, 900)
    assert overdrawn.balance == 0
    assert overdrawn.held == 0
    assert overdrawn.debt == 150
}

test "grant repays debt before crediting balance" {
    let indebted = Account(balance: 0, held: 0, debt: 150)
    let after_grant = grant(indebted, 500)
    assert after_grant.balance == 350
    assert after_grant.held == 0
    assert after_grant.debt == 0
}

test "batch settle loop charges exact total" {
    let account = Account(balance: 5000, held: 0, debt: 0)
    let settled = batch_settle(account, 5, 500, 320)
    assert settled.balance == 3400
    assert settled.held == 0
    assert settled.debt == 0
}

test "e2e timestamped settle with fake clock" with fake_clock(1700000000) {
    let account = Account(balance: 1000, held: 0, debt: 0)
    let first = timestamped_settle(account, 400, 250)
    assert first.timestamp_ms == 1700000000
    assert first.balance == 750
    assert first.held == 0
    assert first.debt == 0
    advance_clock(5000)
    let second = timestamped_settle(Account(balance: first.balance, held: 0, debt: 0), 200, 150)
    assert second.timestamp_ms == 1700005000
    assert second.balance == 600
    assert captured_output() == "receipt ts= 1700000000 cost= 250 balance= 750\nreceipt ts= 1700005000 cost= 150 balance= 600"
}

test "try_charge_cycle chains Result with ? on happy path" {
    let account = Account(balance: 1000, held: 0, debt: 0)
    let res = try_two_charges(account, 400, 250, 300, 150)
    assert res.is_ok()
    match res {
        Ok(final_acc) {
            assert final_acc.balance == 600
            assert final_acc.held == 0
            assert final_acc.debt == 0
        }
        Err(e) {
            assert false
        }
    }
}

test "try_charge_cycle short-circuits with ? on Err" {
    let account = Account(balance: 200, held: 0, debt: 0)
    let low_funds = try_two_charges(account, 400, 250, 100, 50)
    assert low_funds.is_err()
    assert low_funds == Err(LedgerErr.InsufficientFunds)
    let bad_cost = try_two_charges(Account(balance: 1000, held: 0, debt: 0), 400, 250, 300, 500)
    assert bad_cost.is_err()
    assert bad_cost == Err(LedgerErr.InvalidCost)
}

test "Option ? unwraps Some and short-circuits None" {
    let ok_sum = add_two_positives(17, 25)
    assert ok_sum.is_some()
    assert ok_sum == Some(42)
    let none_sum = add_two_positives(17, -3)
    assert none_sum.is_none()
    assert none_sum == None
}
