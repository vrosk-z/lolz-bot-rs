//! Positive numeric identifiers used across the domain.

use std::fmt;
use std::str::FromStr;

/// Identifier validation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0} must be a positive integer")]
pub struct IdError(&'static str);

macro_rules! id_type {
    ($name:ident, $label:literal) => {
        #[doc = concat!("Positive ", $label, " identifier.")]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(i64);

        impl $name {
            /// Build an identifier from a raw positive integer.
            pub fn new(value: i64) -> Result<Self, IdError> {
                if value > 0 {
                    Ok(Self(value))
                } else {
                    Err(IdError($label))
                }
            }

            /// Raw integer value.
            #[must_use]
            pub const fn get(self) -> i64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}", self.0)
            }
        }

        impl TryFrom<i64> for $name {
            type Error = IdError;

            fn try_from(value: i64) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for i64 {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(raw: &str) -> Result<Self, Self::Err> {
                let value = raw.parse::<i64>().map_err(|_| IdError($label))?;
                Self::new(value)
            }
        }
    };
}

id_type!(ThreadId, "thread id");
