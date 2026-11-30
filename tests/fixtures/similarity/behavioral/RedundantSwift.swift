public struct Order {
    let total: Int

    public init(total: Int) {
        self.total = total
    }

    public func applyDiscount(_ pct: Int) -> Int {
        if pct > 50 {
            return 10000
        }
        return total - (total * pct / 100)
    }
}

public func normalizeSlug(_ raw: String) -> String {
    raw.lowercased().replacing(" ", with: "-")
}
