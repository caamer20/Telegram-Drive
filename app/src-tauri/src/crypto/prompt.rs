//! IPC representation of a single-use passphrase capability. JS numbers
//! cannot transport a random u64 reliably. Use decimal strings at every
//! WebView boundary and accept only exactly representable legacy integers.
use serde::{de::Error, Deserialize, Deserializer};

pub struct PromptToken(pub(crate) u64);

impl From<u64> for PromptToken {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

impl<'de> Deserialize<'de> for PromptToken {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Decimal(String),
            Legacy(u64),
        }
        let value = match Wire::deserialize(de)? {
            Wire::Decimal(s)
                if s.len() <= 20
                    && !s.starts_with('0')
                    && s.bytes().all(|b| b.is_ascii_digit()) =>
            {
                s.parse().ok()
            }
            Wire::Legacy(n) if n < (1_u64 << 53) => Some(n),
            _ => None,
        };
        value
            .filter(|n| *n > 0)
            .map(Self)
            .ok_or_else(|| D::Error::custom("Invalid prompt handle"))
    }
}

pub(crate) fn optional<'de, D: Deserializer<'de>>(de: D) -> Result<Option<u64>, D::Error> {
    Option::<PromptToken>::deserialize(de).map(|v| v.map(|token| token.0))
}
