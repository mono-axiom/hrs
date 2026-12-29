use hrs_rules::{format_hex_u64, parse_hex_u64};
use serde::{Deserialize, Deserializer, Serializer, de, ser::SerializeSeq};

/// Serializes a slice/vector of `u64` values as fixed-width `"0x{:016x}"` hex strings (`NFR-05`).
pub fn serialize<S>(values: &[u64], serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    let mut seq = serializer.serialize_seq(Some(values.len()))?;
    for &value in values {
        seq.serialize_element(&format_hex_u64(value))?;
    }
    seq.end()
}

/// Deserializes a JSON array of `"0x"`-prefixed hex strings into `Vec<u64>`.
pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Vec::<String>::deserialize(deserializer)?;
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        out.push(parse_hex_u64(&item).map_err(de::Error::custom)?);
    }
    Ok(out)
}
