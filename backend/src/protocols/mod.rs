//! Protocol adapters. Each adapter reads on-chain state and builds *unsigned* calldata for specific,
//! known contract functions. There is deliberately no "call any contract" builder: a protocol is
//! supported only when its addresses come from operator config (copied from the protocol's official
//! address book), are cross-checked on-chain, and every built transaction still goes through
//! `/api/transactions/prepare` (simulation, risk checks, integrity binding) and the user's wallet.

pub mod aave;
pub mod discovery;
