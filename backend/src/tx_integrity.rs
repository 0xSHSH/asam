//! Binding between a *prepared* transaction and what the user's wallet actually signed.
//!
//! What is bound, and how:
//! * EXACT: chain id, sender, recipient, value, calldata, transaction type (EIP-1559 only) and an
//!   empty access list. Any difference is rejected.
//! * WINDOWED: nonce. The signed nonce must be >= the nonce we simulated at (a lower one is already
//!   consumed) and at most `MAX_NONCE_AHEAD` above it. Exact equality would reject legitimate
//!   transactions when the user has other pending transactions or one lands between prepare and sign.
//! * CEILINGS: gas limit and fees. Browser wallets let users edit fees, and base fees move between
//!   prepare and sign, so equality is neither achievable nor desirable. Instead the signed gas limit
//!   must stay within [60 %, 150 %] of the simulated limit and max fee per gas must not exceed
//!   2x the estimate, which caps worst-case fee exposure at 3x what the user was shown.
//! * INTENT HASH: a domain-separated keccak256 over every prepared field plus the preparation id and
//!   expiry. It is stored at prepare time and recomputed at submit, so a tampered or half-migrated
//!   database row cannot be submitted, and a client that echoes the hash proves it is submitting the
//!   preparation it actually reviewed.
//!
//! Limitation: an ordinary Ethereum transaction has nowhere to carry the preparation id, so the id
//! is bound server-side (row + hash), not inside the signature.

use alloy::primitives::{keccak256, Address, B256, U256};
use uuid::Uuid;

pub const TX_TYPE_EIP1559: u8 = 2;
pub const MAX_NONCE_AHEAD: u64 = 8;

/// Exactly what was simulated and stored at preparation time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub chain_id: u64,
    pub from: Address,
    pub to: Address,
    pub value: U256,
    pub data: Vec<u8>,
    pub gas_limit: u64,
    pub nonce: u64,
    pub max_fee_per_gas: U256,
    pub max_priority_fee_per_gas: U256,
}

/// What a signed transaction (decoded envelope or node lookup) actually contains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    pub chain_id: Option<u64>,
    pub from: Address,
    pub to: Option<Address>,
    pub value: U256,
    pub input: Vec<u8>,
    pub nonce: u64,
    pub gas_limit: u64,
    pub tx_type: u8,
    pub max_fee_per_gas: u128,
    pub access_list_len: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Mismatch {
    #[error("wrong network")]
    Chain,
    #[error("wrong sender")]
    From,
    #[error("wrong destination")]
    To,
    #[error("wrong value")]
    Value,
    #[error("different calldata")]
    Data,
    #[error("only EIP-1559 (type 2) transactions are accepted")]
    TxType,
    #[error("access lists are not allowed")]
    AccessList,
    #[error("nonce is lower than the prepared nonce (already used)")]
    NonceStale,
    #[error("nonce is too far ahead of the prepared nonce")]
    NonceTooFarAhead,
    #[error("gas limit is below the simulated requirement")]
    GasLimitTooLow,
    #[error("gas limit is far above the simulated estimate")]
    GasLimitTooHigh,
    #[error("max fee per gas exceeds the allowed ceiling")]
    FeeTooHigh,
}

pub fn verify(p: &Prepared, o: &Observed) -> Result<(), Mismatch> {
    if o.chain_id != Some(p.chain_id) {
        return Err(Mismatch::Chain);
    }
    if o.from != p.from {
        return Err(Mismatch::From);
    }
    if o.to != Some(p.to) {
        return Err(Mismatch::To);
    }
    if o.value != p.value {
        return Err(Mismatch::Value);
    }
    if o.input != p.data {
        return Err(Mismatch::Data);
    }
    if o.tx_type != TX_TYPE_EIP1559 {
        return Err(Mismatch::TxType);
    }
    if o.access_list_len != 0 {
        return Err(Mismatch::AccessList);
    }
    if o.nonce < p.nonce {
        return Err(Mismatch::NonceStale);
    }
    if o.nonce > p.nonce.saturating_add(MAX_NONCE_AHEAD) {
        return Err(Mismatch::NonceTooFarAhead);
    }
    // Integer-only bounds: 60 % and 150 % of the simulated gas limit.
    let lo = p.gas_limit.saturating_mul(3) / 5;
    let hi = p.gas_limit.saturating_mul(3) / 2;
    if o.gas_limit < lo {
        return Err(Mismatch::GasLimitTooLow);
    }
    if o.gas_limit > hi {
        return Err(Mismatch::GasLimitTooHigh);
    }
    if U256::from(o.max_fee_per_gas) > p.max_fee_per_gas.saturating_mul(U256::from(2u8)) {
        return Err(Mismatch::FeeTooHigh);
    }
    Ok(())
}

/// Domain-separated commitment to a preparation. Changing any bound field changes the hash.
pub fn intent_hash(id: Uuid, p: &Prepared, expires_at_unix: i64) -> B256 {
    let mut b = Vec::with_capacity(256 + p.data.len());
    b.extend_from_slice(b"ASAM-TX-INTENT-V1");
    b.extend_from_slice(id.as_bytes());
    b.extend_from_slice(&p.chain_id.to_be_bytes());
    b.extend_from_slice(p.from.as_slice());
    b.extend_from_slice(p.to.as_slice());
    b.extend_from_slice(&p.value.to_be_bytes::<32>());
    // Fixed-size commitment to the calldata keeps the encoding unambiguous.
    b.extend_from_slice(keccak256(&p.data).as_slice());
    b.extend_from_slice(&p.gas_limit.to_be_bytes());
    b.extend_from_slice(&p.nonce.to_be_bytes());
    b.extend_from_slice(&p.max_fee_per_gas.to_be_bytes::<32>());
    b.extend_from_slice(&p.max_priority_fee_per_gas.to_be_bytes::<32>());
    b.push(TX_TYPE_EIP1559);
    b.extend_from_slice(&expires_at_unix.to_be_bytes());
    keccak256(&b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::primitives::address;

    fn prepared() -> Prepared {
        Prepared {
            chain_id: 1,
            from: address!("1111111111111111111111111111111111111111"),
            to: address!("2222222222222222222222222222222222222222"),
            value: U256::from(1_000u32),
            data: vec![1, 2, 3],
            gas_limit: 100_000,
            nonce: 7,
            max_fee_per_gas: U256::from(10_000u32),
            max_priority_fee_per_gas: U256::from(1_000u32),
        }
    }
    fn observed() -> Observed {
        let p = prepared();
        Observed {
            chain_id: Some(p.chain_id),
            from: p.from,
            to: Some(p.to),
            value: p.value,
            input: p.data.clone(),
            nonce: p.nonce,
            gas_limit: p.gas_limit,
            tx_type: TX_TYPE_EIP1559,
            max_fee_per_gas: 10_000,
            access_list_len: 0,
        }
    }
    fn with(f: impl FnOnce(&mut Observed)) -> Result<(), Mismatch> {
        let mut o = observed();
        f(&mut o);
        verify(&prepared(), &o)
    }

    #[test]
    fn exact_match_is_accepted() {
        assert_eq!(verify(&prepared(), &observed()), Ok(()));
    }

    #[test]
    fn every_exact_field_is_enforced() {
        assert_eq!(with(|o| o.chain_id = Some(2)), Err(Mismatch::Chain));
        assert_eq!(with(|o| o.chain_id = None), Err(Mismatch::Chain));
        assert_eq!(with(|o| o.from = Address::repeat_byte(9)), Err(Mismatch::From));
        assert_eq!(with(|o| o.to = Some(Address::repeat_byte(9))), Err(Mismatch::To));
        assert_eq!(with(|o| o.to = None), Err(Mismatch::To), "contract creation is never accepted");
        assert_eq!(with(|o| o.value = U256::from(1_001u32)), Err(Mismatch::Value));
        assert_eq!(with(|o| o.input = vec![1, 2, 4]), Err(Mismatch::Data));
        assert_eq!(with(|o| o.tx_type = 0), Err(Mismatch::TxType));
        assert_eq!(with(|o| o.tx_type = 1), Err(Mismatch::TxType));
        assert_eq!(with(|o| o.access_list_len = 1), Err(Mismatch::AccessList));
    }

    #[test]
    fn nonce_window_boundaries() {
        assert_eq!(with(|o| o.nonce = 6), Err(Mismatch::NonceStale));
        assert_eq!(with(|o| o.nonce = 7), Ok(()));
        assert_eq!(with(|o| o.nonce = 7 + MAX_NONCE_AHEAD), Ok(()));
        assert_eq!(with(|o| o.nonce = 8 + MAX_NONCE_AHEAD), Err(Mismatch::NonceTooFarAhead));
    }

    #[test]
    fn gas_limit_bounds() {
        assert_eq!(with(|o| o.gas_limit = 59_999), Err(Mismatch::GasLimitTooLow));
        assert_eq!(with(|o| o.gas_limit = 60_000), Ok(()));
        assert_eq!(with(|o| o.gas_limit = 150_000), Ok(()));
        assert_eq!(with(|o| o.gas_limit = 150_001), Err(Mismatch::GasLimitTooHigh));
    }

    #[test]
    fn fee_ceiling_is_twice_the_estimate() {
        assert_eq!(with(|o| o.max_fee_per_gas = 20_000), Ok(()));
        assert_eq!(with(|o| o.max_fee_per_gas = 20_001), Err(Mismatch::FeeTooHigh));
        assert_eq!(with(|o| o.max_fee_per_gas = u128::MAX), Err(Mismatch::FeeTooHigh));
        assert_eq!(with(|o| o.max_fee_per_gas = 1), Ok(()), "a low fee only risks delay, not extra cost");
    }

    #[test]
    fn extreme_gas_values_do_not_overflow() {
        let mut p = prepared();
        p.gas_limit = u64::MAX;
        let mut o = observed();
        o.gas_limit = u64::MAX;
        // must not panic; saturating math decides the outcome
        let _ = verify(&p, &o);
    }

    #[test]
    fn intent_hash_is_deterministic_and_covers_every_field() {
        let id = Uuid::from_u128(42);
        let base = intent_hash(id, &prepared(), 1_700_000_000);
        assert_eq!(base, intent_hash(id, &prepared(), 1_700_000_000));
        assert_ne!(base, intent_hash(Uuid::from_u128(43), &prepared(), 1_700_000_000));
        assert_ne!(base, intent_hash(id, &prepared(), 1_700_000_001));
        let mut variants: Vec<Prepared> = Vec::new();
        for f in [
            (|p: &mut Prepared| p.chain_id = 2) as fn(&mut Prepared),
            |p| p.from = Address::repeat_byte(9),
            |p| p.to = Address::repeat_byte(9),
            |p| p.value = U256::from(1u8),
            |p| p.data.push(0),
            |p| p.gas_limit += 1,
            |p| p.nonce += 1,
            |p| p.max_fee_per_gas += U256::from(1u8),
            |p| p.max_priority_fee_per_gas += U256::from(1u8),
        ] {
            let mut p = prepared();
            f(&mut p);
            variants.push(p);
        }
        for p in &variants {
            assert_ne!(base, intent_hash(id, p, 1_700_000_000));
        }
    }
}
