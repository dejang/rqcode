use crate::ast::item::NumericValue;
use std::cmp::Ordering;
use std::collections::HashSet;

#[repr(u8)]
enum CharClassBit {
    Digit = 1 << 0,
    Lower = 1 << 1,
    Upper = 1 << 2,
    Space = 1 << 3,
    NonAscii = 1 << 4,
}

#[repr(u8)]
enum OrderingBit {
    Less = 1 << 0,
    Equal = 1 << 1,
    Greater = 1 << 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(super) struct CharClassFlags(u8);

impl CharClassFlags {
    fn observe(&mut self, ch: char) {
        if ch.is_ascii_digit() {
            self.0 |= CharClassBit::Digit as u8;
        } else if ch.is_ascii_lowercase() {
            self.0 |= CharClassBit::Lower as u8;
        } else if ch.is_ascii_uppercase() {
            self.0 |= CharClassBit::Upper as u8;
        } else if ch.is_whitespace() {
            self.0 |= CharClassBit::Space as u8;
        } else if !ch.is_ascii() {
            self.0 |= CharClassBit::NonAscii as u8;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum StringLenClass {
    Empty,
    Single,
    Many,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum StringSig {
    Exact(String),
    PunctShape {
        classes: CharClassFlags,
        len_class: StringLenClass,
        len_bucket: Option<(usize, bool)>,
        len_rel_numerics: u8,
        punct: String,
    },
}

pub(super) struct SutStringContext<'a> {
    max_len: usize,
    sut_strings: &'a HashSet<&'a str>,
    sut_thresholds: &'a [NumericValue],
}

impl<'a> SutStringContext<'a> {
    pub(super) fn new(
        max_len: usize,
        sut_strings: &'a HashSet<&'a str>,
        sut_thresholds: &'a [NumericValue],
    ) -> Self {
        Self {
            max_len,
            sut_strings,
            sut_thresholds,
        }
    }

    pub(super) fn classify(
        &self,
        value: &str,
        test_numerics: &[NumericValue],
        punct_buf: &mut Vec<char>,
    ) -> StringSig {
        let char_len = value.chars().count();
        if char_len > self.max_len || value.contains('\n') || self.sut_strings.contains(value) {
            return StringSig::Exact(value.to_string());
        }
        let mut classes = CharClassFlags::default();
        punct_buf.clear();
        for ch in value.chars() {
            classes.observe(ch);
            if !ch.is_alphanumeric() {
                punct_buf.push(ch);
            }
        }
        punct_buf.sort_unstable();
        punct_buf.dedup();
        let len_class = match char_len {
            0 => StringLenClass::Empty,
            1 => StringLenClass::Single,
            _ => StringLenClass::Many,
        };
        let len_nv = NumericValue::from_int(i128::try_from(char_len).unwrap_or(i128::MAX));
        let len_bucket = if self.sut_thresholds.is_empty() {
            None
        } else {
            let pos = self.sut_thresholds.partition_point(|&t| t < len_nv);
            let exact = self.sut_thresholds.get(pos) == Some(&len_nv);
            Some((pos, exact))
        };
        let mut len_rel_numerics = 0u8;
        for &n in test_numerics {
            let bit = match len_nv.cmp(&n) {
                Ordering::Less => OrderingBit::Less as u8,
                Ordering::Equal => OrderingBit::Equal as u8,
                Ordering::Greater => OrderingBit::Greater as u8,
            };
            len_rel_numerics |= bit;
        }
        StringSig::PunctShape {
            classes,
            len_class,
            len_bucket,
            len_rel_numerics,
            punct: punct_buf.iter().copied().collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum NumericSig {
    Empty,
    Thresholds(Vec<(usize, bool, Ordering)>),
    RankOrder(Vec<(usize, Ordering)>),
}

impl NumericSig {
    pub(super) fn from_sequence(
        numeric_sequence: &[NumericValue],
        sut_thresholds: &[NumericValue],
    ) -> Self {
        let zero = NumericValue::from_int(0);
        if !sut_thresholds.is_empty() {
            let mut buckets: Vec<(usize, bool, Ordering)> = numeric_sequence
                .iter()
                .map(|&n| {
                    let pos = sut_thresholds.partition_point(|&t| t < n);
                    let exact = sut_thresholds.get(pos) == Some(&n);
                    (pos, exact, n.cmp(&zero))
                })
                .collect();
            buckets.dedup();
            return Self::Thresholds(buckets);
        }
        if numeric_sequence.is_empty() {
            return Self::Empty;
        }
        let mut sorted = numeric_sequence.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        let ranks = numeric_sequence
            .iter()
            .map(|n| (sorted.partition_point(|t| t < n), n.cmp(&zero)))
            .collect();
        Self::RankOrder(ranks)
    }
}
