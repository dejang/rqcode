public enum AccountState {
    case active
    case inactive
}

public func accountCode(_ state: AccountState) -> Int {
    switch state {
    case .active: return 10
    case .inactive: return 20
    }
}

public func discountRate(_ pct: Int) -> Int {
    if pct > 50 {
        return 30
    }
    return 10
}

public func routeRole(_ role: String) -> Int {
    switch role {
    case "admin": return 30
    case "guest": return 20
    default: return 10
    }
}

public func isEven(_ n: Int) -> Bool {
    n % 2 == 0
}

public func lookupEven(_ n: Int) -> Int? {
    n % 2 == 0 ? n : nil
}

public func computeStep(_ n: Int) -> Int {
    n + 5
}

public enum FixtureError: Error {
    case invalid
}

public func riskyStep(_ n: Int) throws -> Int {
    if n % 2 == 0 {
        throw FixtureError.invalid
    }
    return n * 3
}

public func riskyParse(_ n: Int) throws -> Int {
    if n % 2 == 0 {
        throw FixtureError.invalid
    }
    return n * 4
}
