//! Fixed-precision conversions. No floating point anywhere near balances.

use alloy::primitives::U256;
use rust_decimal::Decimal;

/// Convert an on-chain integer amount to a Decimal with `decimals` fractional digits.
/// Returns None if it can't be represented exactly (absurdly large balance or >28 decimals).
pub fn units_to_decimal(raw: U256, decimals: u8) -> Option<Decimal> {
    if decimals > 28 {
        return None;
    }
    let n = i128::try_from(u128::try_from(raw).ok()?).ok()?;
    Decimal::try_from_i128_with_scale(n, decimals as u32).ok().map(|d| d.normalize())
}

/// Parse a user-supplied base-10 integer string (wei / token base units).
pub fn parse_u256(s: &str) -> Result<U256, String> {
    if s.is_empty() || s.len() > 78 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err("must be a base-10 integer string".into());
    }
    U256::from_str_radix(s, 10).map_err(|_| "number out of range".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    #[test]
    fn converts_exactly() {
        assert_eq!(units_to_decimal(U256::from(1_500_000_000_000_000_000u64), 18), Some(dec!(1.5)));
        assert_eq!(units_to_decimal(U256::from(1_234_567u64), 6), Some(dec!(1.234567)));
        assert_eq!(units_to_decimal(U256::ZERO, 18), Some(dec!(0)));
    }
    #[test]
    fn huge_or_odd_values_are_none_not_wrong() {
        assert_eq!(units_to_decimal(U256::MAX, 18), None);
        assert_eq!(units_to_decimal(U256::from(1u8), 30), None);
    }
    #[test]
    fn parse_rejects_garbage() {
        assert!(parse_u256("12abc").is_err());
        assert!(parse_u256("-1").is_err());
        assert!(parse_u256("").is_err());
        assert!(parse_u256("1e18").is_err());
        assert_eq!(parse_u256("42").unwrap(), U256::from(42));
        assert!(parse_u256(&"9".repeat(80)).is_err());
    }
}
