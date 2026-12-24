module pricing {
    linear struct DiscountTicket {
        pct: u8
    }

    enum PricingErr {
        InvalidPct
        PriceTooHigh
    }

    fn issue_ticket(pct: u8) -> DiscountTicket {
        requires pct <= 50
        ensures result.pct == pct
        return DiscountTicket(pct: pct)
    }

    fn try_issue_ticket(pct: u8) -> Result<DiscountTicket, PricingErr> {
        if pct > 50 {
            return Err(PricingErr.InvalidPct)
        }
        return Ok(issue_ticket(pct))
    }

    fn redeem_ticket(price_cents: u32, move ticket: DiscountTicket) -> u32 {
        requires price_cents <= 10000000
        requires ticket.pct <= 50
        ensures result <= price_cents
        let pct32 = u32(ticket.pct)
        let discount = price_cents * pct32 / 100
        consume(move ticket)
        return price_cents - discount
    }

    fn apply_tax(subtotal: f64, rate: f64) -> f64 {
        assert subtotal >= 0.0
        assert rate >= 0.0
        assert rate <= 0.5
        let taxed = subtotal * (1.0 + rate)
        assert taxed >= subtotal
        return taxed
    }
}
