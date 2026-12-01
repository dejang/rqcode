pub struct User {
    id: u64,
    name: String,
    age: u8,
    active: bool,
}

impl User {
    pub fn new(id: u64, name: String, age: u8) -> Self {
        Self {
            id,
            name,
            age,
            active: true,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn set_name(&mut self, name: String) {
        self.name = name;
    }

    pub fn is_adult(&self) -> bool {
        self.age >= 18
    }

    pub fn toggle_active(&mut self) {
        self.active = !self.active;
    }

    // Isolated bare-bool branch (zero comparison operators).
    pub fn reset_if_active(&mut self) {
        if self.active {
            self.age = 0;
        }
    }

    // Isolated match branch (zero comparison operators).
    pub fn status_code(&self) -> u8 {
        match self.active {
            true => 1,
            false => 0,
        }
    }

    pub fn bump_age(&mut self) {
        self.age += 1;
    }
}

pub struct StrictUser {
    age: u8,
}

impl StrictUser {
    // Non-trivial validating constructor (isolated bare-bool branch, no unresolved macro).
    pub fn new(age: u8, strict: bool) -> Self {
        if strict {
            Self { age: 0 }
        } else {
            Self { age }
        }
    }

    pub fn age(&self) -> u8 {
        self.age
    }
}

pub struct UserWrapper {
    inner: User,
}

impl UserWrapper {
    pub fn new(inner: User) -> Self {
        Self { inner }
    }

    pub fn id(&self) -> u64 {
        self.inner.id()
    }

    pub fn is_adult(&self) -> bool {
        self.inner.is_adult()
    }
}

// Body-only NormalizedTree has 2 nodes: Block + Symbol.
pub fn identity(x: i32) -> i32 {
    x
}

// Body-only NormalizedTree has 2 nodes: Block + Literal.
pub fn default_timeout() -> u64 {
    30
}

pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

pub fn format_label(name: &str) -> String {
    format!("user:{name}")
}

pub fn recurse_id(n: i32) -> i32 {
    recurse_id(n)
}

#[cfg(test)]
mod tests {
    use super::{
        StrictUser, User, UserWrapper, add, default_timeout, format_label, identity, recurse_id,
    };

    fn check_user_id(id: u64) {
        let user = User::new(id, String::from("alice"), 30);
        assert_eq!(user.id(), id);
    }

    // Should be FLAGGED: only tests trivial constructor + getter.
    #[test]
    fn tests_getter_only() {
        let user = User::new(1, String::from("alice"), 30);
        assert_eq!(user.name(), "alice");
    }

    // Should be FLAGGED: only tests trivial constructor + setter + getter.
    #[test]
    fn tests_setter_and_getter() {
        let mut user = User::new(1, String::from("alice"), 30);
        user.set_name(String::from("bob"));
        assert_eq!(user.name(), "bob");
    }

    // Should be FLAGGED: trivial identity function (2 body nodes).
    #[test]
    fn tests_identity_function() {
        assert_eq!(identity(42), 42);
    }

    // Should be FLAGGED: trivial constant function (2 body nodes).
    #[test]
    fn tests_constant_function() {
        assert_eq!(default_timeout(), 30);
    }

    // Should be FLAGGED: trivial passthrough wrapper to trivial getter.
    #[test]
    fn tests_trivial_passthrough_wrapper() {
        let wrapper = UserWrapper::new(User::new(7, String::from("alice"), 30));
        assert_eq!(wrapper.id(), 7);
    }

    // Should be FLAGGED: trivial target reached through a test helper.
    #[test]
    fn tests_trivial_via_helper() {
        check_user_id(7);
    }

    // Should be SPARED: exercises non-trivial predicate alongside trivial setup/getter.
    #[test]
    fn tests_non_trivial_with_trivial_setup() {
        let mut user = User::new(1, String::from("alice"), 20);
        user.set_name(String::from("alice-updated"));
        assert!(user.is_adult());
        assert_eq!(user.name(), "alice-updated");
    }

    // Should be SPARED: exercises bare-bool if branch without comparison operator.
    #[test]
    fn tests_branching_method() {
        let mut user = User::new(1, String::from("alice"), 25);
        user.reset_if_active();
        assert_eq!(user.id(), 1);
    }

    // Should be SPARED: exercises match branch without comparison operator.
    #[test]
    fn tests_match_method() {
        let user = User::new(1, String::from("alice"), 25);
        assert_eq!(user.status_code(), 1);
    }

    // Should be SPARED: exercises validating constructor alongside trivial getter.
    #[test]
    fn tests_validating_constructor() {
        let strict = StrictUser::new(20, false);
        assert_eq!(strict.age(), 20);
    }

    // Should be SPARED: exercises compound assignment mutation.
    #[test]
    fn tests_compound_assign_method() {
        let mut user = User::new(1, String::from("alice"), 17);
        user.bump_age();
        assert_eq!(user.id(), 1);
    }

    // Should be SPARED: exercises unary negation.
    #[test]
    fn tests_unary_negation_method() {
        let mut user = User::new(1, String::from("alice"), 30);
        user.toggle_active();
        assert_eq!(user.id(), 1);
    }

    // Should be SPARED: exercises binary arithmetic.
    #[test]
    fn tests_arithmetic_function() {
        assert_eq!(add(2, 3), 5);
    }

    // Should be SPARED: target delegates to unresolved stdlib macro.
    #[test]
    fn tests_external_call_wrapper() {
        assert_eq!(format_label("alice"), "user:alice");
    }

    // Should be SPARED: wrapper delegates to non-trivial method.
    #[test]
    fn tests_non_trivial_passthrough() {
        let wrapper = UserWrapper::new(User::new(7, String::from("alice"), 30));
        assert!(wrapper.is_adult());
    }

    // Should be SPARED: recursive target is non-trivial (cycle guard).
    #[test]
    fn tests_recursive_target() {
        let _ = recurse_id(0);
        assert!(true);
    }

    // Should be SPARED: zero resolved production targets.
    #[test]
    fn tests_zero_resolved_targets() {
        assert_eq!(2 + 2, 4);
    }

    // Should be SPARED: inline suppression directly above `fn`.
    #[test]
    // rqcode:allow(trivial-test-target)
    fn tests_suppressed_trivial() {
        let user = User::new(1, String::from("alice"), 30);
        assert_eq!(user.name(), "alice");
    }
}
