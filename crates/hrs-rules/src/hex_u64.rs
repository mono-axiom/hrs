use serde::{Deserialize, Deserializer, Serializer, de};

/// Formats a `u64` as a fixed-width lowercase hexadecimal string (`"0x{:016x}"`).
///
/// Matches NFR-05 so full 64-bit seeds and hashes never lose precision in JS
/// tools exceeding `2^53 - 1`.
#[must_use]
pub fn format_hex_u64(value: u64) -> String {
    format!("0x{value:016x}")
}

/// Parses a `"0x"` / `"0X"`-prefixed hexadecimal string containing 1..=16 ASCII
/// hex digits into a `u64`.
pub fn parse_hex_u64(input: &str) -> Result<u64, String> {
    let digits = input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))
        .ok_or_else(|| format!("expected 0x-prefixed hex u64 string, got {input:?}"))?;

    if digits.is_empty() || digits.len() > 16 {
        return Err(format!(
            "hex u64 string must contain 1..=16 hex digits, got {input:?}"
        ));
    }
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("non-hex character in u64 string {input:?}"));
    }

    u64::from_str_radix(digits, 16)
        .map_err(|err| format!("failed to parse hex u64 {input:?}: {err}"))
}

/// Serde serializer for fixed-width hex `u64` strings.
pub fn serialize<S>(value: &u64, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(&format_hex_u64(*value))
}

/// Serde deserializer for `"0x"`-prefixed hex `u64` strings.
pub fn deserialize<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    parse_hex_u64(&raw).map_err(de::Error::custom)
}
