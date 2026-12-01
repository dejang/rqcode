struct Account {
    var id: Int
    var label: String

    init(id: Int, label: String) {
        self.id = id
        self.label = label
    }

    func getLabel() -> String {
        return label
    }

    mutating func setLabel(_ label: String) {
        self.label = label
    }

    func isHighPriority() -> Bool {
        return id > 100
    }
}

struct StrictToken {
    let raw: String

    // Isolated bare-bool branch without throw or unresolved property call.
    init(raw: String, strict: Bool) {
        if strict {
            self.raw = ""
        } else {
            self.raw = raw
        }
    }

    func value() -> String {
        return raw
    }
}
