//! A model can select verified statements. No free-form model text is displayed.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OpportunityExplanation {
    pub reasons: Vec<String>,
    pub risks: Vec<String>,
    pub costs: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PortfolioExplanation {
    pub valuation: Vec<String>,
    pub limitations: Vec<String>,
}
fn subset(v: &[String], facts: &[String]) -> bool {
    (facts.is_empty() == v.is_empty()) && v.len() <= facts.len() && v.iter().all(|s| facts.contains(s))
}
pub trait Verified: serde::de::DeserializeOwned + Serialize {
    fn supported(&self, pack: &Self) -> bool;
}
impl Verified for OpportunityExplanation {
    fn supported(&self, p: &Self) -> bool {
        subset(&self.reasons, &p.reasons) && self.risks == p.risks && self.costs == p.costs
    }
}
impl Verified for PortfolioExplanation {
    fn supported(&self, p: &Self) -> bool {
        subset(&self.valuation, &p.valuation) && self.limitations == p.limitations
    }
}
pub async fn explain<T: Verified>(client: &reqwest::Client, pack: T) -> T {
    let Ok(key) = std::env::var("EXPLANATION_API_KEY") else { return pack };
    if key.is_empty() {
        return pack;
    }
    let candidate=async{
 let body=serde_json::json!({"model":"gpt-4.1-mini","response_format":{"type":"json_object"},"messages":[{"role":"system","content":"Return JSON with exactly the input keys. Select the most relevant reasons or valuation lines verbatim. Preserve every other list unchanged."},{"role":"user","content":serde_json::to_string(&pack).ok()?}]});
 let v=client.post("https://api.openai.com/v1/chat/completions").bearer_auth(key).json(&body).timeout(std::time::Duration::from_secs(4)).send().await.ok()?.error_for_status().ok()?.json::<serde_json::Value>().await.ok()?;
 serde_json::from_str::<T>(v["choices"][0]["message"]["content"].as_str()?).ok()
 }.await;
    candidate.filter(|c| c.supported(&pack)).unwrap_or(pack)
}
#[test]
fn rejects_unverified_claims() {
    let p = PortfolioExplanation { valuation: vec!["USD 10".into()], limitations: vec![] };
    for s in ["USD 100", "0x1234", "OtherContract"] {
        let mut bad = p.clone();
        bad.valuation[0] = s.into();
        assert!(!bad.supported(&p));
    }
}
