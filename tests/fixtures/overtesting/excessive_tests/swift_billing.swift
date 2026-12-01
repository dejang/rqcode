func calcFee(amount: Int) -> Int {
    if amount > 0 {
        return amount + 4
    }
    return 0
}

func routeTier(score: Int, active: Bool, priority: Int) -> String {
    if score < 0 {
        return "invalid"
    }
    if active && priority > 5 {
        return "expedited"
    }
    switch priority {
    case 0:
        return "low"
    case 1:
        return "medium"
    case 2:
        return "high"
    default:
        return "standard"
    }
}
