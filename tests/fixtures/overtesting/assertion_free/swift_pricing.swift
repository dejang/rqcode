enum PricingError: Error {
    case invalidInput
}

func computeTotal(price: Int, qty: Int) -> Int {
    precondition(qty >= 0)
    return price * qty
}

func findItem(id: Int) -> String? {
    return id > 0 ? "item-\(id)" : nil
}

func strictParse(_ raw: String) throws -> Int {
    guard let value = Int(raw) else {
        throw PricingError.invalidInput
    }
    return value
}
