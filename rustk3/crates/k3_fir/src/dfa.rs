use crate::cone_types::ConeKotlinType;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Nullability {
    Nullable,
    DefinitelyNotNull,
    DefinitelyNull,
}

#[derive(Default, Clone, Debug)]
pub struct DfaState {
    pub narrowed: Vec<(String, ConeKotlinType)>,
    pub nullability: Vec<(String, Nullability)>,
}

impl DfaState {
    pub fn smart_cast(&mut self, name: &str, ty: ConeKotlinType) {
        if let Some((_, existing)) = self.narrowed.iter_mut().find(|(n, _)| n == name) {
            *existing = ty;
        } else {
            self.narrowed.push((name.to_string(), ty));
        }
    }

    pub fn get_narrowed(&self, name: &str) -> Option<&ConeKotlinType> {
        self.narrowed
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| t)
    }

    pub fn mark_not_null(&mut self, name: &str) {
        self.set_nullability(name, Nullability::DefinitelyNotNull);
    }

    pub fn mark_null(&mut self, name: &str) {
        self.set_nullability(name, Nullability::DefinitelyNull);
    }

    fn set_nullability(&mut self, name: &str, state: Nullability) {
        if let Some((_, existing)) = self.nullability.iter_mut().find(|(n, _)| n == name) {
            *existing = state;
        } else {
            self.nullability.push((name.to_string(), state));
        }
    }

    pub fn is_definitely_not_null(&self, name: &str) -> bool {
        self.nullability
            .iter()
            .any(|(n, s)| n == name && *s == Nullability::DefinitelyNotNull)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_cast_and_nullability_narrowing() {
        let mut dfa = DfaState::default();
        dfa.smart_cast("x", ConeKotlinType::Int);
        dfa.mark_not_null("x");
        assert_eq!(dfa.get_narrowed("x"), Some(&ConeKotlinType::Int));
        assert!(dfa.is_definitely_not_null("x"));
    }
}
