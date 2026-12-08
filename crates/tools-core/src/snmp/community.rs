/// A UTF-8 community value for the SNMPv2c client.
///
/// [RFC 1901] represents a community as an `OCTET STRING`. The client sends
/// the original UTF-8 bytes, including whitespace and empty strings.
/// The size of the full SNMP message constrains the length ([RFC 3584]).
///
/// [RFC 1901]: https://www.rfc-editor.org/rfc/rfc1901.html#section-3
/// [RFC 3584]: https://www.rfc-editor.org/rfc/rfc3584.html#section-5.3
#[derive(derive_more::Debug, Clone, Hash, Eq, PartialEq)]
pub struct Community(#[debug(skip)] String);

impl Community {
    /// Creates a community from the supplied UTF-8 text, preserving its bytes.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Returns the original community as text.
    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl From<String> for Community {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for Community {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<Community> for String {
    fn from(value: Community) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_preserves_the_original_text() {
        let long = "я".repeat(17);
        for value in ["", " public ", " ", "public\0", long.as_str()] {
            assert_eq!(Community::new(value).as_str(), value);
            assert_eq!(String::from(Community::new(value.to_owned())), value);
        }
    }

    #[test]
    fn debug_omits_the_community() {
        let community = Community::new("private-community");
        assert!(!format!("{community:?}").contains(community.as_str()));
    }
}
