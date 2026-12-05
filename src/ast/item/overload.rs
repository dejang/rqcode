use super::ParamDecl;

/// Argument shape observed at a call site for language-agnostic overload disambiguation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CallArg {
    Positional,
    Labeled(String),
    TrailingClosure,
}

/// Returns whether a declaration's parameter list can accept a call site's argument shape.
#[must_use]
pub fn params_match_call_args(
    params: &[ParamDecl],
    args: &[CallArg],
    require_callable_for_trailing: bool,
) -> bool {
    let p_len = params.len();
    let a_len = args.len();
    if p_len > 64 || a_len > 64 {
        return true;
    }
    let mut matcher = ArgMatcher {
        params,
        args,
        require_callable_for_trailing,
        cols: a_len + 1,
        visited: vec![false; (p_len + 1) * (a_len + 1)],
    };
    matcher.matches(0, 0)
}

/// Filter overload candidates by call-site argument shape, trailing-closure callable preference,
/// visibility accessibility, and non-self preference.
#[must_use]
pub fn filter_overload_candidates<'a, T: Copy + Eq>(
    raw: &[T],
    call_args: Option<&[CallArg]>,
    params_of: impl Fn(T) -> &'a [ParamDecl],
    is_accessible: impl Fn(T) -> bool,
    self_id: Option<T>,
) -> Vec<T> {
    if raw.is_empty() {
        return Vec::new();
    }
    let mut matched: Vec<T> = match call_args {
        Some(args) => raw
            .iter()
            .copied()
            .filter(|&id| params_match_call_args(params_of(id), args, false))
            .collect(),
        None => raw.to_vec(),
    };
    if matched.len() > 1
        && let Some(args) = call_args
        && args.iter().any(|a| matches!(a, CallArg::TrailingClosure))
    {
        let strict: Vec<T> = matched
            .iter()
            .copied()
            .filter(|&id| params_match_call_args(params_of(id), args, true))
            .collect();
        if !strict.is_empty() {
            matched = strict;
        }
    }
    if matched.len() > 1 {
        let accessible: Vec<T> = matched
            .iter()
            .copied()
            .filter(|&id| is_accessible(id))
            .collect();
        if !accessible.is_empty() {
            matched = accessible;
        }
    }
    if matched.len() > 1
        && let Some(caller) = self_id
        && matched.contains(&caller)
    {
        matched.retain(|&id| id != caller);
    }
    matched
}

struct ArgMatcher<'a> {
    params: &'a [ParamDecl],
    args: &'a [CallArg],
    require_callable_for_trailing: bool,
    cols: usize,
    visited: Vec<bool>,
}

impl ArgMatcher<'_> {
    fn matches(&mut self, p_idx: usize, a_idx: usize) -> bool {
        if a_idx == self.args.len() {
            return self.params[p_idx..]
                .iter()
                .all(|p| p.has_default || p.is_variadic);
        }
        if p_idx == self.params.len() {
            return false;
        }
        let state = p_idx * self.cols + a_idx;
        if self.visited[state] {
            return false;
        }
        self.visited[state] = true;

        let param = &self.params[p_idx];
        let direct_match = match &self.args[a_idx] {
            CallArg::Positional => param.label.is_none(),
            CallArg::Labeled(lbl) => param.label.as_deref() == Some(lbl.as_str()),
            CallArg::TrailingClosure => !self.require_callable_for_trailing || param.is_callable,
        };
        if direct_match
            && (self.matches(p_idx + 1, a_idx + 1) || self.matches_variadic(p_idx, a_idx))
        {
            return true;
        }
        (param.has_default || param.is_variadic) && self.matches(p_idx + 1, a_idx)
    }

    fn matches_variadic(&mut self, p_idx: usize, a_idx: usize) -> bool {
        if !self.params[p_idx].is_variadic {
            return false;
        }
        let mut next_a = a_idx + 1;
        while matches!(self.args.get(next_a), Some(CallArg::Positional)) {
            next_a += 1;
            if self.matches(p_idx + 1, next_a) {
                return true;
            }
        }
        false
    }
}
