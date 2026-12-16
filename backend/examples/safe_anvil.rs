//! Only use with the disposable Anvil instance started by scripts/safe-anvil.sh.
use alloy::{
    network::TransactionBuilder,
    primitives::{Address, Bytes, U256},
    providers::{Provider, ProviderBuilder},
    rpc::types::TransactionRequest,
    signers::{local::PrivateKeySigner, SignerSync},
    sol,
    sol_types::{SolCall, SolValue},
};
use asam_backend::{
    chain::ChainClient,
    execution::{Call, ExecutionProvider, Outcome, Safe},
    networks,
};
sol! {function setup(address[] owners,uint256 threshold,address to,bytes data,address fallbackHandler,address paymentToken,uint256 payment,address paymentReceiver);}
fn artifact(name: &str) -> anyhow::Result<Vec<u8>> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(format!("{}/{name}.json", std::env::var("SAFE_ARTIFACTS")?))?)?;
    Ok(hex::decode(v["bytecode"].as_str().unwrap().trim_start_matches("0x"))?)
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = url::Url::parse("http://127.0.0.1:18545")?;
    let p = ProviderBuilder::new().connect_http(url.clone());
    assert_eq!(p.get_chain_id().await?, 31337);
    assert!(p.get_client_version().await?.to_lowercase().contains("anvil"));
    let sender = p.get_accounts().await?[0];
    let chain = ChainClient::new(networks::by_chain_id(31337).unwrap(), url);
    let deploy = |code: Vec<u8>| TransactionRequest::default().with_from(sender).with_deploy_code(code);
    let singleton = p.send_transaction(deploy(artifact("Safe")?)).await?.get_receipt().await?.contract_address.unwrap();
    let mut code = artifact("SafeProxy")?;
    code.extend(singleton.abi_encode());
    let addr = p.send_transaction(deploy(code)).await?.get_receipt().await?.contract_address.unwrap();
    let safe = Safe(addr);
    let a = PrivateKeySigner::random();
    let b = PrivateKeySigner::random();
    let z = Address::ZERO;
    let setup = setupCall {
        owners: vec![a.address(), b.address()],
        threshold: U256::from(2),
        to: z,
        data: Bytes::new(),
        fallbackHandler: z,
        paymentToken: z,
        payment: U256::ZERO,
        paymentReceiver: z,
    };
    let send = |data: Bytes| TransactionRequest::default().with_from(sender).with_to(addr).with_input(data);
    assert!(p.send_transaction(send(setup.abi_encode().into())).await?.get_receipt().await?.status());
    p.send_transaction(send(Bytes::new()).with_value(U256::from(100))).await?.get_receipt().await?;
    let call = Call { to: a.address(), value: U256::from(1), data: Bytes::new() };
    let digest = safe.proposal(&chain, &call).await?.digest;
    let x = a.sign_hash_sync(&digest)?;
    let y = b.sign_hash_sync(&digest)?;
    assert!(safe.envelope(&chain, call.clone(), &[x, x]).await.is_err());
    let outer = safe.envelope(&chain, call.clone(), &[x, y]).await?;
    let hash = p.send_transaction(send(outer.data)).await?.get_receipt().await?.transaction_hash;
    assert_eq!(safe.monitor(&chain, hash, digest).await?, Outcome::Confirmed);
    assert_eq!(p.get_balance(a.address()).await?, U256::from(1));
    assert!(safe.envelope(&chain, call, &[x, y]).await.is_err());
    println!("Safe {addr}: 2/2 execution confirmed {hash}, duplicate and replay rejected");
    Ok(())
}
