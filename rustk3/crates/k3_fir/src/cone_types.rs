use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ConeKotlinType {
    Unit,
    Boolean,
    Byte,
    Short,
    Int,
    Long,
    Float,
    Double,
    Char,
    String,
    Any,
    Nothing,
    Number,
    Error,
    Array(Box<ConeKotlinType>),
    Class {
        name: std::string::String,
        type_args: Vec<ConeKotlinType>,
    },
    Nullable(Box<ConeKotlinType>),
    Function {
        params: Vec<ConeKotlinType>,
        return_type: Box<ConeKotlinType>,
        is_suspend: bool,
    },
    TypeVar(std::string::String),
}

impl ConeKotlinType {
    pub fn make_nullable(self) -> Self {
        match self {
            Self::Nullable(_) | Self::Error => self,
            other => Self::Nullable(Box::new(other)),
        }
    }

    pub fn unwrap_nullable(&self) -> &Self {
        match self {
            Self::Nullable(inner) => inner,
            other => other,
        }
    }

    pub const fn is_nullable(&self) -> bool {
        matches!(self, Self::Nullable(_))
    }

    pub const fn is_numeric(&self) -> bool {
        matches!(
            self,
            Self::Byte | Self::Short | Self::Int | Self::Long | Self::Float | Self::Double | Self::Number
        )
    }

    pub fn from_kotlin_name(name: &str) -> Self {
        if let Some(base) = name.strip_suffix('?') {
            return Self::from_kotlin_name(base).make_nullable();
        }
        match name {
            "Unit" | "Void" => Self::Unit,
            "Boolean" | "bool" => Self::Boolean,
            "Byte" => Self::Byte,
            "Short" => Self::Short,
            "Int" => Self::Int,
            "Long" => Self::Long,
            "Float" => Self::Float,
            "Double" => Self::Double,
            "Char" => Self::Char,
            "String" => Self::String,
            "Any" => Self::Any,
            "Nothing" => Self::Nothing,
            "Number" => Self::Number,
            "Array" => Self::Array(Box::new(Self::Any)),
            "IntArray" => Self::Class {
                name: "IntArray".to_string(),
                type_args: vec![],
            },
            "ByteArray" => Self::Class {
                name: "ByteArray".to_string(),
                type_args: vec![],
            },
            other => Self::Class {
                name: other.to_string(),
                type_args: vec![],
            },
        }
    }

    pub fn class_name(&self) -> Option<&str> {
        match self {
            Self::Unit => Some("Unit"),
            Self::Boolean => Some("Boolean"),
            Self::Byte => Some("Byte"),
            Self::Short => Some("Short"),
            Self::Int => Some("Int"),
            Self::Long => Some("Long"),
            Self::Float => Some("Float"),
            Self::Double => Some("Double"),
            Self::Char => Some("Char"),
            Self::String => Some("String"),
            Self::Any => Some("Any"),
            Self::Nothing => Some("Nothing"),
            Self::Number => Some("Number"),
            Self::Array(_) => Some("Array"),
            Self::Class { name, .. } => Some(name.as_str()),
            Self::Nullable(inner) => inner.class_name(),
            _ => None,
        }
    }

    pub fn is_subtype_of(&self, other: &Self) -> bool {
        if matches!(self, Self::Error) || matches!(other, Self::Error) {
            return true;
        }
        if matches!(self, Self::Nothing) {
            return true;
        }
        if let Self::Nullable(other_inner) = other {
            return match self {
                Self::Nullable(self_inner) => self_inner.is_subtype_of(other_inner),
                Self::Nothing => true,
                other_self => other_self.is_subtype_of(other_inner),
            };
        }
        if matches!(self, Self::Nullable(_)) {
            return false;
        }
        if matches!(other, Self::Any) {
            return true;
        }
        if self == other {
            return true;
        }

        // Numeric subtyping (Kotlin supports widening conversions via methods, and K3 allows subtyping to Number)
        if matches!(other, Self::Number) && self.is_numeric() {
            return true;
        }
        if matches!(other, Self::Long) && matches!(self, Self::Int | Self::Short | Self::Byte) {
            return true;
        }
        if matches!(other, Self::Int) && matches!(self, Self::Short | Self::Byte) {
            return true;
        }
        if matches!(other, Self::Double) && matches!(self, Self::Float) {
            return true;
        }

        match (self, other) {
            (Self::Array(a), Self::Array(b)) => a.is_subtype_of(b),
            (
                Self::Class { name: a, .. },
                Self::Class { name: b, .. },
            ) => {
                if a == b {
                    return true;
                }
                matches!(
                    (a.as_str(), b.as_str()),
                    ("MutableList", "List" | "Collection" | "Iterable")
                        | ("List", "Collection" | "Iterable")
                        | ("MutableSet", "Set" | "Collection" | "Iterable")
                        | ("Set", "Collection" | "Iterable")
                        | ("MutableMap", "Map")
                        | ("Collection", "Iterable")
                        | ("RuntimeException", "Exception" | "Throwable")
                        | ("Exception", "Throwable")
                        | ("IllegalArgumentException" | "IllegalStateException" | "NullPointerException", "RuntimeException" | "Exception" | "Throwable")
                        | ("IntRange", "Iterable")
                )
            }
            (Self::TypeVar(_), _) | (_, Self::TypeVar(_)) => true,
            _ => false,
        }
    }

    pub fn common_supertype(&self, other: &Self) -> Self {
        if self == other {
            return self.clone();
        }
        if matches!(self, Self::Nothing) {
            return other.clone();
        }
        if matches!(other, Self::Nothing) {
            return self.clone();
        }
        if matches!(self, Self::Nullable(_)) && *self.unwrap_nullable() == Self::Nothing {
            return other.clone().make_nullable();
        }
        if matches!(other, Self::Nullable(_)) && *other.unwrap_nullable() == Self::Nothing {
            return self.clone().make_nullable();
        }
        if self.is_subtype_of(other) {
            return other.clone();
        }
        if other.is_subtype_of(self) {
            return self.clone();
        }
        if self.is_nullable() || other.is_nullable() {
            return self
                .unwrap_nullable()
                .common_supertype(other.unwrap_nullable())
                .make_nullable();
        }
        if self.is_numeric() && other.is_numeric() {
            return Self::Number;
        }
        Self::Any
    }
}

impl fmt::Display for ConeKotlinType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unit => write!(f, "Unit"),
            Self::Boolean => write!(f, "Boolean"),
            Self::Byte => write!(f, "Byte"),
            Self::Short => write!(f, "Short"),
            Self::Int => write!(f, "Int"),
            Self::Long => write!(f, "Long"),
            Self::Float => write!(f, "Float"),
            Self::Double => write!(f, "Double"),
            Self::Char => write!(f, "Char"),
            Self::String => write!(f, "String"),
            Self::Any => write!(f, "Any"),
            Self::Nothing => write!(f, "Nothing"),
            Self::Number => write!(f, "Number"),
            Self::Error => write!(f, "<error>"),
            Self::Array(inner) => write!(f, "Array<{inner}>"),
            Self::Class { name, type_args } => {
                write!(f, "{name}")?;
                if !type_args.is_empty() {
                    write!(f, "<")?;
                    for (i, a) in type_args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{a}")?;
                    }
                    write!(f, ">")?;
                }
                Ok(())
            }
            Self::Nullable(inner) => write!(f, "{inner}?"),
            Self::Function {
                params,
                return_type,
                is_suspend,
            } => {
                if *is_suspend {
                    write!(f, "suspend ")?;
                }
                write!(f, "(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{p}")?;
                }
                write!(f, ") -> {return_type}")
            }
            Self::TypeVar(name) => write!(f, "{name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtyping_and_nullability() {
        assert!(ConeKotlinType::Int.is_subtype_of(&ConeKotlinType::Any));
        assert!(ConeKotlinType::Int.is_subtype_of(&ConeKotlinType::Int.make_nullable()));
        assert!(!ConeKotlinType::Int.make_nullable().is_subtype_of(&ConeKotlinType::Int));
        assert!(ConeKotlinType::Nothing.is_subtype_of(&ConeKotlinType::String));

        let mlist = ConeKotlinType::Class {
            name: "MutableList".to_string(),
            type_args: vec![ConeKotlinType::Int],
        };
        let list = ConeKotlinType::Class {
            name: "List".to_string(),
            type_args: vec![ConeKotlinType::Int],
        };
        assert!(mlist.is_subtype_of(&list));
    }
}
