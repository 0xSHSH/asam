//! Noncustodial EOA and Safe (v1.3+ domain, CALL only, no refund) adapter.
//! A proposal is unsigned. The outer request still goes through normal preparation and signing.
use crate::{
    chain::{rpc, ChainClient},
    error::{AppError, AppResult},
};
use alloy::{
    primitives::{keccak256, Address, Bytes, Signature, B256, U256},
    providers::Provider,
    sol,
    sol_types::{SolCall, SolValue},
};
use std::collections::BTreeMap;
sol! {
 #[sol(rpc)]
 interface ISafe {
 function getOwners() external view returns(address[]);
 function getThreshold() external view returns(uint256);
 function nonce() external view returns(uint256);
 }
 interface SafeCalls {
 function getTransactionHash(address to,uint256 value,bytes data,uint8 operation,uint256 safeTxGas,uint256 baseGas,uint256 gasPrice,address gasToken,address refundReceiver,uint256 nonce) external view returns(bytes32);
 function execTransaction(address to,uint256 value,bytes data,uint8 operation,uint256 safeTxGas,uint256 baseGas,uint256 gasPrice,address gasToken,address refundReceiver,bytes signatures) external payable returns(bool);
 }
}
#[derive(Clone, Debug)]
pub struct Call {
    pub to: Address,
    pub value: U256,
    pub data: Bytes,
}
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Pending,
    Confirmed,
    Failed,
}
#[async_trait::async_trait]
pub trait ExecutionProvider {
    async fn envelope(&self, c: &ChainClient, call: Call, signatures: &[Signature]) -> AppResult<Call>;
    async fn monitor(&self, c: &ChainClient, hash: B256, expected: B256) -> AppResult<Outcome>;
}
pub struct Eoa;
#[async_trait::async_trait]
impl ExecutionProvider for Eoa {
    async fn envelope(&self, _: &ChainClient, call: Call, s: &[Signature]) -> AppResult<Call> {
        if !s.is_empty() {
            return Err(AppError::bad_request("unexpected signatures"));
        }
        Ok(call)
    }
    async fn monitor(&self, c: &ChainClient, h: B256, expected: B256) -> AppResult<Outcome> {
        if h != expected {
            return Err(AppError::bad_request("transaction hash mismatch"));
        }
        Ok(match c.receipt(h).await? {
            Some(r) if !r.success => Outcome::Failed,
            Some(r) if r.confirmations >= c.info.confirmations => Outcome::Confirmed,
            _ => Outcome::Pending,
        })
    }
}
pub struct Safe(pub Address);
pub struct Proposal {
    pub owners: Vec<Address>,
    pub threshold: U256,
    pub nonce: U256,
    pub digest: B256,
}
impl Safe {
    pub async fn proposal(&self, c: &ChainClient, call: &Call) -> AppResult<Proposal> {
        c.verify_chain_id().await?;
        let s = ISafe::new(self.0, c.provider());
        let owners = rpc("owners", s.getOwners().call()).await?;
        let threshold = rpc("threshold", s.getThreshold().call()).await?;
        let nonce = rpc("nonce", s.nonce().call()).await?;
        if threshold.is_zero() || threshold > U256::from(owners.len()) {
            return Err(AppError::upstream("invalid Safe threshold"));
        }
        let z = U256::ZERO;
        let a = Address::ZERO;
        let domain = keccak256(
            (keccak256("EIP712Domain(uint256 chainId,address verifyingContract)"), U256::from(c.info.chain_id), self.0).abi_encode(),
        );
        let ty=keccak256("SafeTx(address to,uint256 value,bytes data,uint8 operation,uint256 safeTxGas,uint256 baseGas,uint256 gasPrice,address gasToken,address refundReceiver,uint256 nonce)");
        let body = keccak256((ty, call.to, call.value, keccak256(&call.data), z, z, z, z, a, a, nonce).abi_encode());
        let digest = keccak256([&[25, 1][..], domain.as_slice(), body.as_slice()].concat());
        use alloy::{network::TransactionBuilder, rpc::types::TransactionRequest};
        let query = SafeCalls::getTransactionHashCall {
            to: call.to,
            value: call.value,
            data: call.data.clone(),
            operation: 0,
            safeTxGas: z,
            baseGas: z,
            gasPrice: z,
            gasToken: a,
            refundReceiver: a,
            nonce,
        };
        let expected =
            rpc("getTransactionHash", c.provider().call(TransactionRequest::default().with_to(self.0).with_input(query.abi_encode())))
                .await?;
        if expected.as_ref() != digest.as_slice() {
            return Err(AppError::forbidden("Safe domain or hash mismatch"));
        }
        Ok(Proposal { owners, threshold, nonce, digest })
    }
}
#[async_trait::async_trait]
impl ExecutionProvider for Safe {
    async fn envelope(&self, c: &ChainClient, call: Call, signatures: &[Signature]) -> AppResult<Call> {
        let p = self.proposal(c, &call).await?;
        let mut collected = BTreeMap::new();
        for sig in signatures {
            let owner = sig.recover_address_from_prehash(&p.digest).map_err(|_| AppError::bad_request("bad Safe signature"))?;
            if !p.owners.contains(&owner) || collected.insert(owner, sig.as_bytes()).is_some() {
                return Err(AppError::forbidden("invalid or duplicate owner"));
            }
        }
        if U256::from(collected.len()) < p.threshold {
            return Err(AppError::forbidden("threshold not met"));
        }
        let data = SafeCalls::execTransactionCall {
            to: call.to,
            value: call.value,
            data: call.data,
            operation: 0,
            safeTxGas: U256::ZERO,
            baseGas: U256::ZERO,
            gasPrice: U256::ZERO,
            gasToken: Address::ZERO,
            refundReceiver: Address::ZERO,
            signatures: Bytes::from(collected.into_values().flatten().collect::<Vec<_>>()),
        }
        .abi_encode();
        Ok(Call { to: self.0, value: U256::ZERO, data: data.into() })
    }
    async fn monitor(&self, c: &ChainClient, h: B256, expected: B256) -> AppResult<Outcome> {
        let result = Eoa.monitor(c, h, h).await?;
        if result != Outcome::Confirmed {
            return Ok(result);
        }
        let Some(r) = rpc("receipt", c.provider().get_transaction_receipt(h)).await? else { return Ok(Outcome::Pending) };
        for l in r.inner.logs() {
            let data = &l.data().data;
            let matches = match l.topics().len() {
                2 => l.topics()[1] == expected && data.len() == 32,
                1 => data.len() == 64 && data.get(..32) == Some(expected.as_slice()),
                _ => false,
            };
            if l.address() != self.0 || !matches {
                continue;
            }
            if l.topic0() == Some(&keccak256("ExecutionSuccess(bytes32,uint256)")) {
                return Ok(Outcome::Confirmed);
            }
            if l.topic0() == Some(&keccak256("ExecutionFailure(bytes32,uint256)")) {
                return Ok(Outcome::Failed);
            }
        }
        Err(AppError::conflict("no matching Safe execution event"))
    }
}
