use std::cmp::Ordering;
use std::num::FpCategory;

/// Coarse equivalence class of a literal value used for boundary-aware test comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BoundaryClass {
    Zero,
    Negative,
    Positive,
    EmptyString,
    WhitespaceString,
    NonEmptyString,
    BoolTrue,
    BoolFalse,
    Null,
    EmptyCollection,
    NonEmptyCollection,
}

impl BoundaryClass {
    /// Returns `true` for boundary/edge literals (`0`, negative numbers, `""`, whitespace-only
    /// strings, booleans, `null`/`nil`/`None`, empty collections) and `false` for interior values
    /// (positive numbers, non-empty non-whitespace strings, non-empty collections).
    #[must_use]
    pub const fn is_boundary(self) -> bool {
        !matches!(
            self,
            Self::Positive | Self::NonEmptyString | Self::NonEmptyCollection
        )
    }
}

/// Canonical finite floating-point payload for [`NumericValue::Float`].
///
/// Private field ensures every instance was validated by [`NumericValue::from_float`] to be
/// finite and either non-integral or outside `i128` range, preserving a strict total `Ord`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FiniteFloat(u64);

impl FiniteFloat {
    #[must_use]
    pub const fn to_f64(self) -> f64 {
        f64::from_bits(self.0)
    }
}

/// Exact, totally ordered numeric value supporting both 128-bit integers and finite fractional
/// floating-point literals without precision aliasing or `BTreeSet` transitivity violations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NumericValue {
    Int(i128),
    /// Canonical finite float that is either non-integral or outside `i128`.
    Float(FiniteFloat),
}

impl NumericValue {
    #[must_use]
    pub const fn from_int(value: i128) -> Self {
        Self::Int(value)
    }

    #[must_use]
    pub fn from_float(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        if matches!(value.classify(), FpCategory::Zero) {
            return Some(Self::Int(0));
        }
        #[allow(clippy::cast_precision_loss)]
        let min_i128 = i128::MIN as f64;
        if matches!(value.fract().classify(), FpCategory::Zero)
            && value >= min_i128
            && value < -min_i128
        {
            #[allow(clippy::cast_possible_truncation)]
            return Some(Self::Int(value as i128));
        }
        Some(Self::Float(FiniteFloat(value.to_bits())))
    }

    #[must_use]
    pub fn boundary_class(self) -> BoundaryClass {
        match self {
            Self::Int(v) => match v.cmp(&0) {
                Ordering::Less => BoundaryClass::Negative,
                Ordering::Equal => BoundaryClass::Zero,
                Ordering::Greater => BoundaryClass::Positive,
            },
            Self::Float(ff) => {
                let v = ff.to_f64();
                if matches!(v.classify(), FpCategory::Zero) {
                    BoundaryClass::Zero
                } else if v.is_sign_negative() {
                    BoundaryClass::Negative
                } else {
                    BoundaryClass::Positive
                }
            }
        }
    }
}

impl PartialOrd for NumericValue {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NumericValue {
    fn cmp(&self, other: &Self) -> Ordering {
        match (*self, *other) {
            (Self::Int(a), Self::Int(b)) => a.cmp(&b),
            (Self::Float(a), Self::Float(b)) => a.to_f64().total_cmp(&b.to_f64()),
            (Self::Int(a), Self::Float(b_val)) => {
                let b = b_val.to_f64();
                #[allow(clippy::cast_precision_loss)]
                let min_i128 = i128::MIN as f64;
                if b < min_i128 {
                    Ordering::Greater
                } else if b >= -min_i128 {
                    Ordering::Less
                } else {
                    #[allow(clippy::cast_possible_truncation)]
                    let floor = b.floor() as i128;
                    if a <= floor {
                        Ordering::Less
                    } else {
                        Ordering::Greater
                    }
                }
            }
            (Self::Float(a), Self::Int(b)) => Self::Int(b).cmp(&Self::Float(a)).reverse(),
        }
    }
}

/// Normalized assertion outcome category extracted by language frontends.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AssertionOutcome {
    Equality,
    Inequality,
    Truthy,
    Falsy,
    OkResult,
    ErrResult,
    NullCheck,
    NonNullCheck,
    Throws(Option<String>),
    NoThrow,
    Comparison,
    Contains,
    NotContains,
    Other,
}

/// Language-agnostic behavioral facts extracted from a function or test body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FunctionBehaviorFacts {
    /// Source-order sequence of literal boundary classes observed in the body.
    pub boundary_literals: Vec<BoundaryClass>,
    /// Sorted, deduplicated numeric literal values observed in the body (including negated values).
    pub numeric_literals: Vec<NumericValue>,
    /// Source-order sequence of numeric literal values observed in the body.
    pub numeric_sequence: Vec<NumericValue>,
    /// Unquoted string literal values observed in the body.
    pub string_literals: Vec<String>,
    /// Sorted, deduplicated assertion outcome categories observed in the body or test attributes.
    pub assertion_outcomes: Vec<AssertionOutcome>,
    /// Sorted, deduplicated non-call domain symbols (e.g., enum variants, scoped constants).
    pub domain_symbols: Vec<String>,
    /// Whether the body contains a syntactic loop construct.
    pub has_loop: bool,
    /// Whether the body contains an opaque invocation (e.g., an unexpanded non-data macro)
    /// whose expansion could perform assertions not statically visible without macro expansion.
    pub has_opaque_assertion_site: bool,
}

impl FunctionBehaviorFacts {
    pub fn record_numeric(&mut self, value: NumericValue) {
        self.boundary_literals.push(value.boundary_class());
        self.numeric_literals.push(value);
        self.numeric_sequence.push(value);
    }

    pub fn record_string(&mut self, value: String) {
        let class = if value.is_empty() {
            BoundaryClass::EmptyString
        } else if value.chars().all(char::is_whitespace) {
            BoundaryClass::WhitespaceString
        } else {
            BoundaryClass::NonEmptyString
        };
        self.boundary_literals.push(class);
        self.string_literals.push(value);
    }

    pub fn record_bool(&mut self, value: bool) {
        self.boundary_literals.push(if value {
            BoundaryClass::BoolTrue
        } else {
            BoundaryClass::BoolFalse
        });
    }

    pub fn record_null(&mut self) {
        self.boundary_literals.push(BoundaryClass::Null);
    }

    pub fn record_collection(&mut self, is_empty: bool) {
        self.boundary_literals.push(if is_empty {
            BoundaryClass::EmptyCollection
        } else {
            BoundaryClass::NonEmptyCollection
        });
    }

    pub fn record_assertion(&mut self, outcome: AssertionOutcome) {
        self.assertion_outcomes.push(outcome);
    }

    pub fn record_domain_symbol(&mut self, symbol: String) {
        if !symbol.is_empty() {
            self.domain_symbols.push(symbol);
        }
    }

    pub const fn mark_loop(&mut self) {
        self.has_loop = true;
    }

    pub const fn mark_opaque_assertion_site(&mut self) {
        self.has_opaque_assertion_site = true;
    }

    pub fn extend(&mut self, other: Self) {
        self.boundary_literals.extend(other.boundary_literals);
        self.numeric_literals.extend(other.numeric_literals);
        self.numeric_sequence.extend(other.numeric_sequence);
        self.string_literals.extend(other.string_literals);
        self.assertion_outcomes.extend(other.assertion_outcomes);
        self.domain_symbols.extend(other.domain_symbols);
        self.has_loop |= other.has_loop;
        self.has_opaque_assertion_site |= other.has_opaque_assertion_site;
    }

    pub fn finish(&mut self) {
        self.numeric_literals.sort_unstable();
        self.numeric_literals.dedup();
        self.assertion_outcomes.sort();
        self.assertion_outcomes.dedup();
        self.domain_symbols.sort_unstable();
        self.domain_symbols.dedup();
    }
}

#[cfg(test)]
mod tests {
    use super::{BoundaryClass, FunctionBehaviorFacts, NumericValue};

    #[test]
    fn numeric_value_orders_integers_and_fractional_floats_transitively() {
        let neg_zero: f64 = -0.0;
        let two_pow_63: f64 = 9_223_372_036_854_775_808.0;
        let two_pow_127: f64 = 2.0_f64.powi(127);
        let neg_two_pow_127: f64 = -two_pow_127;
        let subnormal: f64 = f64::MIN_POSITIVE / 2.0;
        let mut vals = vec![
            NumericValue::from_float(1e100).unwrap(),
            NumericValue::from_float(two_pow_127).unwrap(),
            NumericValue::from_int(i128::MAX),
            NumericValue::from_int(i128::from(u64::MAX)),
            NumericValue::from_int(i128::from(i64::MAX) + 1),
            NumericValue::from_int(i128::from(i64::MAX)),
            NumericValue::from_float(99.5).unwrap(),
            NumericValue::from_int(1),
            NumericValue::from_float(0.5).unwrap(),
            NumericValue::from_float(subnormal).unwrap(),
            NumericValue::from_float(neg_zero).unwrap(),
            NumericValue::from_int(0),
            NumericValue::from_float(-0.5).unwrap(),
            NumericValue::from_int(-1),
            NumericValue::from_int(-5),
            NumericValue::from_int(i128::MIN),
            NumericValue::from_float(-1e100).unwrap(),
        ];
        vals.sort();
        vals.dedup();
        assert_eq!(vals.len(), 16);
        for pair in vals.windows(2) {
            assert!(pair[0] < pair[1], "{:?} < {:?}", pair[0], pair[1]);
        }
        assert!(matches!(
            NumericValue::from_float(neg_zero),
            Some(NumericValue::Int(0))
        ));
        assert!(matches!(
            NumericValue::from_float(two_pow_127),
            Some(NumericValue::Float(_))
        ));
        assert_eq!(
            NumericValue::from_float(neg_two_pow_127),
            Some(NumericValue::from_int(i128::MIN))
        );
        assert_eq!(
            NumericValue::from_float(two_pow_63),
            Some(NumericValue::from_int(i128::from(i64::MAX) + 1))
        );
    }

    #[test]
    fn behavior_facts_records_boundary_classes_and_canonicalizes() {
        let mut facts = FunctionBehaviorFacts::default();
        facts.record_numeric(NumericValue::from_int(0));
        facts.record_numeric(NumericValue::from_int(-5));
        facts.record_numeric(NumericValue::from_float(99.5).unwrap());
        facts.record_string(String::new());
        facts.record_string("   ".to_string());
        facts.record_string("alice".to_string());
        facts.finish();
        assert_eq!(
            facts.boundary_literals,
            vec![
                BoundaryClass::Zero,
                BoundaryClass::Negative,
                BoundaryClass::Positive,
                BoundaryClass::EmptyString,
                BoundaryClass::WhitespaceString,
                BoundaryClass::NonEmptyString,
            ]
        );
        assert_eq!(facts.numeric_literals.len(), 3);
    }
}
